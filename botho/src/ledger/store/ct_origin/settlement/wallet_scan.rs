//! Public funding history for local wallet discovery. Page boundaries depend
//! only on the committed block, independently of any wallet or spend request.
use super::*;
use serde_json::{json, Value};

const TRANSFERS_PER_PAGE: usize = 8;

impl ConfidentialLedger {
    pub(crate) fn wallet_scan_funding(
        &self,
        height: u64,
        offset: usize,
        through: u64,
    ) -> Result<Value> {
        let ledger = &self.inner;
        let txn = ledger.env.read_txn()?;
        ensure!(
            height > 0 && height <= through && through <= ledger.chain_state_in(&txn)?.height,
            "height outside funding history"
        );
        ensure!(
            ledger.meta_db.get(&txn, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "certified wallet ledger required"
        );
        let network = u32::from_le_bytes(ledger.network().magic_bytes());
        let genesis = ledger.production_view(&txn).genesis_hash()?;
        let mut pages = Vec::new();
        let mut length = 0;
        for h in height..=through.min(height.saturating_add(31)) {
            let (page, partial) = self.funding_page(
                &txn,
                h,
                if h == height { offset } else { 0 },
                network,
                genesis,
            )?;
            let size = serde_json::to_vec(&page)?.len();
            ensure!(size <= 3 * 1024 * 1024, "funding page exceeds detail limit");
            if length + size > 3 * 1024 * 1024 {
                break;
            }
            length += size;
            pages.push(page);
            if partial {
                break;
            }
        }
        Ok(Value::Array(pages))
    }

    fn funding_page(
        &self,
        txn: &RoTxn<'_>,
        height: u64,
        offset: usize,
        network: u32,
        genesis: Hash,
    ) -> Result<(Value, bool)> {
        let ledger = &self.inner;
        let block = block_at(ledger.blocks_db, txn, height)?;
        authenticate_body(txn, ledger.contexts_db, ledger.meta_db, &block)?;
        let id = block.hash();
        let parent = block.header.prev_block_hash;
        let batch = if block.header.version == VERSION {
            ensure!(
                ledger.meta_db.get(txn, &cert_key(height))?.is_some(),
                "missing certified block"
            );
            ledger
                .meta_db
                .get(txn, &batch_key(height))?
                .context("missing confidential batch")?
        } else {
            &[]
        };
        let offsets = if batch.is_empty() {
            Vec::new()
        } else {
            wire::receipt_offsets(batch)?
        };
        let native_count = block.transactions.len();
        let count = native_count + offsets.len();
        ensure!(
            offset == 0 || (offset < count && offset % TRANSFERS_PER_PAGE == 0),
            "invalid funding page offset"
        );
        let end = (offset + TRANSFERS_PER_PAGE).min(count);
        let mut records = Vec::new();
        let mut images = Vec::new();
        let mint = &block.minting_tx;
        if offset == 0 && mint.reward > 0 {
            records.push(json!({"kind":"reward","id":hex::encode(id),"index":0,"createdAt":height,
                "amount":mint.reward.to_string(),"publicKey":hex::encode(mint.public_key),
                "targetKey":hex::encode(mint.target_key),"kemCiphertext":mint.kem_ciphertext.as_ref().map(hex::encode)}));
        }
        for i in offset..end {
            if let Some(payment) = block.transactions.get(i) {
                images.extend(payment.key_images().into_iter().map(hex::encode));
            } else {
                let mut rest = &batch[offsets[i - native_count]..];
                let raw = blob(&mut rest, MAX_TX)?;
                let hash = hex::encode(transaction_id(raw));
                images.extend(
                    bth_ct1_archive::committed_key_images(
                        raw,
                        network,
                        genesis,
                        parent,
                        height - 1,
                    )
                    .map_err(anyhow::Error::msg)?
                    .into_iter()
                    .map(hex::encode),
                );
                let outputs = uint(&mut rest)?;
                for index in 0..outputs {
                    let bytes = blob(&mut rest, MAX_TX)?;
                    records.push(json!({"kind":"payment","id":hash,"index":index,"createdAt":height,"output":hex::encode(bytes)}));
                }
            }
        }
        Ok((
            json!({"height":height,"block":hex::encode(id),"parent":hex::encode(parent),"offset":offset,
            "nextOffset":(end<count).then_some(end),"records":records,"keyImages":images}),
            end < count,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{ChainState, UtxoSnapshot};
    use bth_account_keys::AccountKey;
    use rand::{rngs::StdRng, SeedableRng};

    #[test]
    fn scan_and_funding_context_agree_on_miner_payout_at_first_halving() -> Result<()> {
        const BTH: u64 = 1_000_000_000_000;
        let first = crate::monetary::mainnet_policy().halving_interval;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("native");
        let network = Network::Mainnet;
        let ledger = Ledger::open_for_network(&path, network)?;
        // Seed the parent only. All following blocks go through the native block
        // writer.
        let state = ChainState {
            height: first - 2,
            difficulty: u64::MAX,
            total_mined: u128::from(first - 2) * u128::from(50 * BTH),
            ..Default::default()
        };
        let snapshot = UtxoSnapshot::new(state.height, [0; 32], state, vec![], vec![], vec![])?;
        ledger.seed_fixture_snapshot_unvalidated(&snapshot)?;
        let miner = AccountKey::random(&mut StdRng::seed_from_u64(904));
        let address =
            crate::ledger::store::block_validation_tests::kem_address(miner.default_subaddress());
        let mut refs = Vec::new();
        let mut tip = ledger.get_tip()?;
        for h in first - 1..=first + 30 {
            let state = ledger.get_chain_state()?;
            let reward = crate::block::calculate_block_reward(h, state.total_mined);
            let mut next = Block::new_template(&tip, &address, state.difficulty, reward);
            next.header.timestamp = state.fast_chain_timestamp();
            next.minting_tx.timestamp = next.header.timestamp;
            while !next.header.is_valid_pow() {
                next.header.nonce += 1;
            }
            next.minting_tx.nonce = next.header.nonce;
            tip = ledger.seal_block(next)?;
            ledger.add_block(&tip)?;
            if (first..first + 20).contains(&h) {
                refs.push((tip.hash(), 0));
            }
        }

        let hash = tip.hash();
        drop(ledger);
        let fork = ConfidentialLedger::fork(&path, &dir.path().join("candidate"), network, hash)?;
        fork.enroll([4; 32], tip.height(), hash, None)?;
        let scan = fork.wallet_scan_funding(first - 1, 0, tip.height())?;
        let pages = scan.as_array().context("missing scan pages")?;
        assert_eq!(pages.len(), 32);
        assert_eq!(pages[0]["records"][0]["amount"], (50 * BTH).to_string());
        let (anchor, records) = fork.funding_context(hash, &refs)?;
        assert_eq!(anchor.gross_issuance, 31 * u128::from(25 * BTH));
        // Every output in this short suffix is younger than the lottery minimum age.
        // The unpaid share remains in the actual ledger pool.
        let pool = fork.lottery_pool()?;
        assert_eq!(pool, 31 * u128::from(2 * BTH + BTH / 2));
        assert_eq!(
            anchor.gross_issuance - pool,
            31 * u128::from(22 * BTH + BTH / 2)
        );
        assert_eq!(records.len(), 20);
        for (page, funded) in pages.iter().skip(1).zip(records) {
            let scanned = &page["records"][0];
            let SettledRecord::Reward(coin) = funded.record else {
                anyhow::bail!("expected a coinbase");
            };
            assert_eq!(scanned["id"], hex::encode(coin.block));
            assert_eq!(scanned["amount"], (25 * BTH).to_string());
            assert_eq!(coin.amount, 22 * BTH + BTH / 2);
            assert_eq!(
                coin.amount,
                crate::monetary::miner_payout(coin.height, 25 * BTH)
            );
        }
        Ok(())
    }
}
