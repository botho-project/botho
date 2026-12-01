//! Re-prove historical clear charge projections with newly opened research
//! commitments.
use super::*;
use bth_cluster_tax::{BLOCKS_PER_YEAR_5S as YEAR, SETTLEMENT_HORIZON_BLOCKS as HORIZON};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires the retained parent-state input table"]
fn archived_exit_charge_proofs() {
    let dir = PathBuf::from(env::var_os("CT_CHARGE_ARCHIVE").expect("CT_CHARGE_ARCHIVE"));
    let mode = env::var("CT_CHARGE_MODE").expect("CT_CHARGE_MODE");
    let proving = match mode.as_str() {
        "prove" => true,
        "verify" => false,
        _ => panic!("expected prove or verify"),
    };
    let table = fs::read_to_string(dir.join("inputs.tsv")).unwrap();
    let proofs = dir.join("proofs");
    if proving {
        fs::create_dir(&proofs).unwrap();
    }
    let bp = BulletproofGens::new(512, 1);
    let mut count = 0usize;
    for (row, line) in table.lines().skip(1).enumerate() {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 8);
        let args: Vec<u64> = fields[1..].iter().map(|v| v.parse().unwrap()).collect();
        let [index, height, amount, fi, fo, elapsed, expected] = args[..] else {
            unreachable!()
        };
        let (s, w) = fixture(
            amount,
            fi,
            fo,
            elapsed,
            ChargeSchedule::Protocol10 { height },
            YEAR,
            HORIZON,
        );
        assert_eq!(w.charge, expected);
        let plan = InputPlan::new(EXIT_VERSION, &s);
        assert!(matches!(plan.form, Form::Difference { .. }));
        audit_input(&plan.layout).unwrap();
        let transcript = || {
            let mut t = Transcript::new(b"botho/inactive/archived-input-charge");
            t.append_message(b"arithmetic-relation", EXIT_RELATION);
            t.append_message(b"transaction-hex", fields[0].as_bytes());
            t.append_u64(b"input-index", index);
            s.append_statement(&mut t, Bindings::COMPLETE);
            t
        };
        let gens = s.gens();
        let path = proofs.join(format!("{row:04}.r1cs"));
        if proving {
            let mut t = transcript();
            let mut p = Prover::new(&gens, &mut t);
            let (cv, value) = p.commit(Scalar::from(amount), w.amount_blind);
            let (cd, charge) = p.commit(Scalar::from(w.charge), w.charge_blind);
            assert_eq!(
                (cv.to_bytes(), cd.to_bytes()),
                (s.amount_commitment, s.charge_commitment)
            );
            plan.layout.allocate(
                &mut p,
                value.into(),
                charge.into(),
                Some(&plan.values(&w)),
                Bindings::COMPLETE,
            );
            fs::write(&path, p.prove(&bp).unwrap().to_bytes()).unwrap();
        }
        let proof = R1CSProof::from_bytes(&fs::read(path).unwrap()).unwrap();
        let mut t = transcript();
        let mut verifier = Verifier::new(&mut t);
        let v = verifier.commit(CompressedRistretto(s.amount_commitment));
        let c = verifier.commit(CompressedRistretto(s.charge_commitment));
        plan.layout
            .allocate(&mut verifier, v.into(), c.into(), None, Bindings::COMPLETE);
        let metrics = verifier.metrics();
        verifier.verify(&proof, &gens, &bp).unwrap();
        println!(
            "ARCHIVE row={row} multipliers={} constraints={} charge={expected}",
            metrics.multipliers, metrics.constraints
        );
        count += 1;
    }
    assert_eq!(count, 614);
}
