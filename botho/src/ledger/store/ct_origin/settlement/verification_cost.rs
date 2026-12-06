//! Measure validator work at the original accepted parent of certified
//! payments.
use super::*;
use crate::consensus::ct::Committee;
use serde_json::json;
use std::{env, fs, path::PathBuf, time::Instant};

fn warm_batch(
    ledger: &ConfidentialLedger,
    candidate: &CandidateBlock,
    wire: &[u8],
) -> Result<serde_json::Value> {
    let mut times = Vec::new();
    let mut funding_times = Vec::new();
    let mut anchor_times = Vec::new();
    let mut origin = None;
    let mut inputs = 0;
    let mut outputs = 0;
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
    let p = ledger
        .inner
        .ct_parent(&txn, candidate.native.header.prev_block_hash)?;
    let refs = settled_references(
        wire,
        u32::from_le_bytes(Network::Mainnet.magic_bytes()),
        p.genesis,
        candidate.native.header.prev_block_hash,
        p.block.height(),
    )
    .map_err(|s| anyhow!(s))?;
    for pass in 0..=11 {
        let now = Instant::now();
        let (anchor, records) = ledger.funding_records(&txn, &p, &refs, &mut BTreeMap::new())?;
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
    Ok(
        json!({"tx":hex::encode(transaction_id(wire)), "batch_ns":times, "funding_ns":funding_times,
              "anchor_ns":anchor_times, "epoch":origin, "inputs":inputs, "outputs":outputs}),
    )
}

#[test]
#[ignore = "requires copies of the signed rehearsal ledger sources"]
fn ledger_payments() -> Result<()> {
    replay("BOTHO_CT_COST_LEDGER_SAMPLES", false, warm_batch)
}

#[test]
#[ignore = "requires copies of the signed rehearsal ledger sources"]
fn payment_validation_lifecycle() -> Result<()> {
    let reopen = env::var_os("BOTHO_CT_VALIDATION_REOPEN").is_some();
    replay(
        "BOTHO_CT_VALIDATION_SAMPLES",
        reopen,
        |ledger, candidate, wire| {
            let now = Instant::now();
            let tx = ledger.submit_transfer(wire.to_vec())?;
            let admission = u64::try_from(now.elapsed().as_nanos())?;
            ensure!(tx == transaction_id(wire));
            let now = Instant::now();
            let proposed = ledger.save_proposal(candidate)?;
            let proposal = u64::try_from(now.elapsed().as_nanos())?;
            let now = Instant::now();
            let validated = ledger.validate_candidate(candidate)?;
            let validation = u64::try_from(now.elapsed().as_nanos())?;
            ensure!(proposed == candidate.native.hash() && validated == proposed);
            Ok(
                json!({"tx":hex::encode(tx),"admit_ns":admission,"proposal_ns":proposal,"validate_ns":validation}),
            )
        },
    )
}

#[test]
#[ignore = "requires copies of the signed rehearsal ledger sources"]
fn cold_and_warm_batches() -> Result<()> {
    replay(
        "BOTHO_CT_VALIDATION_SAMPLES",
        false,
        |ledger, candidate, wire| {
            let mut cold = Vec::new();
            let mut warm = Vec::new();
            let id = transaction_id(wire);
            for _ in 0..11 {
                // The same database pages can be resident, but each handle starts
                // with a fresh process-local issuance cache.
                let fresh = ConfidentialLedger {
                    inner: Ledger::existing_tables(
                        ledger.inner.env.clone(),
                        ledger.inner.network(),
                    )?,
                };
                for times in [&mut cold, &mut warm] {
                    let now = Instant::now();
                    let txn = fresh.inner.env.read_txn()?;
                    let checked = fresh.batch(&txn, &candidate.native, &candidate.transfers)?;
                    let nanos = u64::try_from(now.elapsed().as_nanos())?;
                    ensure!(checked.ids == [id]);
                    times.push(nanos);
                }
            }
            Ok(json!({"tx":hex::encode(id), "cold_ns":cold, "warm_ns":warm}))
        },
    )
}

#[test]
#[ignore = "requires copies of the signed rehearsal ledger sources"]
fn wallet_payment_terms() -> Result<()> {
    replay(
        "BOTHO_CT_VALIDATION_SAMPLES",
        false,
        |ledger, candidate, wire| {
            let tip = candidate.native.header.prev_block_hash;
            let refs = {
                let read = ledger.inner.env.read_txn()?;
                let p = ledger.inner.ct_parent(&read, tip)?;
                settled_references(
                    wire,
                    u32::from_le_bytes(ledger.inner.network().magic_bytes()),
                    p.genesis,
                    tip,
                    p.block.height(),
                )
                .map_err(|s| anyhow!(s))?
            };
            let terms = || -> Result<serde_json::Value> {
                let (anchor, rows) = ledger.funding_context(tip, &refs)?;
                let records = rows.into_iter().map(|r| r.record).collect::<Vec<_>>();
                let checked =
                    verify_settled_transfer(anchor, &records, wire).map_err(|s| anyhow!(s))?;
                Ok(
                    json!({"tx":hex::encode(transaction_id(wire)), "parent":hex::encode(anchor.tip),
                "epoch":anchor.epoch, "gross_issuance":anchor.gross_issuance.to_string(),
                "funding_digest":hex::encode(checked.funding_digest), "fee_pico":checked.fee}),
                )
            };
            let first = terms()?;
            ensure!(
                first == terms()?,
                "repeated wallet context changed the certified payment terms"
            );
            Ok(first)
        },
    )
}

fn replay(
    output_env: &str,
    reopen: bool,
    measure: impl Fn(&ConfidentialLedger, &CandidateBlock, &[u8]) -> Result<serde_json::Value>,
) -> Result<()> {
    let root = PathBuf::from(env::var("BOTHO_CT_COST_LEDGERS")?);
    let output = env::var(output_env)?;
    let mut series = Vec::new();
    for label in ["cold", "advancing", "capped"] {
        let arm = root.join(label);
        let config = arm.join("committee.json");
        let committee = Committee::load(&config, Network::Mainnet)?;
        let dir = tempfile::tempdir_in(&root)?;
        let mut ledger = ConfidentialLedger::fork(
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
            let mut row = if let [wire] = candidate.transfers.as_slice() {
                if reopen {
                    drop(ledger);
                    ledger =
                        ConfidentialLedger::open(&dir.path().join("replay"), Network::Mainnet)?;
                }
                measure(&ledger, &candidate, wire)?
            } else {
                ensure!(candidate.transfers.is_empty());
                json!({"tx":null,"batch_ns":[],"funding_ns":[],"anchor_ns":[],"epoch":null,"inputs":0,"outputs":0})
            };
            let now = Instant::now();
            let hash = ledger.apply_certified(&candidate, &verified)?;
            let apply_ns = u64::try_from(now.elapsed().as_nanos())?;
            ensure!(hash == verified.block());
            row["height"] = height.into();
            row["block"] = hex::encode(hash).into();
            row["apply_ns"] = apply_ns.into();
            rows.push(row);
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
