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

/// Count all confidential transfers in the closed interval. The fixture roster
/// must exhaust the signed batches before those transfers can serve as privacy
/// cohorts.
#[test]
#[ignore = "requires the signed household-beneficiary packet"]
fn certified_registration_traffic() -> Result<()> {
    let packet = std::path::PathBuf::from(env::var("BOTHO_REGISTRATION_PACKET")?);
    let ledger = ConfidentialLedger::open(
        Path::new(&env::var("BOTHO_BENEFICIARY_LEDGER")?),
        Network::Mainnet,
    )?;
    let committee_path = packet.join("verified/committee.json");
    let cfg: serde_json::Value = serde_json::from_slice(&fs::read(&committee_path)?)?;
    let anchor = cfg["anchor_height"]
        .as_u64()
        .context("missing committee anchor")?;
    let mut previous = cfg["anchor_hash"]
        .as_str()
        .context("missing anchor hash")?
        .to_owned();
    let committee = WalletCommittee::load(&committee_path, Network::Mainnet)?;
    let approved: Vec<Reviewed> =
        serde_json::from_slice(&fs::read(packet.join("verified/quotes.json"))?)?;
    let expected: BTreeMap<_, _> = approved.iter().map(|r| (r.tx.as_str(), r.height)).collect();
    ensure!(expected.len() == approved.len());
    let tip = ledger.state()?;
    let mut records = Vec::new();
    let mut public_bytes = ledger.block(0)?.hash().to_vec();
    let mut seen = BTreeSet::new();
    for h in anchor + 1..=tip.height {
        let block = ledger.block(h)?;
        ensure!(hex::encode(block.header.prev_block_hash) == previous);
        let body = ledger.candidate_block(h, block.hash())?;
        let DecisionProof::Finalized(proof) =
            ledger.wallet_decision_proof(block.header.prev_block_hash, h - 1)?
        else {
            anyhow::bail!("missing decision at {h}");
        };
        let signed = committee.verify(proof, block.header.prev_block_hash, h - 1)?;
        ensure!(signed.hash() == block.hash());
        let txn = ledger.inner.env.read_txn()?;
        let batch = ledger
            .inner
            .meta_db
            .get(&txn, &batch_key(h))?
            .context("missing signed batch")?;
        let offsets = wire::receipt_offsets(batch)?;
        ensure!(body.transfers.len() == offsets.len());
        for (wire, at) in body.transfers.iter().zip(offsets) {
            let mut entry = &batch[at..];
            ensure!(blob(&mut entry, MAX_TX)? == wire);
            let outputs = uint(&mut entry)?;
            let id = transaction_id(wire);
            ensure!(signed.contains(batch, id)?);
            let tx = hex::encode(id);
            ensure!(
                expected.get(tx.as_str()) == Some(&h) && seen.insert(tx.clone()),
                "unaccounted transfer"
            );
            for index in 0..outputs {
                let record = blob(&mut entry, MAX_TX)?;
                public_bytes.extend(id);
                public_bytes.extend(u32::try_from(index)?.to_le_bytes());
                public_bytes.extend(u32::try_from(record.len())?.to_le_bytes());
                public_bytes.extend(record);
            }
            records.push(json!({"height":h,"transaction":tx,"outputs":outputs}));
        }
        previous = hex::encode(block.hash());
    }
    ensure!(previous == hex::encode(tip.tip_hash) && seen.len() == expected.len());
    fs::write(env::var("BOTHO_REGISTRATION_PUBLIC")?, &public_bytes)?;
    let traffic = json!({"firstHeight":anchor+1,"lastHeight":tip.height,"tipHash":previous,
        "signedBlocks":tip.height-anchor,"committee":hex::encode(committee.digest()),"transfers":records});
    fs::write(
        env::var("BOTHO_REGISTRATION_TRAFFIC")?,
        serde_json::to_vec_pretty(&traffic)?,
    )?;
    Ok(())
}
