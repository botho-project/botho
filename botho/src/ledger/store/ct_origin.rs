//! Detached CT validation against a single read transaction on a protocol 10
//! store.
use super::{validation::ValidationReads, *};
use crate::ledger::lottery_v2::{stored_records_with_root, DerivationReads, StoredContext};
use anyhow::{anyhow, ensure, Context, Result};
use bth_ct1_archive::{
    coinbase_references, funding_height, verify_at_ledger, verify_coinbase_transfer,
    CoinbaseRecord, LedgerAnchor, VerifiedTransfer, ORIGIN_EPOCH_BLOCKS,
};
use heed::{EnvFlags, RoTxn};
use serde::Serialize;
use sha2::{Digest, Sha256};

mod closed_issuance;
pub(super) use closed_issuance::ClosedIssuance;
mod settlement;
pub use settlement::{
    CandidateBlock, ConfidentialLedger, DecisionProof, SettledPayment, VerifiedDecisionBlock,
    WalletCommittee, DECISION_PAGE_BYTES,
};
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

struct AcceptedParent {
    block: Block,
    genesis: [u8; 32],
    total_mined: u128,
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

fn authenticate_body(
    txn: &RoTxn<'_>,
    contexts: Database<Bytes, Bytes>,
    meta: Database<Bytes, Bytes>,
    block: &Block,
) -> Result<Option<[u8; 32]>> {
    let mut native_root = None;
    let extension = settlement::stored_commitment(txn, meta, block)?;
    stored_records_with_root(
        block,
        |id| {
            let raw = contexts
                .get(txn, &id.to_bytes())
                .map_err(|err| LedgerError::Database(err.to_string()))?
                .ok_or_else(|| LedgerError::InconsistentRecord("missing payout context".into()))?;
            StoredContext::decode(raw)
        },
        |root| {
            native_root = Some(root);
            extension.map_or(root, |ct| settlement::combined_root(root, ct))
        },
    )?;
    Ok(native_root)
}

fn epoch_total(
    txn: &RoTxn<'_>,
    blocks: Blocks,
    total_mined: u128,
    contexts: Database<Bytes, Bytes>,
    meta: Database<Bytes, Bytes>,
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
        authenticate_body(txn, contexts, meta, &block)?;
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
        drop(txn);
        Self::existing_tables(env, network)
    }

    fn existing_tables(env: heed::Env, network: Network) -> Result<Self> {
        let txn = env.read_txn()?;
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
            closed_issuance: Default::default(),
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
        let parent = self.ct_parent(&txn, expected_tip)?;
        let anchor = self.ct_anchor(&txn, &parent, epoch)?;
        let checked =
            verify_at_ledger(anchor, funding, funding_root, tx).map_err(|s| anyhow!(s))?;
        self.finish_transfer(&txn, anchor, tx, checked)
    }

    /// Verify a proposed confidential transfer funded by accepted mining
    /// rewards. Ring references, gross issuance and spent key images share
    /// one LMDB read transaction.
    pub fn verify_coinbase_funded_transfer(
        &self,
        expected_tip: [u8; 32],
        tx: &[u8],
    ) -> Result<DomesticTransfer> {
        let txn = self.env.read_txn()?;
        let parent = self.ct_parent(&txn, expected_tip)?;
        let (anchor, verified) = self.verify_coinbases_in(&txn, &parent, tx)?;
        self.finish_transfer(&txn, anchor, tx, verified)
    }

    fn reward_in(&self, txn: &RoTxn<'_>, hash: [u8; 32]) -> Result<CoinbaseRecord> {
        let id = UtxoId::new(hash, 0);
        let (utxo, context) = self.production_view(txn).output_context(&id)?;
        ensure!(
            matches!(context, StoredContext::Direct { height, base_index: 0 } if height == utxo.created_at),
            "coinbase requires direct derivation at its creation height"
        );
        let block = block_at(self.blocks_db, txn, utxo.created_at)?;
        ensure!(
            utxo.created_at > 0
                && block.hash() == hash
                && block.minting_tx.block_height == utxo.created_at,
            "outpoint is not the canonical coinbase at its recorded height"
        );
        authenticate_body(txn, self.contexts_db, self.meta_db, &block)?;
        ensure!(
            utxo.output == block.minting_tx.to_tx_output(),
            "coinbase output differs from accepted mint"
        );
        Ok(CoinbaseRecord {
            block: hash,
            height: utxo.created_at,
            amount: utxo.output.amount,
            target_key: utxo.output.target_key,
            public_key: utxo.output.public_key,
        })
    }

    fn verify_coinbases_in(
        &self,
        txn: &RoTxn<'_, heed::WithTls>,
        parent: &AcceptedParent,
        tx: &[u8],
    ) -> Result<(LedgerAnchor, VerifiedTransfer)> {
        let ids = coinbase_references(
            tx,
            u32::from_le_bytes(self.network().magic_bytes()),
            parent.genesis,
            parent.block.hash(),
            parent.block.height(),
        )
        .map_err(|s| anyhow!(s))?;
        let records = ids
            .into_iter()
            .map(|id| self.reward_in(txn, id))
            .collect::<Result<Vec<_>>>()?;
        let epoch = records.first().context("empty coinbase ring")?.height / ORIGIN_EPOCH_BLOCKS;
        let anchor = self.ct_anchor(txn, parent, epoch)?;
        let verified = verify_coinbase_transfer(anchor, &records, tx).map_err(|s| anyhow!(s))?;
        Ok((anchor, verified))
    }

    fn ct_parent(&self, txn: &RoTxn<'_>, expected_tip: [u8; 32]) -> Result<AcceptedParent> {
        let view = self.production_view(txn);
        let supply = view.supply_snapshot()?;
        ensure!(
            supply.tip_hash == expected_tip,
            "accepted parent differs from checkpoint"
        );
        let genesis = view.genesis_hash()?;
        let height = supply.height;
        let parent = block_at(self.blocks_db, txn, height)?;
        ensure!(
            parent.hash() == expected_tip,
            "tip block differs from checkpoint"
        );
        Ok(AcceptedParent {
            block: parent,
            genesis,
            total_mined: supply.total_mined,
        })
    }

    // The environment uses WithTls for committed reads. A write transaction can
    // coerce to RoTxn<AnyTls>, but its unpublished ID cannot identify a snapshot.
    fn ct_anchor(
        &self,
        txn: &RoTxn<'_, heed::WithTls>,
        parent: &AcceptedParent,
        epoch: u64,
    ) -> Result<LedgerAnchor> {
        let scan = || {
            epoch_total(
                txn,
                self.blocks_db,
                parent.total_mined,
                self.contexts_db,
                self.meta_db,
                &parent.block,
                epoch,
            )
        };
        let issued = if epoch < parent.block.height() / ORIGIN_EPOCH_BLOCKS {
            self.closed_issuance.get_or_scan(txn.id(), epoch, scan)?
        } else {
            scan()?
        };
        let network = self.network();
        Ok(LedgerAnchor {
            network: u32::from_le_bytes(network.magic_bytes()),
            genesis: parent.genesis,
            height: parent.block.height(),
            tip: parent.block.hash(),
            epoch,
            gross_issuance: issued,
        })
    }

    fn finish_transfer(
        &self,
        txn: &RoTxn<'_>,
        anchor: LedgerAnchor,
        tx: &[u8],
        verified: VerifiedTransfer,
    ) -> Result<DomesticTransfer> {
        let view = self.production_view(txn);
        for image in &verified.key_images {
            ensure!(
                view.is_key_image_spent(image)?.is_none(),
                "key image already spent at accepted parent"
            );
        }
        for target in &verified.output_keys {
            ensure!(
                view.get_utxo_by_target_key(target)?.is_none(),
                "output target already exists in ledger"
            );
        }
        let mut origin = vec![0];
        origin.extend(anchor.genesis);
        origin.extend(anchor.epoch.to_le_bytes());
        Ok(DomesticTransfer {
            parent_height: anchor.height,
            parent_hash: hex::encode(anchor.tip),
            genesis: hex::encode(anchor.genesis),
            origin: hex::encode(origin),
            funding_sha256: hex::encode(verified.funding_digest),
            transaction_sha256: hex::encode(Sha256::digest(tx)),
            gross_issuance_picocredits: anchor.gross_issuance.to_string(),
            inclusion_height: anchor
                .height
                .checked_add(1)
                .context("inclusion height overflow")?,
            fee_picocredits: verified.fee.to_string(),
            inputs: verified.key_images.len(),
            outputs: verified.outputs,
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
        let sum = |read: &RoTxn<'_, heed::WithTls>, block: &Block, epoch| {
            let parent = AcceptedParent {
                block: block.clone(),
                genesis: Block::genesis_for_network(ledger.network()).hash(),
                total_mined: issued,
            };
            ledger
                .ct_anchor(read, &parent, epoch)
                .map(|a| a.gross_issuance)
        };
        let read = ledger.env.read_txn().unwrap();
        let tip = block_at(ledger.blocks_db, &read, boundary).unwrap();
        assert_eq!(
            sum(&read, &tip, 0).unwrap(),
            u128::from(reward) * u128::from(boundary - 1)
        );
        assert_eq!(sum(&read, &tip, 1).unwrap(), u128::from(reward));
        assert_eq!(sum(&read, &block, 1).unwrap(), u128::from(reward) * 12);
        assert!(sum(&read, &block, 2).is_err());
        assert!(sum(&read, &block, u64::MAX).is_err());
        drop(read);
        // A snapshot-restored store may lack an old epoch. It must not invent a total.
        let mut txn = ledger.env.write_txn().unwrap();
        ledger.blocks_db.delete(&mut txn, &(boundary - 1)).unwrap();
        txn.commit().unwrap();
        let read = ledger.env.read_txn().unwrap();
        assert!(sum(&read, &block, 0).is_err());
        assert_eq!(sum(&read, &block, 1).unwrap(), u128::from(reward) * 12);
    }
}
