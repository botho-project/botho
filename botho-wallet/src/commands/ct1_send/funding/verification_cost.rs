//! Re-run the node's in-memory verifier on previously certified public
//! payments.
use super::{Context, LedgerAnchor, Record, SettledRecord};
use botho::ledger::{DecisionProof, WalletCommittee};
use bth_ct1_archive::{transaction_id, verify_settled_transfer, VerifiedTransfer};
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use serde::{Deserialize, Serialize};
use std::{env, fs, hint::black_box, path::Path, time::Instant};

#[derive(Deserialize)]
struct Captured {
    label: String,
    tx: String,
    committee: serde_json::Value,
    decision: DecisionProof,
    context: Context,
    batch: String,
}

#[derive(Serialize)]
struct Sample {
    label: String,
    tx: String,
    inputs: usize,
    outputs: usize,
    references: usize,
    payment_references: usize,
    wire_bytes: usize,
    output_bytes: usize,
    constraints: usize,
    multipliers: usize,
    nanos: Vec<u64>,
}

struct Payment {
    anchor: LedgerAnchor,
    records: Vec<SettledRecord>,
    wire: Vec<u8>,
    sample: Sample,
}

impl Payment {
    fn from_capture(capture: Captured, pin: &Path) -> Self {
        let ctx = capture.context;
        let anchor = LedgerAnchor {
            network: ctx.network_magic,
            genesis: super::decode(&ctx.genesis).unwrap(),
            tip: super::decode(&ctx.parent).unwrap(),
            height: ctx.height,
            epoch: ctx.origin_epoch,
            gross_issuance: ctx.gross_issuance.parse().unwrap(),
        };
        fs::write(pin, serde_json::to_vec(&capture.committee).unwrap()).unwrap();
        let committee =
            WalletCommittee::for_receipt(pin, super::decode(&ctx.committee).unwrap()).unwrap();
        let DecisionProof::Finalized(proof) = capture.decision else {
            panic!("uncertified payment")
        };
        let block = committee.verify(proof, anchor.tip, anchor.height).unwrap();
        let batch = hex::decode(capture.batch).unwrap();
        assert_eq!(u32::from_le_bytes(batch[..4].try_into().unwrap()), 1);
        let size = u32::from_le_bytes(batch[4..8].try_into().unwrap()) as usize;
        let wire = batch[8..8 + size].to_vec();
        let tx = transaction_id(&wire);
        assert_eq!(hex::encode(tx), capture.tx);
        assert!(block.contains(&batch, tx).unwrap());

        let payment_references = ctx
            .records
            .iter()
            .filter(|r| matches!(r, Record::Payment { .. }))
            .count();
        let records: Vec<_> = ctx
            .records
            .into_iter()
            .map(|r| {
                let location = r.location().0;
                r.unpack(&location).unwrap().0
            })
            .collect();
        let verified = verify_settled_transfer(anchor, &records, &wire).unwrap();
        let sample = Sample {
            label: capture.label,
            tx: capture.tx,
            inputs: verified.key_images.len(),
            outputs: verified.outputs,
            references: records.len(),
            payment_references,
            wire_bytes: size,
            output_bytes: verified.encrypted_outputs.iter().map(Vec::len).sum(),
            constraints: verified.constraints,
            multipliers: verified.multipliers,
            nanos: Vec::new(),
        };
        Self {
            anchor,
            records,
            wire,
            sample,
        }
    }

    fn verify(&self) -> VerifiedTransfer {
        verify_settled_transfer(self.anchor, black_box(&self.records), black_box(&self.wire))
            .unwrap()
    }
}

#[test]
#[ignore = "requires the public fixture expanded by the verification cost study"]
fn certified_payments() {
    let input = env::var("BOTHO_CT_COST_FIXTURE").unwrap();
    let output = env::var("BOTHO_CT_COST_SAMPLES").unwrap();
    let rounds = env::var("BOTHO_CT_COST_ROUNDS")
        .unwrap_or_else(|_| "11".into())
        .parse::<usize>()
        .unwrap();
    assert!(rounds > 0);
    let cases: Vec<Captured> = serde_json::from_slice(&fs::read(input).unwrap()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut payments: Vec<_> = cases
        .into_iter()
        .map(|c| Payment::from_capture(c, &temp.path().join("committee.json")))
        .collect();
    let mut order: Vec<_> = (0..payments.len()).collect();
    let mut rng = StdRng::seed_from_u64(20261206);
    for _ in 0..rounds {
        order.shuffle(&mut rng);
        for &index in &order {
            let payment = &mut payments[index];
            let start = Instant::now();
            let verified = payment.verify();
            let nanos = u64::try_from(start.elapsed().as_nanos()).unwrap();
            assert_eq!(black_box(verified.outputs), payment.sample.outputs);
            payment.sample.nanos.push(nanos);
        }
    }
    let samples: Vec<_> = payments.into_iter().map(|p| p.sample).collect();
    fs::write(output, serde_json::to_vec_pretty(&samples).unwrap()).unwrap();
}
