//! Detached CT validation against a single read transaction on a protocol 10
//! store.
use super::*;
use crate::ledger::lottery_v2::{stored_records, StoredContext};
use anyhow::{anyhow, ensure, Context, Result};
use bth_ct1_archive::{funding_height, verify_at_ledger, LedgerAnchor, ORIGIN_EPOCH_BLOCKS};
use heed::{EnvFlags, RoTxn};
use serde::Serialize;

#[derive(Serialize)]
pub struct DomesticTransfer {
    pub parent_height: u64,
    pub parent_hash: String,
    pub genesis: String,
    pub origin: String,
    pub gross_issuance_picocredits: String,
    pub inclusion_height: u64,
    pub fee_picocredits: String,
    pub inputs: usize,
    pub outputs: usize,
}

type Blocks = Database<U64<heed::byteorder::LE>, Bytes>;

fn block_at(blocks: Blocks, txn: &RoTxn<'_>, height: u64) -> Result<Block> {
    let row = blocks
        .get(txn, &height)?
        .with_context(|| format!("canonical block {height} unavailable"))?;
    let block: Block = crate::ledger::experimental::decode(row)?;
    ensure!(
        block.height() == height,
        "block height disagrees with its database key"
    );
    Ok(block)
}

fn epoch_total(
    txn: &RoTxn<'_>,
    blocks: Blocks,
    meta: Database<Bytes, Bytes>,
    contexts: Database<Bytes, Bytes>,
    parent: &Block,
    epoch: u64,
) -> Result<u128> {
    let height = parent.height();
    let start = epoch
        .checked_mul(ORIGIN_EPOCH_BLOCKS)
        .context("origin epoch overflow")?
        .max(1);
    ensure!(start <= height, "origin has no accepted issuance");
    if height < ORIGIN_EPOCH_BLOCKS {
        // There is only one domestic origin here. A V2 snapshot retains its exact
        // gross issuance even when it has pruned the earlier blocks.
        let value = meta
            .get(txn, META_TOTAL_MINED)?
            .context("missing gross issuance")?;
        return Ok(u128::from_le_bytes(
            value.try_into().context("gross issuance width")?,
        ));
    }
    let last = (epoch * ORIGIN_EPOCH_BLOCKS)
        .saturating_add(ORIGIN_EPOCH_BLOCKS - 1)
        .min(height);
    // The accepted database indexes the canonical chain by height. Walk backward
    // from the accepted tip or the immediate successor of a completed epoch.
    let mut expected = if last == height {
        parent.hash()
    } else {
        block_at(blocks, txn, last + 1)?.header.prev_block_hash
    };
    let mut total = 0u128;
    for h in (start..=last).rev() {
        let block = block_at(blocks, txn, h)?;
        ensure!(
            block.hash() == expected,
            "broken domestic issuance history at {h}"
        );
        stored_records(&block, |id| {
            let raw = contexts
                .get(txn, &id.to_bytes())
                .map_err(|err| LedgerError::Database(err.to_string()))?
                .ok_or_else(|| LedgerError::InconsistentRecord("missing payout context".into()))?;
            StoredContext::decode(raw)
        })?;
        total = total
            .checked_add(u128::from(block.minting_tx.reward))
            .context("domestic issuance overflow")?;
        expected = block.header.prev_block_hash;
    }
    Ok(total)
}

/// Verify one detached candidate against the named parent on an existing local
/// ledger. The caller independently pins the confidential funding set. No CT
/// outputs are present in the protocol 10 block store and this operation never
/// admits a transaction.
pub fn verify_detached_domestic_transfer(
    path: &Path,
    network: Network,
    expected_tip: [u8; 32],
    funding: &[u8],
    funding_root: [u8; 32],
    tx: &[u8],
) -> Result<DomesticTransfer> {
    let created = funding_height(funding, funding_root).map_err(|s| anyhow!(s))?;
    let epoch = created / ORIGIN_EPOCH_BLOCKS;
    // SAFETY: Open an existing LMDB environment read-only with normal reader
    // locking. Every table read and the key-image checks share this transaction.
    let env = unsafe {
        EnvOpenOptions::new()
            .max_dbs(9)
            .flags(EnvFlags::READ_ONLY)
            .open(path)
    }?;
    let txn = env.read_txn()?;
    let meta: Database<Bytes, Bytes> = env
        .open_database(&txn, Some("meta"))?
        .context("missing metadata")?;
    ensure!(
        meta.get(&txn, v2::SCHEMA_KEY)? == Some(v2::LEDGER_SCHEMA_V2),
        "production V2 ledger required"
    );
    let blocks: Blocks = env
        .open_database(&txn, Some("blocks"))?
        .context("missing blocks")?;
    let images: Database<Bytes, Bytes> = env
        .open_database(&txn, Some("key_images"))?
        .context("missing key images")?;
    let genesis = block_at(blocks, &txn, 0)?.hash();
    ensure!(
        genesis == Block::genesis_for_network(network).hash(),
        "wrong ledger network"
    );
    ensure!(
        meta.get(&txn, META_TIP_HASH)? == Some(&expected_tip),
        "accepted parent differs from checkpoint"
    );
    let height = u64::from_le_bytes(
        meta.get(&txn, META_HEIGHT)?
            .context("missing height")?
            .try_into()
            .context("height width")?,
    );
    let parent = block_at(blocks, &txn, height)?;
    ensure!(
        parent.hash() == expected_tip,
        "tip block differs from checkpoint"
    );
    let contexts = env
        .open_database(&txn, Some(v2::CONTEXTS_TABLE))?
        .context("missing derivation contexts")?;
    let issued = epoch_total(&txn, blocks, meta, contexts, &parent, epoch)?;
    let anchor = LedgerAnchor {
        network: u32::from_le_bytes(network.magic_bytes()),
        genesis,
        height,
        tip: expected_tip,
        epoch,
        gross_issuance: issued,
    };
    let checked = verify_at_ledger(anchor, funding, funding_root, tx).map_err(|s| anyhow!(s))?;
    for image in &checked.key_images {
        ensure!(
            images.get(&txn, image)?.is_none(),
            "key image already spent at accepted parent"
        );
    }
    let mut origin = vec![0];
    origin.extend(genesis);
    origin.extend(epoch.to_le_bytes());
    Ok(DomesticTransfer {
        parent_height: height,
        parent_hash: hex::encode(expected_tip),
        genesis: hex::encode(genesis),
        origin: hex::encode(origin),
        gross_issuance_picocredits: issued.to_string(),
        inclusion_height: height.checked_add(1).context("inclusion height overflow")?,
        fee_picocredits: checked.fee.to_string(),
        inputs: checked.key_images.len(),
        outputs: checked.outputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_epoch_closes_before_next_epoch_issuance() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let mut block = ledger.get_block(0).unwrap();
        let mut txn = ledger.env.write_txn().unwrap();
        let mut issued = 0u128;
        let reward = 50_000_000_000_000u64;
        let boundary = ORIGIN_EPOCH_BLOCKS;
        for h in 1..=boundary + 11 {
            let prev = block.hash();
            block.header.height = h;
            block.header.prev_block_hash = prev;
            block.minting_tx.block_height = h;
            block.minting_tx.prev_block_hash = prev;
            block.minting_tx.reward = crate::block::calculate_block_reward(h, issued);
            issued += u128::from(block.minting_tx.reward);
            block.header.tx_root = crate::ledger::lottery_v2::root(&block, &[]).unwrap();
            ledger
                .blocks_db
                .put(&mut txn, &h, &bincode::serialize(&block).unwrap())
                .unwrap();
        }
        txn.commit().unwrap();
        let read = ledger.env.read_txn().unwrap();
        let sum = |parent: &Block, epoch| {
            epoch_total(
                &read,
                ledger.blocks_db,
                ledger.meta_db,
                ledger.contexts_db,
                parent,
                epoch,
            )
        };
        let tip = block_at(ledger.blocks_db, &read, boundary).unwrap();
        assert_eq!(
            sum(&tip, 0).unwrap(),
            u128::from(reward) * u128::from(boundary - 1)
        );
        assert_eq!(sum(&tip, 1).unwrap(), u128::from(reward));
        assert_eq!(sum(&block, 1).unwrap(), u128::from(reward) * 12);
        assert!(sum(&block, 2).is_err());
        assert!(sum(&block, u64::MAX).is_err());
        drop(read);
        // A snapshot-restored store may lack an old epoch. It must not invent a total.
        let mut txn = ledger.env.write_txn().unwrap();
        ledger.blocks_db.delete(&mut txn, &(boundary - 1)).unwrap();
        txn.commit().unwrap();
        let read = ledger.env.read_txn().unwrap();
        assert!(epoch_total(
            &read,
            ledger.blocks_db,
            ledger.meta_db,
            ledger.contexts_db,
            &block,
            0
        )
        .is_err());
        assert_eq!(
            epoch_total(
                &read,
                ledger.blocks_db,
                ledger.meta_db,
                ledger.contexts_db,
                &block,
                1
            )
            .unwrap(),
            u128::from(reward) * 12
        );
    }
}
