//! Offline measurement for an explicitly supplied, closed fixture ledger.
use super::*;
use crate::consensus::lottery::{
    compute_pool_accounting, draw_lottery_winners_seeded, lottery_seed_v2, reward_cap, split_fees,
};
use serde::Deserialize;
use serde_json::json;
use std::{env, fs};

#[derive(Deserialize)]
struct Reviewed {
    height: u64,
    tx: String,
    block: String,
    quote: Quote,
}

#[derive(Deserialize)]
struct Quote {
    amount: u64,
    fee: u64,
    change: u64,
}

type ObservedOutput = (u64, [u8; 36], u64, bool);

// Private values are fixture-owner observations. The signed batch authenticates
// inclusion, the public fee and encrypted bytes. Only the fixture owners can
// open the amounts.
fn confirmed_outputs(
    ledger: &ConfidentialLedger,
    committee: &WalletCommittee,
    reviewed: &[Reviewed],
) -> Result<Vec<ObservedOutput>> {
    let mut outputs = Vec::new();
    for r in reviewed {
        let id: Hash = hex::decode(&r.tx)?
            .try_into()
            .map_err(|_| anyhow!("invalid transaction id"))?;
        let blk = ledger.block(r.height)?;
        ensure!(hex::encode(blk.hash()) == r.block, "review block mismatch");
        let body = ledger.candidate_block(r.height, blk.hash())?;
        ensure!(body.transfers.len() == 1 && transaction_id(&body.transfers[0]) == id);
        ensure!(blk.transactions.is_empty() && blk.lottery_summary.total_fees == r.quote.fee);
        let parent = blk.header.prev_block_hash;
        let DecisionProof::Finalized(proof) = ledger.wallet_decision_proof(parent, r.height - 1)?
        else {
            anyhow::bail!("missing certificate");
        };
        let verified = committee.verify(proof, parent, r.height - 1)?;
        let txn = ledger.inner.env.read_txn()?;
        let batch = ledger
            .inner
            .meta_db
            .get(&txn, &batch_key(r.height))?
            .context("missing batch")?;
        ensure!(verified.hash() == blk.hash() && verified.contains(batch, id)?);
        drop(txn);
        for (index, value) in [r.quote.amount, r.quote.change].into_iter().enumerate() {
            let index = index as u32;
            let settled = ledger.output(id, index)?;
            ensure!(settled.height == r.height && !settled.bytes.is_empty());
            let key = UtxoId::new(id, index).to_bytes();
            outputs.push((
                r.height,
                key,
                value,
                ledger.inner.get_utxo_by_id(&key)?.is_some(),
            ));
        }
    }

    Ok(outputs)
}

#[test]
#[ignore = "requires a closed local candidate ledger, its committee, and wallet observations"]
fn certified_fee_beneficiaries() -> Result<()> {
    let ledger = ConfidentialLedger::open(
        Path::new(&env::var("BOTHO_BENEFICIARY_LEDGER")?),
        Network::Mainnet,
    )?;
    let committee = WalletCommittee::load(
        Path::new(&env::var("BOTHO_BENEFICIARY_COMMITTEE")?),
        Network::Mainnet,
    )?;
    let mut reviewed: Vec<Reviewed> =
        serde_json::from_slice(&fs::read(env::var("BOTHO_BENEFICIARY_QUOTES")?)?)?;
    reviewed.sort_by_key(|r| r.height);
    let first = reviewed.first().context("empty fixture")?.height;
    let tip = ledger.state()?;
    let cfg = lottery_v2::canonical_config();
    let outputs = confirmed_outputs(&ledger, &committee, &reviewed)?;
    let mut native_awards = Vec::new();
    for payment in &reviewed {
        let block = ledger.block(payment.height)?;
        for (i, award) in block.lottery_outputs.iter().enumerate() {
            let id = UtxoId::new(block.hash(), u32::try_from(i)? + 1).to_bytes();
            native_awards.push((payment.height, id, award.payout));
        }
    }
    // Reconstruct each pre-draw reserve from the measured terminal balance and
    // every committed intervening credit and award, including empty blocks that
    // distribute carryover.
    let mut reserve = ledger.lottery_pool()?;
    let mut rows = Vec::new();
    for h in (first..=tip.height).rev() {
        let b = ledger.block(h)?;
        let fees = b.lottery_summary.total_fees;
        let (credit, burn) = split_fees(fees, &cfg);
        let emission = b.minting_tx.lottery_emission_share();
        let paid: u64 = b.lottery_outputs.iter().map(|o| o.payout).sum();
        ensure!(
            paid == b.lottery_summary.pool_distributed && burn == b.lottery_summary.amount_burned
        );
        let before = (reserve + u128::from(paid))
            .checked_sub(u128::from(credit) + u128::from(emission))
            .context("reserve underflow")?;
        reserve = before;
        if !reviewed.iter().any(|r| r.height == h) {
            continue;
        }
        let p = ledger.block(h - 1)?;
        ensure!(p.hash() == b.header.prev_block_hash);
        let seed = lottery_seed_v2(&p.header.pow_hash(), &p.header.prev_block_hash, h);
        let txn = ledger.inner.env.read_txn()?;
        let view = ledger.inner.production_view(&txn);
        let candidates = view.lottery_candidates(&b, &seed, &cfg.draw_config)?;
        let mut candidate_sources = BTreeMap::new();
        for c in &candidates {
            let id = UtxoId::from_bytes(&c.id).context("invalid candidate outpoint")?;
            let hash = v2::stored_block_hash(&ledger.inner, &txn, c.creation_block)?
                .context("missing creating block")?;
            let source = if hash != id.tx_hash {
                "nativePayment"
            } else if id.output_index == 0 {
                "coinbase"
            } else {
                "priorAward"
            };
            *candidate_sources.entry(source).or_insert(0u64) += 1;
        }
        let cap = reward_cap(&candidates, h, b.minting_tx.reward, &cfg);
        let acct = compute_pool_accounting(fees, emission, before, cap, &cfg);
        let draw = draw_lottery_winners_seeded(&candidates, fees, &acct, h, &seed, &cfg);
        ensure!(
            b.lottery_summary.lottery_seed == draw.seed
                && draw.winners.len() == b.lottery_outputs.len()
        );
        let mut winners = Vec::new();
        for (award, winner) in b.lottery_outputs.iter().zip(draw.winners) {
            let id = UtxoId::new(award.winner_tx_hash, award.winner_output_index);
            ensure!(id.to_bytes() == winner.utxo_id && award.payout == winner.payout);
            let (source, context) = view.output_context(&id)?;
            let kind = match context {
                StoredContext::Lottery { .. } => "priorAward",
                StoredContext::Direct { .. }
                    if id.output_index == 0
                        && block_at(ledger.inner.blocks_db, &txn, source.created_at)?.hash()
                            == id.tx_hash =>
                {
                    "coinbase"
                }
                StoredContext::Direct { .. } => "nativePayment",
            };
            winners
                .push(json!({"source":hex::encode(id.to_bytes()),"kind":kind,"pico":award.payout}));
        }
        let meets_age_and_value = |birth, value| {
            h.checked_sub(birth).is_some_and(|age| {
                (cfg.draw_config.min_utxo_age..=cfg.draw_config.circulation_window).contains(&age)
            }) && value >= cfg.draw_config.min_utxo_value
        };
        let mature: Vec<_> = outputs
            .iter()
            .filter(|(birth, _, value, _)| meets_age_and_value(*birth, *value))
            .collect();
        let control: Vec<_> = native_awards
            .iter()
            .filter(|(birth, _, value)| meets_age_and_value(*birth, *value))
            .collect();
        let members: BTreeSet<_> = candidates.iter().map(|c| c.id).collect();
        rows.push(json!({"height":h,"hash":hex::encode(b.hash()),"candidates":candidates.len(),"candidateSources":candidate_sources,
            "sameBlockMatureAwards":control.len(),"sameBlockAwardsInDraw":control.iter().filter(|r|members.contains(&r.1)).count(),
            "reviewedMatureAboveDust":mature.len(),"matureInDraw":mature.iter().filter(|r|members.contains(&r.1)).count(),
            "matureInNativeTable":mature.iter().filter(|r|r.3).count(),"fees":fees,"poolCredit":credit,"emission":emission,
            "burn":burn,"paid":paid,"winners":winners}));
    }
    rows.reverse();
    ensure!(
        rows.len() == reviewed.len(),
        "duplicate or missing payment height"
    );
    let out = json!({"tipHeight":tip.height,"tipHash":hex::encode(tip.tip_hash),"committeeDigest":hex::encode(committee.digest()),
        "confirmedTransfers":reviewed.len(),"confirmedOutputs":outputs.len(),"minimumAge":cfg.draw_config.min_utxo_age,
        "minimumValuePico":cfg.draw_config.min_utxo_value,"openingReserve":reserve.to_string(),
        "closingReserve":ledger.lottery_pool()?.to_string(),"draws":rows});
    fs::write(
        env::var("BOTHO_BENEFICIARY_RESULT")?,
        serde_json::to_vec_pretty(&out)?,
    )?;
    Ok(())
}
