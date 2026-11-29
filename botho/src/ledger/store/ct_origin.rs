//! Detached CT validation against a single read transaction on a protocol 10
//! store.
use super::*;
use crate::ledger::lottery_v2::{stored_records, DerivationReads, StoredContext};
use anyhow::{anyhow, ensure, Context, Result};
use bth_ct1_archive::{funding_height, verify_at_ledger, LedgerAnchor, ORIGIN_EPOCH_BLOCKS};
use heed::{EnvFlags, RoTxn};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
pub struct DomesticTransfer {
    pub parent_height: u64,
    pub parent_hash: String,
    pub genesis: String,
    pub origin: String,
    pub funding_sha256: String,
    pub transaction_sha256: String,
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
    total_mined: u128,
    contexts: Database<Bytes, Bytes>,
    parent: &Block,
    epoch: u64,
) -> Result<u128> {
    let height = parent.height();
    let first = epoch
        .checked_mul(ORIGIN_EPOCH_BLOCKS)
        .context("origin epoch overflow")?;
    let start = first.max(1);
    ensure!(start <= height, "origin has no accepted issuance");
    if height < ORIGIN_EPOCH_BLOCKS {
        // There is only one domestic origin here. A V2 snapshot retains its exact
        // gross issuance even when it has pruned the earlier blocks.
        return Ok(total_mined);
    }
    let last = first.saturating_add(ORIGIN_EPOCH_BLOCKS - 1).min(height);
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

impl Ledger {
    /// Open only existing production V2 tables. No initialization or repair is
    /// possible through this environment.
    pub fn open_read_only_for_network(path: &Path, network: Network) -> Result<Self> {
        // SAFETY: LMDB holds normal reader locks; no NO_LOCK or writable mapping.
        let env = unsafe {
            EnvOpenOptions::new()
                .max_dbs(9)
                .flags(EnvFlags::READ_ONLY)
                .open(path)
        }?;
        let txn = env.read_txn()?;
        ensure!(
            v2::classify(&env, &txn, path)? == v2::StoreSchema::V2,
            "production V2 ledger required"
        );
        fn table<K: 'static, V: 'static>(
            env: &heed::Env,
            txn: &RoTxn<'_>,
            name: &str,
        ) -> Result<Database<K, V>> {
            env.open_database(txn, Some(name))?
                .with_context(|| format!("missing ledger table {name}"))
        }
        let ledger = Self {
            blocks_db: table(&env, &txn, "blocks")?,
            meta_db: table(&env, &txn, "meta")?,
            utxo_db: table(&env, &txn, "utxos")?,
            address_index_db: table(&env, &txn, "address_index")?,
            key_images_db: table(&env, &txn, "key_images")?,
            tx_index_db: table(&env, &txn, "tx_index")?,
            cluster_wealth_db: table(&env, &txn, "cluster_wealth")?,
            bridge_import_clusters_db: table(&env, &txn, "bridge_import_clusters")?,
            contexts_db: table(&env, &txn, v2::CONTEXTS_TABLE)?,
            env: env.clone(),
            network,
            map_full: std::sync::atomic::AtomicBool::new(false),
        };
        ensure!(
            ledger.production_view(&txn).genesis_hash()?
                == Block::genesis_for_network(network).hash(),
            "wrong ledger network"
        );
        txn.commit()?;
        Ok(ledger)
    }

    /// Verify one detached proof and its key images at a single accepted
    /// parent. The separately trusted funding set supplies confidential
    /// output provenance.
    pub fn verify_detached_domestic_transfer(
        &self,
        expected_tip: [u8; 32],
        funding: &[u8],
        funding_root: [u8; 32],
        tx: &[u8],
    ) -> Result<DomesticTransfer> {
        let created = funding_height(funding, funding_root).map_err(|s| anyhow!(s))?;
        let epoch = created / ORIGIN_EPOCH_BLOCKS;
        let txn = self.env.read_txn()?;
        let view = self.production_view(&txn);
        let supply = view.supply_snapshot()?;
        ensure!(
            supply.tip_hash == expected_tip,
            "accepted parent differs from checkpoint"
        );
        let genesis = view.genesis_hash()?;
        let height = supply.height;
        let parent = block_at(self.blocks_db, &txn, height)?;
        ensure!(
            parent.hash() == expected_tip,
            "tip block differs from checkpoint"
        );
        let issued = epoch_total(
            &txn,
            self.blocks_db,
            supply.total_mined,
            self.contexts_db,
            &parent,
            epoch,
        )?;
        let network = self.network();
        let anchor = LedgerAnchor {
            network: u32::from_le_bytes(network.magic_bytes()),
            genesis,
            height,
            tip: expected_tip,
            epoch,
            gross_issuance: issued,
        };
        let checked =
            verify_at_ledger(anchor, funding, funding_root, tx).map_err(|s| anyhow!(s))?;
        for image in &checked.key_images {
            ensure!(
                self.key_images_db.get(&txn, image)?.is_none(),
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
            funding_sha256: hex::encode(funding_root),
            transaction_sha256: hex::encode(Sha256::digest(tx)),
            gross_issuance_picocredits: issued.to_string(),
            inclusion_height: height.checked_add(1).context("inclusion height overflow")?,
            fee_picocredits: checked.fee.to_string(),
            inputs: checked.key_images.len(),
            outputs: checked.outputs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_ledger_checks_network_and_preserves_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Ledger::open_read_only_for_network(dir.path(), Network::Testnet).is_err());
        assert!(!dir.path().join("data.mdb").exists());
        let genesis = Ledger::open_for_network(dir.path(), Network::Testnet)
            .unwrap()
            .get_tip()
            .unwrap()
            .hash();
        let bytes = std::fs::read(dir.path().join("data.mdb")).unwrap();
        assert!(Ledger::open_read_only_for_network(dir.path(), Network::Mainnet).is_err());
        let ledger = Ledger::open_read_only_for_network(dir.path(), Network::Testnet).unwrap();
        assert_eq!(ledger.get_chain_state().unwrap().tip_hash, genesis);
        assert!(ledger.set_difficulty(1).is_err());
        assert_eq!(bytes, std::fs::read(dir.path().join("data.mdb")).unwrap());
    }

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
                issued,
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
            issued,
            ledger.contexts_db,
            &block,
            0
        )
        .is_err());
        assert_eq!(
            epoch_total(
                &read,
                ledger.blocks_db,
                issued,
                ledger.contexts_db,
                &block,
                1
            )
            .unwrap(),
            u128::from(reward) * 12
        );
    }
}
