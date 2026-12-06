//! Measure validator work at the original accepted parent of certified
//! payments.
use super::*;
use crate::consensus::ct::Committee;
use serde_json::json;
use std::{env, fs, path::PathBuf, time::Instant};

#[test]
#[ignore = "requires copies of the signed rehearsal ledger sources"]
fn ledger_payments() -> Result<()> {
    let root = PathBuf::from(env::var("BOTHO_CT_COST_LEDGERS")?);
    let output = env::var("BOTHO_CT_COST_LEDGER_SAMPLES")?;
    let mut series = Vec::new();
    for label in ["cold", "advancing", "capped"] {
        let arm = root.join(label);
        let config = arm.join("committee.json");
        let committee = Committee::load(&config, Network::Mainnet)?;
        let dir = tempfile::tempdir_in(&root)?;
        let ledger = ConfidentialLedger::fork(
            &arm.join("before"),
            &dir.path().join("replay"),
            Network::Mainnet,
            committee.anchor,
        )?;
        ledger.enroll(
            committee.digest,
            committee.anchor_height,
            committee.anchor,
            None,
        )?;
        let source = ConfidentialLedger::open(&arm.join("after"), Network::Mainnet)?;
        let start = ledger.state()?;
        let end = source.state()?;
        let mut rows = Vec::new();
        for height in start.height + 1..=end.height {
            let parent = ledger.state()?;
            let cert = source.certificate(height)?.context("missing certificate")?;
            let verified = committee.verify_certificate(&cert, height, parent.tip_hash)?;
            let candidate = source.candidate_block(height, verified.block())?;
            let mut times = Vec::new();
            let mut funding_times = Vec::new();
            let mut anchor_times = Vec::new();
            let mut origin = None;
            let mut inputs = 0;
            let mut outputs = 0;
            let tx = if let [wire] = candidate.transfers.as_slice() {
                // Warm the authenticated funding and spent-output lookup path. Each
                // measurement starts a new read transaction at the same accepted tip.
                for pass in 0..=11 {
                    let now = Instant::now();
                    let txn = ledger.inner.env.read_txn()?;
                    let checked = ledger.batch(&txn, &candidate.native, &candidate.transfers)?;
                    let elapsed = u64::try_from(now.elapsed().as_nanos())?;
                    ensure!(checked.ids == [transaction_id(wire)]);
                    inputs = checked.images.len();
                    outputs = checked.targets.len();
                    if pass > 0 {
                        times.push(elapsed);
                    }
                }
                // Time two nested parts separately from the full batch samples.
                let txn = ledger.inner.env.read_txn()?;
                let p = ledger.inner.ct_parent(&txn, parent.tip_hash)?;
                let refs = settled_references(
                    wire,
                    u32::from_le_bytes(Network::Mainnet.magic_bytes()),
                    p.genesis,
                    parent.tip_hash,
                    parent.height,
                )
                .map_err(|s| anyhow!(s))?;
                for pass in 0..=11 {
                    let now = Instant::now();
                    let (anchor, records) =
                        ledger.funding_records(&txn, &p, &refs, &mut BTreeMap::new())?;
                    let funding_ns = u64::try_from(now.elapsed().as_nanos())?;
                    ensure!(records.len() == refs.len());
                    let now = Instant::now();
                    let measured = ledger.inner.ct_anchor(&txn, &p, anchor.epoch)?;
                    let anchor_ns = u64::try_from(now.elapsed().as_nanos())?;
                    ensure!(measured.gross_issuance == anchor.gross_issuance);
                    origin = Some(anchor.epoch);
                    if pass > 0 {
                        funding_times.push(funding_ns);
                        anchor_times.push(anchor_ns);
                    }
                }
                Some(hex::encode(transaction_id(wire)))
            } else {
                ensure!(candidate.transfers.is_empty());
                None
            };
            let now = Instant::now();
            let hash = ledger.apply_certified(&candidate, &verified)?;
            let apply_ns = u64::try_from(now.elapsed().as_nanos())?;
            ensure!(hash == verified.block());
            rows.push(json!({"height":height,"block":hex::encode(hash),"tx":tx,"batch_ns":times,"funding_ns":funding_times,"anchor_ns":anchor_times,"epoch":origin,"inputs":inputs,"outputs":outputs,"apply_ns":apply_ns}));
        }
        let expected = source.export_snapshot(&dir.path().join("source.snapshot"), &config)?;
        let actual = ledger.export_snapshot(&dir.path().join("replayed.snapshot"), &config)?;
        ensure!(expected.state_root == actual.state_root && expected.tip == actual.tip);
        series.push(
            json!({"arm":label,"start_height":start.height,"end_height":end.height,
            "tip":actual.tip,"state_root":actual.state_root,"blocks":rows}),
        );
    }
    fs::write(output, serde_json::to_vec_pretty(&series)?)?;
    Ok(())
}
