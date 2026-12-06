//! Replay only public certified fixture blocks into a disposable restored
//! ledger.
use super::*;
use crate::{
    consensus::{
        ct::Committee,
        lottery::{
            compute_pool_accounting, draw_lottery_winners_seeded, lottery_seed_v2, reward_cap,
        },
    },
    ledger::DerivationContext,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

fn owned_row(ledger: &ConfidentialLedger, id: &UtxoId) -> Result<Value> {
    let (utxo, context) = ledger.inner.get_output_derivation_context(id)?;
    let (base, lottery) = match context {
        DerivationContext::Direct { base_index, .. } => (base_index, None),
        DerivationContext::Lottery {
            base_index,
            height,
            ordinal,
            tweak,
        } => (
            base_index,
            Some(
                json!({"version":2,"baseIndex":base_index,"height":height,"ordinal":ordinal,"tweak":hex::encode(tweak)}),
            ),
        ),
    };
    // The legacy wallet RPC encodes coinbase as MAX. The ledger indexes the
    // same output at zero. Direct payment rows retain their own output index.
    let coinbase = lottery.is_none()
        && id.output_index == 0
        && ledger.block(utxo.created_at)?.hash() == id.tx_hash;
    Ok(json!({
        "tx_hash":id.tx_hash, "output_index":if coinbase {u32::MAX} else {id.output_index},
        "crypto_output_index":base,"coinbase":coinbase,"lottery":lottery.is_some(),"lottery_context":lottery,
        "amount":utxo.output.amount,"created_at":utxo.created_at,"target_key":utxo.output.target_key,
        "public_key":utxo.output.public_key,"subaddress_index":0,"kem_ciphertext":utxo.output.kem_ciphertext,
    }))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let mut file = BufWriter::new(fs::File::create(path)?);
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    Ok(())
}

#[test]
#[ignore = "reapplies certified blocks to a disposable restored rehearsal ledger"]
fn replay_settled_fee_returns() -> Result<()> {
    let dir = PathBuf::from(env::var("BOTHO_FEE_RETURN_DIR")?);
    let config = dir.join("committee.json");
    let committee = Committee::load(&config, Network::Mainnet)?;
    let source = ConfidentialLedger::open(&dir.join("after"), Network::Mainnet)?;
    let replay = ConfidentialLedger::open(&dir.join("before"), Network::Mainnet)?;
    let start = replay.state()?;
    let end = source.state()?;
    ensure!(
        start.height == 17885 && end.height == 18114,
        "expected merchant study checkpoints"
    );
    let cfg = lottery_v2::canonical_config();
    ensure!(matches!(
        cfg.draw_config.selection_mode,
        bth_cluster_tax::SelectionMode::Uniform
    ));
    ensure!(cfg.draw_config.winners_per_draw == 4);
    let fees_to_model: Vec<u64> = serde_json::from_reader(fs::File::open(dir.join("fees.json"))?)?;
    ensure!(!fees_to_model.is_empty() && fees_to_model.windows(2).all(|fees| fees[0] < fees[1]));
    let mut tickets = BTreeMap::new();
    let mut draws = Vec::new();
    for h in start.height + 1..=end.height {
        let b = source.block(h)?;
        let parent = replay.state()?;
        ensure!(parent.height + 1 == h && parent.tip_hash == b.header.prev_block_hash);
        let cert = source
            .certificate(h)?
            .context("missing archived certificate")?;
        let verified = committee.verify_certificate(&cert, h, parent.tip_hash)?;
        let candidate = source.candidate_block(h, verified.block())?;
        let fees = b.lottery_summary.total_fees;
        if fees > 0 {
            ensure!(b.transactions.is_empty() && candidate.transfers.len() == 1);
            let previous = replay.block(parent.height)?;
            let seed = lottery_seed_v2(
                &previous.header.pow_hash(),
                &previous.header.prev_block_hash,
                h,
            );
            let candidates = {
                let txn = replay.inner.env.read_txn()?;
                replay.inner.production_view(&txn).lottery_candidates(
                    &b,
                    &seed,
                    &cfg.draw_config,
                )?
            };
            let reserve = replay.lottery_pool()?;
            let emission = b.minting_tx.lottery_emission_share();
            let cap = reward_cap(&candidates, h, b.minting_tx.reward, &cfg);
            let acct = compute_pool_accounting(fees, emission, reserve, cap, &cfg);
            let draw = draw_lottery_winners_seeded(&candidates, fees, &acct, h, &seed, &cfg);
            ensure!(
                draw.seed == b.lottery_summary.lottery_seed
                    && draw.winners.len() == b.lottery_outputs.len()
            );
            let mut repriced = BTreeMap::new();
            for fee in &fees_to_model {
                let pool = compute_pool_accounting(*fee, emission, reserve, cap, &cfg);
                let alternative =
                    draw_lottery_winners_seeded(&candidates, *fee, &pool, h, &seed, &cfg);
                ensure!(alternative.winners.len() == 4 && draw.winners.len() == 4);
                let mut amounts = Vec::new();
                for (base, alt) in draw.winners.iter().zip(alternative.winners) {
                    ensure!(alt.utxo_id == base.utxo_id);
                    amounts.push(alt.payout);
                }
                let total = amounts.iter().sum::<u64>();
                ensure!(pool.fee_burn + total == *fee && pool.carryover_after(total) == 0);
                repriced.insert(fee.to_string(), amounts);
            }
            let mut members = Vec::new();
            for c in &candidates {
                ensure!(c.is_eligible(h, &cfg.draw_config));
                let id = UtxoId::from_bytes(&c.id).context("candidate outpoint")?;
                let key = hex::encode(c.id);
                if !tickets.contains_key(&key) {
                    tickets.insert(key.clone(), owned_row(&replay, &id)?);
                }
                ensure!(
                    tickets[&key]["amount"] == c.value
                        && tickets[&key]["created_at"] == c.creation_block
                );
                members.push(key);
            }
            let winners = b
                .lottery_outputs
                .iter()
                .zip(&draw.winners)
                .enumerate()
                .map(|(i, (o, w))| {
                    ensure!(o.winner_utxo_id() == w.utxo_id && o.payout == w.payout);
                    let award = UtxoId::new(b.hash(), u32::try_from(i)? + 1);
                    let key = hex::encode(award.to_bytes());
                    tickets.insert(key.clone(), owned_row(&source, &award)?);
                    Ok(json!({"source":hex::encode(w.utxo_id),"award":key,"pico":w.payout}))
                })
                .collect::<Result<Vec<_>>>()?;
            let paid: u64 = draw.winners.iter().map(|w| w.payout).sum();
            ensure!(
                paid == b.lottery_summary.pool_distributed
                    && acct.fee_burn == b.lottery_summary.amount_burned
            );
            draws.push(json!({"height":h,"tip":hex::encode(b.hash()),"tx":hex::encode(transaction_id(&candidate.transfers[0])),
                "seed":hex::encode(seed),"reserve":reserve.to_string(),"emission":emission,"fees":fees,"burn":acct.fee_burn,
                "beforeCap":acct.available.to_string(),"cap":cap,"paid":paid,"carry":acct.carryover_after(paid).to_string(),
                "members":members,"winners":winners,"repriced":repriced}));
        } else {
            ensure!(
                candidate.transfers.is_empty()
                    && b.transactions.is_empty()
                    && b.lottery_outputs.is_empty()
            );
        }
        ensure!(replay.apply_certified(&candidate, &verified)? == b.hash());
    }
    ensure!(draws.len() == 5);
    let expected: Value = serde_json::from_reader(fs::File::open(dir.join("after.json"))?)?;
    let receipt = replay.export_snapshot(&dir.join("replayed.snapshot"), &config)?;
    ensure!(receipt.state_root == expected["state_root"] && receipt.tip == expected["tip"]);
    write_json(&dir.join("tickets.json"), &tickets)?;
    write_json(&dir.join("draws.json"), &draws)?;
    Ok(())
}
