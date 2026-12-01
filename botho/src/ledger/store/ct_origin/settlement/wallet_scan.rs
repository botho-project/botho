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
