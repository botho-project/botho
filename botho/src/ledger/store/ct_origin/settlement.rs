//! Isolated native ledger for the proposed confidential block format.
use super::*;
use crate::ledger::lottery_v2;
use bth_ct1_archive::{
    is_settled_transfer, payment_epoch, settled_references, verify_settled_transfer, SettledRecord,
};
use std::collections::{BTreeMap, BTreeSet};

type Hash = [u8; 32];
const SCHEMA: &[u8] = b"botho.candidate.confidential.1";
const OLD_CERTIFIED_SCHEMA: &[u8] = b"botho.candidate.confidential.scp.1";
const CERTIFIED_SCHEMA: &[u8] = b"botho.candidate.confidential.scp.2";
const COMMITTEE: &[u8] = b"ct1/scp/committee";
const PENDING: &[u8] = b"ct1/scp/pending/";
fn pending_key(hash: &Hash) -> Vec<u8> {
    [PENDING, hash].concat()
}
fn cert_key(height: u64) -> Vec<u8> {
    [b"ct1/scp/cert/".as_slice(), &height.to_be_bytes()].concat()
}
fn candidate_schema(value: Option<&[u8]>) -> bool {
    [SCHEMA, OLD_CERTIFIED_SCHEMA, CERTIFIED_SCHEMA].contains(&value.unwrap_or_default())
}
const VERSION: u32 = 0x43540101;
const MAX_BLOCK: usize = 20 * 1024 * 1024;
const MAX_NATIVE_BLOCK: usize = 16 * 1024 * 1024; // Native ledger decoder limit.
const MAX_TX: usize = 102400;
#[cfg(test)]
mod beneficiary_replay;
mod decision;
pub use decision::{DecisionProof, VerifiedDecisionBlock, WalletCommittee, DECISION_PAGE_BYTES};
mod pool;
mod snapshot;
mod wallet_scan;
mod wire;
pub use wire::CandidateBlock;
use wire::{append_blob, blob, uint};
pub(crate) struct WalletFundingRecord {
    pub record: SettledRecord,
    pub reward_kem_ciphertext: Option<Vec<u8>>,
}

pub struct ConfidentialLedger {
    inner: Ledger,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SettledPayment {
    pub txid: Hash,
    pub index: u32,
    pub height: u64,
    pub bytes: Vec<u8>,
}

fn batch_key(height: u64) -> Vec<u8> {
    [b"ct1/block/".as_slice(), &height.to_be_bytes()].concat()
}
fn tx_key(id: &Hash) -> Vec<u8> {
    [b"ct1/tx/".as_slice(), id].concat()
}
fn target_key(key: &Hash) -> Vec<u8> {
    [b"ct1/target/".as_slice(), key].concat()
}
pub(super) fn combined_root(native: Hash, ct: Hash) -> Hash {
    let mut h = Sha256::new();
    h.update(b"Botho confidential candidate body v1\0");
    h.update(native);
    h.update(ct);
    h.finalize().into()
}
use bth_ct1_archive::transaction_id;
pub(super) fn stored_commitment(
    txn: &RoTxn<'_>,
    meta: Database<Bytes, Bytes>,
    block: &Block,
) -> Result<Option<Hash>> {
    if !candidate_schema(meta.get(txn, v2::SCHEMA_KEY)?) {
        return Ok(None);
    }
    let fork = u64::from_le_bytes(
        meta.get(txn, b"ct1/fork-height")?
            .context("missing fork checkpoint")?
            .try_into()?,
    );
    if block.height() <= fork {
        return Ok(None);
    }
    ensure!(
        block.header.version == VERSION,
        "missing candidate body version"
    );
    let batch = meta
        .get(txn, &batch_key(block.height()))?
        .context("missing confidential block body")?;
    ensure!(
        batch.len() <= 2 * MAX_BLOCK,
        "stored confidential batch exceeds bound"
    );
    Ok(Some(Sha256::digest(batch).into()))
}

struct Batch {
    work: pool::ProofWork,
    bytes: Vec<u8>,
    images: BTreeSet<Hash>,
    targets: BTreeSet<Hash>,
    ids: Vec<Hash>,
    fees: u64,
}

impl ConfidentialLedger {
    /// Create a separately marked database from a consistent copy of an
    /// existing V2 checkpoint.
    pub fn fork(
        source: &Path,
        destination: &Path,
        network: Network,
        expected: Hash,
    ) -> Result<Self> {
        let original = Ledger::open_read_only_for_network(source, network)?;
        ensure!(!destination.exists(), "candidate destination exists");
        let directory = destination
            .parent()
            .context("missing candidate parent directory")?;
        let directory = if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            directory
        };
        let stage = tempfile::tempdir_in(directory)?;
        original
            .env
            .copy_to_path(
                stage.path().join("data.mdb"),
                heed::CompactionOption::Disabled,
            )?
            .sync_all()?;
        {
            let env = Self::env(stage.path())?;
            let ledger = Ledger::existing_tables(env, network)?;
            let mut txn = ledger.env.write_txn()?;
            ensure!(
                v2::classify(&ledger.env, &txn, stage.path())? == v2::StoreSchema::V2,
                "V2 source required"
            );
            let parent = ledger.ct_parent(&txn, expected)?;
            ledger.meta_db.put(
                &mut txn,
                b"ct1/fork-height",
                &parent.block.height().to_le_bytes(),
            )?;
            ledger.meta_db.put(&mut txn, b"ct1/fork-hash", &expected)?;
            ledger.meta_db.put(&mut txn, v2::SCHEMA_KEY, SCHEMA)?;
            txn.commit()?;
            ledger.env.force_sync()?;
        }
        std::fs::create_dir(destination)?;
        std::fs::hard_link(stage.path().join("data.mdb"), destination.join("data.mdb"))?;
        std::fs::File::open(destination)?.sync_all()?;
        std::fs::File::open(directory)?.sync_all()?;
        Self::open(destination, network)
    }
    fn env(path: &Path) -> Result<heed::Env> {
        ensure!(path.join("data.mdb").is_file(), "missing candidate ledger");
        // Standard locked LMDB environment. Readers and the exclusive writer share the
        // same mapping.
        Ok(unsafe {
            EnvOpenOptions::new()
                .max_dbs(9)
                .map_size(OPEN_MAP_SIZE)
                .open(path)?
        })
    }
    pub fn open(path: &Path, network: Network) -> Result<Self> {
        let inner = Ledger::existing_tables(Self::env(path)?, network)?;
        let txn = inner.env.read_txn()?;
        ensure!(
            candidate_schema(inner.meta_db.get(&txn, v2::SCHEMA_KEY)?),
            "confidential candidate schema required"
        );
        let state = inner.chain_state_in(&txn)?;
        let fork = u64::from_le_bytes(
            inner
                .meta_db
                .get(&txn, b"ct1/fork-height")?
                .context("missing fork height")?
                .try_into()?,
        );
        ensure!(fork <= state.height, "fork checkpoint exceeds the tip");
        let checkpoint = block_at(inner.blocks_db, &txn, fork)?;
        ensure!(
            Some(checkpoint.hash().as_slice()) == inner.meta_db.get(&txn, b"ct1/fork-hash")?,
            "fork checkpoint hash mismatch"
        );
        let parent = inner.ct_parent(&txn, state.tip_hash)?;
        authenticate_body(&txn, inner.contexts_db, inner.meta_db, &parent.block)?;
        drop(txn);
        Ok(Self { inner })
    }
    pub fn state(&self) -> Result<ChainState> {
        Ok(self.inner.get_chain_state()?)
    }
    pub fn block(&self, h: u64) -> Result<Block> {
        Ok(self.inner.get_block(h)?)
    }
    /// Descending headers ending at a hash supplied by the caller. Each header
    /// is checked against its successor in the same archival read transaction.
    pub fn sync_headers(
        &self,
        height: u64,
        mut hash: Hash,
        count: u16,
    ) -> Result<Vec<crate::block::BlockHeader>> {
        ensure!(
            (1..=Self::MAX_SYNC_HEADERS).contains(&count),
            "invalid header count"
        );
        let txn = self.inner.env.read_txn()?;
        let mut result = Vec::with_capacity(usize::from(count));
        for delta in 0..u64::from(count) {
            let at = height
                .checked_sub(delta)
                .context("header request precedes genesis")?;
            let raw = self
                .inner
                .blocks_db
                .get(&txn, &at)?
                .context("header unavailable")?;
            // Native rows begin with the fixed-width BlockHeader. Decode only that prefix.
            let header: crate::block::BlockHeader = bincode::deserialize_from(raw)?;
            ensure!(
                header.version == VERSION && header.height == at && header.hash() == hash,
                "candidate header differs from requested checkpoint"
            );
            hash = header.prev_block_hash;
            result.push(header);
        }
        Ok(result)
    }
    pub const MAX_SYNC_HEADERS: u16 = 16;

    /// Reconstruct the original candidate wire body from committed receipts.
    pub fn candidate_block(&self, height: u64, expected: Hash) -> Result<CandidateBlock> {
        let l = &self.inner;
        let txn = l.env.read_txn()?;
        let native = block_at(l.blocks_db, &txn, height)?;
        ensure!(
            native.header.version == VERSION && native.hash() == expected,
            "candidate block differs from requested checkpoint"
        );
        authenticate_body(&txn, l.contexts_db, l.meta_db, &native)?;
        let stored = l
            .meta_db
            .get(&txn, &batch_key(height))?
            .context("missing confidential block body")?;
        let transfers = wire::receipt_offsets(stored)?
            .into_iter()
            .map(|at| Ok(blob(&mut &stored[at..], MAX_TX)?.to_vec()))
            .collect::<Result<Vec<_>>>()?;
        Ok(CandidateBlock { native, transfers })
    }
    pub fn lottery_pool(&self) -> Result<u128> {
        Ok(self.inner.get_lottery_pool()?)
    }
    pub fn spent_height(&self, ki: &Hash) -> Result<Option<u64>> {
        Ok(self.inner.is_key_image_spent(ki)?)
    }
    pub fn output(&self, id: Hash, index: u32) -> Result<SettledPayment> {
        let txn = self.inner.env.read_txn()?;
        self.output_in(&txn, id, index, &mut BTreeMap::new())?
            .context("missing settled transaction")
    }
    fn output_in(
        &self,
        txn: &RoTxn<'_>,
        id: Hash,
        index: u32,
        positions: &mut BTreeMap<u64, Vec<usize>>,
    ) -> Result<Option<SettledPayment>> {
        let l = &self.inner;
        let Some(pos) = l.meta_db.get(txn, &tx_key(&id))? else {
            return Ok(None);
        };
        ensure!(pos.len() == 12, "invalid settled lookup");
        let height = u64::from_le_bytes(pos[..8].try_into()?);
        let ordinal = u32::from_le_bytes(pos[8..].try_into()?) as usize;
        let stored = l
            .meta_db
            .get(txn, &batch_key(height))?
            .context("missing settled body")?;
        let offsets = match positions.entry(height) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let block = block_at(l.blocks_db, txn, height)?;
                ensure!(
                    block.header.version == VERSION,
                    "settled lookup points outside candidate chain"
                );
                authenticate_body(txn, l.contexts_db, l.meta_db, &block)?;
                let offsets = wire::receipt_offsets(stored)?;
                entry.insert(offsets)
            }
        };
        let at = *offsets
            .get(ordinal)
            .context("settled ordinal outside block")?;
        let mut bytes = &stored[at..];
        let raw = blob(&mut bytes, MAX_TX)?;
        ensure!(
            transaction_id(raw) == id,
            "settled transaction index mismatch"
        );
        let outputs = uint(&mut bytes)?;
        ensure!(
            (index as usize) < outputs,
            "settled output index outside transfer"
        );
        for _ in 0..index {
            blob(&mut bytes, MAX_TX)?;
        }
        Ok(Some(SettledPayment {
            txid: id,
            index,
            height,
            bytes: blob(&mut bytes, MAX_TX)?.to_vec(),
        }))
    }
    fn verify(
        &self,
        txn: &RoTxn<'_>,
        p: &AcceptedParent,
        raw: &[u8],
        positions: &mut BTreeMap<u64, Vec<usize>>,
    ) -> Result<VerifiedTransfer> {
        let l = &self.inner;
        if !is_settled_transfer(raw) {
            return Ok(l.verify_coinbases_in(txn, p, raw)?.1);
        }
        let network = u32::from_le_bytes(l.network().magic_bytes());
        let refs = settled_references(raw, network, p.genesis, p.block.hash(), p.block.height())
            .map_err(|s| anyhow!(s))?;
        let (anchor, records) = self.funding_records(txn, p, &refs, positions)?;
        verify_settled_transfer(anchor, &records, raw).map_err(|s| anyhow!(s))
    }

    /// Resolve the wallet's public ring at exactly the requested accepted tip.
    pub(crate) fn funding_context(
        &self,
        parent: Hash,
        refs: &[(Hash, u32)],
    ) -> Result<(LedgerAnchor, Vec<WalletFundingRecord>)> {
        ensure!(
            (bth_ct1_archive::MIN_FUNDING_RECORDS..=bth_ct1_archive::MAX_FUNDING_RECORDS)
                .contains(&refs.len()),
            "invalid funding ring set size"
        );
        ensure!(
            refs.iter().collect::<BTreeSet<_>>().len() == refs.len(),
            "duplicate funding outpoint"
        );
        let txn = self.inner.env.read_txn()?;
        let p = self.inner.ct_parent(&txn, parent)?;
        let (anchor, records) = self.funding_records(&txn, &p, refs, &mut BTreeMap::new())?;
        bth_ct1_archive::check_funding_records(anchor, &records).map_err(|s| anyhow!(s))?;
        let view = self.inner.production_view(&txn);
        let records = records
            .into_iter()
            .map(|record| {
                let reward_kem_ciphertext = match &record {
                    SettledRecord::Reward(r) => {
                        // reward_in already authenticated this exact output against its mint
                        // in the same read transaction. The wallet also needs its ML-KEM envelope.
                        view.output_context(&UtxoId::new(r.block, 0))?
                            .0
                            .output
                            .kem_ciphertext
                    }
                    SettledRecord::Payment { .. } => None,
                };
                Ok(WalletFundingRecord {
                    record,
                    reward_kem_ciphertext,
                })
            })
            .collect::<Result<_>>()?;
        Ok((anchor, records))
    }

    fn funding_records(
        &self,
        txn: &RoTxn<'_>,
        p: &AcceptedParent,
        refs: &[(Hash, u32)],
        positions: &mut BTreeMap<u64, Vec<usize>>,
    ) -> Result<(LedgerAnchor, Vec<SettledRecord>)> {
        let l = &self.inner;
        let network = u32::from_le_bytes(l.network().magic_bytes());
        let mut records = Vec::with_capacity(refs.len());
        let mut epoch = None;
        for &(id, index) in refs {
            let (record, origin) = if let Some(o) = self.output_in(txn, id, index, positions)? {
                let e =
                    payment_epoch(network, p.genesis, index, &o.bytes).map_err(|s| anyhow!(s))?;
                (
                    SettledRecord::Payment {
                        txid: id,
                        index,
                        created: o.height,
                        bytes: o.bytes,
                    },
                    e,
                )
            } else {
                ensure!(index == 0, "unknown confidential outpoint");
                let reward = l.reward_in(txn, id)?;
                (
                    SettledRecord::Reward(reward),
                    reward.height / ORIGIN_EPOCH_BLOCKS,
                )
            };
            ensure!(
                epoch.is_none_or(|e| e == origin),
                "multiple domestic epochs in transfer"
            );
            epoch = Some(origin);
            records.push(record);
        }
        let anchor = l.ct_anchor(txn, p, epoch.context("no referenced records")?)?;
        Ok((anchor, records))
    }
    fn batch(&self, txn: &RoTxn<'_>, block: &Block, txs: &[Vec<u8>]) -> Result<Batch> {
        let images = block
            .transactions
            .iter()
            .flat_map(|t| t.key_images())
            .collect();
        self.batch_at(
            txn,
            block.header.prev_block_hash,
            block.height(),
            &images,
            txs,
        )
    }
    fn batch_at(
        &self,
        txn: &RoTxn<'_>,
        parent: Hash,
        height: u64,
        native_images: &BTreeSet<Hash>,
        txs: &[Vec<u8>],
    ) -> Result<Batch> {
        let l = &self.inner;
        let p = l.ct_parent(txn, parent)?;
        ensure!(
            p.block.height().checked_add(1) == Some(height),
            "wrong candidate height"
        );
        let view = l.production_view(txn);
        let mut result = Batch {
            work: pool::ProofWork::default(),
            bytes: (txs.len() as u32).to_le_bytes().to_vec(),
            images: BTreeSet::new(),
            targets: BTreeSet::new(),
            ids: Vec::new(),
            fees: 0,
        };
        let mut positions = BTreeMap::new();
        for raw in txs {
            let checked = self.verify(txn, &p, raw, &mut positions)?;
            result.work = result
                .work
                .add(pool::ProofWork {
                    gates: checked.multipliers,
                    constraints: checked.constraints,
                    rings: 20 * checked.key_images.len(),
                })
                .context("confidential block proof budget exceeded")?;
            result.fees = result
                .fees
                .checked_add(checked.fee)
                .context("confidential fee overflow")?;
            let id = transaction_id(raw);
            ensure!(
                l.meta_db.get(txn, &tx_key(&id))?.is_none() && !result.ids.contains(&id),
                "duplicate settled transaction"
            );
            result.ids.push(id);
            for image in checked.key_images {
                ensure!(
                    !native_images.contains(&image)
                        && view.is_key_image_spent(&image)?.is_none()
                        && result.images.insert(image),
                    "spent or repeated block key image"
                );
            }
            for target in checked.output_keys {
                ensure!(
                    view.get_utxo_by_target_key(&target)?.is_none()
                        && l.meta_db.get(txn, &target_key(&target))?.is_none()
                        && result.targets.insert(target),
                    "repeated confidential output target"
                );
            }
            append_blob(&mut result.bytes, raw)?;
            result.bytes.extend((checked.outputs as u32).to_le_bytes());
            for o in checked.encrypted_outputs {
                append_blob(&mut result.bytes, &o)?;
            }
        }
        Ok(result)
    }
    fn native_targets(&self, txn: &RoTxn<'_>, block: &Block, batch: &Batch) -> Result<()> {
        let ordinary = block
            .transactions
            .iter()
            .flat_map(|tx| tx.outputs.iter().map(|o| o.target_key));
        for key in std::iter::once(block.minting_tx.target_key)
            .chain(ordinary)
            .chain(block.lottery_outputs.iter().map(|o| o.target_key))
        {
            ensure!(
                !batch.targets.contains(&key)
                    && self.inner.meta_db.get(txn, &target_key(&key))?.is_none(),
                "native output reuses a confidential target"
            );
        }
        Ok(())
    }
    pub fn seal(&self, mut block: Block, transfers: Vec<Vec<u8>>) -> Result<CandidateBlock> {
        block.header.version = VERSION;
        let mut candidate = CandidateBlock {
            native: block,
            transfers,
        };
        candidate.encode()?;
        let l = &self.inner;
        let txn = l.env.read_txn()?;
        let batch = self.batch(&txn, &candidate.native, &candidate.transfers)?;
        let (mut block, _) =
            lottery_v2::derive_with_fees(&l.production_view(&txn), candidate.native, batch.fees)?;
        self.native_targets(&txn, &block, &batch)?;
        block.header.tx_root =
            combined_root(block.header.tx_root, Sha256::digest(&batch.bytes).into());
        candidate.native = block;
        candidate.encode()?;
        Ok(candidate)
    }
    pub(crate) fn enroll(
        &self,
        committee: Hash,
        height: u64,
        anchor: Hash,
        checkpoint: Option<(&Hash, Option<Hash>, &[u8])>,
    ) -> Result<()> {
        let mut w = self.inner.env.write_txn()?;
        self.enroll_in(&mut w, committee, height, anchor, checkpoint)?;
        w.commit()?;
        Ok(())
    }
    fn enroll_in(
        &self,
        w: &mut heed::RwTxn<'_>,
        committee: Hash,
        height: u64,
        anchor: Hash,
        checkpoint: Option<(&Hash, Option<Hash>, &[u8])>,
    ) -> Result<()> {
        let l = &self.inner;
        let schema = l.meta_db.get(w, v2::SCHEMA_KEY)?;
        // The old schema stored the only record of the last vote beside the
        // key. Without that record an unfinished ballot cannot be excluded.
        ensure!(
            schema != Some(OLD_CERTIFIED_SCHEMA) || checkpoint.is_some(),
            "upgrading a legacy validator ledger requires its retained signer journal"
        );
        if schema == Some(CERTIFIED_SCHEMA) || schema == Some(OLD_CERTIFIED_SCHEMA) {
            ensure!(
                l.meta_db.get(w, COMMITTEE)? == Some(committee.as_slice()),
                "different validator committee"
            );
        } else {
            let state = l.chain_state_in(w)?;
            ensure!(
                state.height == height && state.tip_hash == anchor,
                "committee starting checkpoint differs from local tip"
            );
            l.meta_db.put(w, COMMITTEE, &committee)?;
        }
        l.meta_db.put(w, v2::SCHEMA_KEY, CERTIFIED_SCHEMA)?;
        if let Some((key, expected, raw)) = checkpoint {
            self.put_checkpoint(w, key, expected, raw)?;
        }
        Ok(())
    }
    /// Persist a proposal only after the full writer accepts it in an aborted
    /// child transaction, atomically evicting `evict` (or an existing
    /// uncertified entry when `cert` certifies `b`) if stored proposals have
    /// reached `MAX_MEMBERS`.
    pub(crate) fn save_proposal(
        &self,
        b: &CandidateBlock,
        evict: Option<Hash>,
        cert: Option<&crate::consensus::ct::VerifiedCertificate>,
    ) -> Result<(Hash, Option<Hash>)> {
        let l = &self.inner;
        let mut write = l.env.write_txn()?;
        ensure!(
            l.meta_db.get(&write, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "proposal requires validator ledger"
        );
        if let Some(cert) = cert {
            ensure!(
                l.meta_db.get(&write, COMMITTEE)? == Some(cert.committee().as_slice()),
                "certificate committee differs from ledger"
            );
            ensure!(
                b.native.height() == cert.height()
                    && b.native.hash() == cert.block()
                    && b.native.header.prev_block_hash == cert.parent(),
                "certificate differs from proposed block"
            );
        }
        let hash = {
            let mut trial = l.env.nested_write_txn(&mut write)?;
            self.stage(b, &mut trial)?
        };
        let key = pending_key(&hash);
        let mut evicted = None;
        if l.meta_db.get(&write, &key)?.is_none() {
            let mut pending = self.pending_ids_in(&write)?;
            if pending.len() >= crate::consensus::ct::MAX_MEMBERS {
                if let Some(victim) = evict {
                    ensure!(victim != hash, "cannot evict incoming proposal");
                    if l.meta_db.delete(&mut write, &pending_key(&victim))? {
                        pending.retain(|id| *id != victim);
                        evicted = Some(victim);
                    }
                }
                if pending.len() >= crate::consensus::ct::MAX_MEMBERS {
                    ensure!(cert.is_some(), "pending proposal limit");
                    if let Some(victim) = pending.into_iter().find(|id| *id != hash) {
                        l.meta_db.delete(&mut write, &pending_key(&victim))?;
                        evicted = Some(victim);
                    }
                }
            }
            ensure!(
                self.pending_ids_in(&write)?.len() < crate::consensus::ct::MAX_MEMBERS,
                "pending proposal limit"
            );
            l.meta_db.put(&mut write, &key, &b.encode()?)?;
        }
        write.commit()?;
        Ok((hash, evicted))
    }
    fn pending_ids_in(&self, txn: &RoTxn<'_>) -> Result<Vec<Hash>> {
        let mut ids = Vec::new();
        for entry in self.inner.meta_db.prefix_iter(txn, PENDING)? {
            let (key, _) = entry?;
            ensure!(
                ids.len() < crate::consensus::ct::MAX_MEMBERS,
                "excess stored proposals"
            );
            ids.push(key[PENDING.len()..].try_into()?);
        }
        Ok(ids)
    }
    pub(crate) fn pending_ids(&self) -> Result<Vec<Hash>> {
        let txn = self.inner.env.read_txn()?;
        self.pending_ids_in(&txn)
    }
    pub(crate) fn pending_body(&self, hash: Hash) -> Result<Vec<u8>> {
        let txn = self.inner.env.read_txn()?;
        let bytes = self
            .inner
            .meta_db
            .get(&txn, &pending_key(&hash))?
            .context("missing pending proposal")?;
        ensure!(bytes.len() <= MAX_BLOCK, "oversized pending proposal");
        Ok(bytes.to_vec())
    }
    pub(crate) fn signer_checkpoint(&self, key: &Hash) -> Result<Option<Vec<u8>>> {
        let l = &self.inner;
        let txn = l.env.read_txn()?;
        let key = [b"ct1/scp/signer/".as_slice(), key].concat();
        let raw = l.meta_db.get(&txn, &key)?;
        ensure!(
            raw.is_none_or(|b| b.len() <= crate::consensus::ct::MAX_CHECKPOINT),
            "oversized signer checkpoint"
        );
        Ok(raw.map(<[u8]>::to_vec))
    }
    pub(crate) fn store_signer_checkpoint(
        &self,
        key: &Hash,
        committee: Hash,
        expected: Option<Hash>,
        bytes: &[u8],
    ) -> Result<()> {
        let l = &self.inner;
        let mut txn = l.env.write_txn()?;
        ensure!(
            l.meta_db.get(&txn, COMMITTEE)? == Some(committee.as_slice()),
            "signer checkpoint committee differs from ledger"
        );
        self.put_checkpoint(&mut txn, key, expected, bytes)?;
        txn.commit()?;
        Ok(())
    }
    fn put_checkpoint(
        &self,
        txn: &mut heed::RwTxn<'_>,
        key: &Hash,
        expected: Option<Hash>,
        bytes: &[u8],
    ) -> Result<()> {
        ensure!(
            bytes.len() <= crate::consensus::ct::MAX_CHECKPOINT,
            "oversized signer checkpoint"
        );
        let key = [b"ct1/scp/signer/".as_slice(), key].concat();
        let meta = self.inner.meta_db;
        let current = meta
            .get(txn, &key)?
            .map(|raw| Hash::from(Sha256::digest(raw)));
        ensure!(current == expected, "durable signer checkpoint changed");
        meta.put(txn, &key, bytes)?;
        Ok(())
    }
    /// Read the static committee bound to this ledger at enrollment.
    pub(crate) fn wallet_committee(&self) -> Result<Hash> {
        let ledger = &self.inner;
        let read = ledger.env.read_txn()?;
        ledger
            .meta_db
            .get(&read, COMMITTEE)?
            .context("ledger has no confidential committee")?
            .try_into()
            .context("invalid confidential committee identifier")
    }

    pub fn certificate(&self, height: u64) -> Result<Option<Vec<u8>>> {
        let l = &self.inner;
        let r = l.env.read_txn()?;
        Ok(l.meta_db.get(&r, &cert_key(height))?.map(<[u8]>::to_vec))
    }
    pub(crate) fn apply_certified(
        &self,
        candidate: &CandidateBlock,
        cert: &crate::consensus::ct::VerifiedCertificate,
    ) -> Result<Hash> {
        self.apply_certified_from(candidate, cert, None)
    }
    /// Bind a replica at its trusted starting checkpoint in the same write as
    /// its first certified block. A rejected body leaves the checkpoint intact.
    pub(crate) fn apply_certified_from(
        &self,
        candidate: &CandidateBlock,
        cert: &crate::consensus::ct::VerifiedCertificate,
        anchor: Option<(u64, Hash)>,
    ) -> Result<Hash> {
        let l = &self.inner;
        let mut w = l.env.write_txn()?;
        if let Some((height, hash)) = anchor {
            self.enroll_in(&mut w, cert.committee(), height, hash, None)?;
        }
        ensure!(
            l.meta_db.get(&w, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA)
                && l.meta_db.get(&w, COMMITTEE)? == Some(cert.committee().as_slice()),
            "certificate committee differs from ledger"
        );
        ensure!(
            candidate.native.height() == cert.height()
                && candidate.native.hash() == cert.block()
                && candidate.native.header.prev_block_hash == cert.parent(),
            "certificate differs from proposed block"
        );
        let hash = self.stage(candidate, &mut w)?;
        self.clear_pool(&mut w)?;
        self.prune_native(&mut w)?;
        for id in self.pending_ids_in(&w)? {
            l.meta_db.delete(&mut w, &pending_key(&id))?;
        }
        l.meta_db
            .put(&mut w, &cert_key(cert.height()), cert.bytes())?;
        w.commit()?;
        Ok(hash)
    }
    /// Run the entire normal writer against a transaction that is rolled back
    /// before voting.
    pub fn validate_candidate(&self, candidate: &CandidateBlock) -> Result<Hash> {
        let mut w = self.inner.env.write_txn()?;
        self.stage(candidate, &mut w)
    }
    pub fn apply(&self, candidate: &CandidateBlock) -> Result<Hash> {
        let l = &self.inner;
        let mut w = l.env.write_txn()?;
        ensure!(
            l.meta_db.get(&w, v2::SCHEMA_KEY)? == Some(SCHEMA),
            "validator ledger requires an SCP certificate"
        );
        let hash = self.stage(candidate, &mut w)?;
        w.commit()?;
        Ok(hash)
    }
    fn stage(&self, candidate: &CandidateBlock, write: &mut heed::RwTxn<'_>) -> Result<Hash> {
        candidate.encode()?;
        let block = &candidate.native;
        ensure!(
            block.header.version == VERSION,
            "wrong confidential block version"
        );
        let l = &self.inner;
        let txn = l.env.read_txn()?;
        let view = l.production_view(&txn);
        let state = l.chain_state_in(&txn)?;
        view.validate_ordinary_header(block, &state)?;
        let batch = self.batch(&txn, block, &candidate.transfers)?;
        self.native_targets(&txn, block, &batch)?;
        let commitment = Sha256::digest(&batch.bytes).into();
        let (records, pool) =
            lottery_v2::validate_block_with_fees(&view, block, &state, batch.fees, |r| {
                combined_root(r, commitment)
            })?;
        let mut controller = crate::block::difficulty::EmissionController::from_chain_state(
            state.difficulty,
            state.total_mined,
            state.total_fees_burned,
            state.total_tx,
            state.epoch_tx,
            state.epoch_emission,
            state.epoch_burns,
            state.current_reward,
        );
        let elapsed = crate::block::difficulty::observed_block_time(
            state.tip_timestamp,
            block.header.timestamp,
        );
        let (difficulty, reward) = controller.record_block(
            (block.transactions.len() + candidate.transfers.len()) as u64,
            block.minting_tx.reward,
            block.lottery_summary.amount_burned,
            elapsed,
        );
        let emission = EmissionStateUpdate {
            difficulty,
            total_tx: controller.total_tx,
            epoch_tx: controller.epoch_tx,
            epoch_emission: controller.epoch_emission,
            epoch_burns: controller.epoch_burns,
            current_reward: reward,
        };
        l.write_tables().block_effects(
            write,
            block,
            &state,
            pool,
            Some(emission),
            &bincode::serialize(block)?,
            writer::Representation::Production {
                contexts: l.contexts_db,
                records: &records,
            },
            &mut |t| view.verify_transaction(t),
            &mut || Ok(()),
        )?;
        let height = block.height().to_le_bytes();
        for image in &batch.images {
            l.key_images_db.put(write, image, &height)?;
        }
        for target in &batch.targets {
            l.meta_db.put(write, &target_key(target), &height)?;
        }
        for (ordinal, id) in batch.ids.iter().enumerate() {
            l.meta_db.put(
                write,
                &tx_key(id),
                &[height.as_slice(), &(ordinal as u32).to_le_bytes()].concat(),
            )?;
        }
        l.meta_db
            .put(write, &batch_key(block.height()), &batch.bytes)?;
        drop(txn);
        Ok(block.hash())
    }
    pub fn transaction_id(raw: &[u8]) -> Hash {
        transaction_id(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fork_preserves_checkpoint_and_requires_candidate_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("native");
        let dest = tmp.path().join("candidate");
        let n = Network::Testnet;
        let original = Ledger::open_for_network(&source, n).unwrap();
        let state = original.get_chain_state().unwrap();
        drop(original);
        let before = std::fs::read(source.join("data.mdb")).unwrap();
        assert!(ConfidentialLedger::fork(&source, &dest, n, [0; 32]).is_err());
        assert!(!dest.exists());
        let candidate = ConfidentialLedger::fork(&source, &dest, n, state.tip_hash).unwrap();
        assert_eq!(candidate.state().unwrap().tip_hash, state.tip_hash);
        drop(candidate);
        assert!(Ledger::open_for_network(&dest, n).is_err());
        assert!(ConfidentialLedger::open(&source, n).is_err());
        assert!(ConfidentialLedger::open(&dest, Network::Mainnet).is_err());
        assert!(ConfidentialLedger::fork(&source, &dest, n, state.tip_hash).is_err());
        assert_eq!(before, std::fs::read(source.join("data.mdb")).unwrap());
    }
    #[test]
    fn bounded_candidate_block_codec_rejects_noncanonical_frames() {
        let block = CandidateBlock {
            native: Block::genesis(),
            transfers: vec![vec![1, 2, 3]],
        };
        let bytes = block.encode().unwrap();
        assert_eq!(
            CandidateBlock::decode(&bytes).unwrap().encode().unwrap(),
            bytes
        );
        for n in [0, 1, bytes.len() - 1] {
            assert!(CandidateBlock::decode(&bytes[..n]).is_err());
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(CandidateBlock::decode(&trailing).is_err());
        let mut large = bytes.clone();
        let off = large.len() - 7;
        large[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(CandidateBlock::decode(&large).is_err());
    }

    #[test]
    fn save_proposal_admits_certified_block_at_pending_limit_atomically() {
        use crate::{
            block::{calculate_block_reward, MintingTx},
            consensus::ct::{Certificate, Committee, Statement, MAX_MEMBERS},
            ledger::mempool_tag_gate_tests as native,
        };
        use bth_consensus_scp::{ballot::Ballot, msg::ExternalizePayload, Msg, Topic};

        let network = Network::Testnet;
        let (dir, original, wallet, _) = native::chain(0);
        let tip = original.get_chain_state().unwrap().tip_hash;
        drop(original);
        let ledger =
            ConfidentialLedger::fork(dir.path(), &dir.path().join("ct"), network, tip).unwrap();

        let key = libp2p::identity::Keypair::generate_ed25519();
        let key_id = key.public().try_into_ed25519().unwrap().to_bytes();
        let cfg_path = dir.path().join("committee.json");
        std::fs::write(
            &cfg_path,
            serde_json::json!({
                "anchor_height": 0,
                "anchor_hash": hex::encode(tip),
                "threshold": 1,
                "members": [format!("/ip4/127.0.0.1/tcp/1/p2p/{}", key.public().to_peer_id())]
            })
            .to_string(),
        )
        .unwrap();
        let committee = Committee::load(&cfg_path, network).unwrap();
        ledger.enroll(committee.digest, 0, tip, None).unwrap();

        let mint_candidate = |salt: u64| -> CandidateBlock {
            let state = ledger.state().unwrap();
            let height = state.height + 1;
            let mut mint = MintingTx::new(
                height,
                calculate_block_reward(height, state.total_mined),
                &wallet.default_address(),
                state.tip_hash,
                state.difficulty,
                state.next_min_timestamp() + salt,
            );
            while !mint.verify_pow() {
                mint.nonce += 1;
            }
            ledger.mined_candidate(mint).unwrap()
        };

        let mut initial = BTreeSet::new();
        for i in 0..MAX_MEMBERS as u64 {
            let candidate = mint_candidate(i);
            let (hash, evicted) = ledger.save_proposal(&candidate, None, None).unwrap();
            assert!(evicted.is_none());
            assert!(initial.insert(hash));
        }
        assert_eq!(ledger.pending_ids().unwrap().len(), MAX_MEMBERS);

        // An uncertified extra proposal is refused at the 32-proposal limit.
        let uncertified = mint_candidate(100);
        assert!(ledger.save_proposal(&uncertified, None, None).is_err());
        assert_eq!(
            ledger
                .pending_ids()
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            initial
        );

        // A failing proposal must roll back without evicting any stored entry.
        let mut invalid = mint_candidate(101);
        invalid.native.header.tx_root[0] ^= 0xff;
        let first = *initial.iter().next().unwrap();
        assert!(ledger.save_proposal(&invalid, Some(first), None).is_err());
        assert_eq!(
            ledger
                .pending_ids()
                .unwrap()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            initial
        );

        // A block certified by the committee is always stored, evicting one
        // existing uncertified proposal so `pending_ids` stays at MAX_MEMBERS.
        let certified = mint_candidate(102);
        let cert_hash = certified.native.hash();
        let stmt = Statement::sign(
            &key,
            &committee,
            tip,
            &Msg::new(
                committee.members[&key_id].id.clone(),
                committee.quorum.clone(),
                1,
                Topic::Externalize(ExternalizePayload {
                    C: Ballot::new(1, &[cert_hash]),
                    HN: 1,
                }),
            ),
        )
        .unwrap();
        let cert_bytes = bincode::serialize(&Certificate {
            committee: committee.digest,
            height: 1,
            parent: tip,
            block: cert_hash,
            statements: vec![stmt],
        })
        .unwrap();
        let cert = committee.verify_certificate(&cert_bytes, 1, tip).unwrap();

        let (saved_hash, evicted) = ledger.save_proposal(&certified, None, Some(&cert)).unwrap();
        assert_eq!(saved_hash, cert_hash);
        let evicted = evicted.expect("expected one pending proposal to be evicted");
        assert!(initial.contains(&evicted));
        let after: BTreeSet<Hash> = ledger.pending_ids().unwrap().into_iter().collect();
        assert_eq!(after.len(), MAX_MEMBERS);
        assert!(after.contains(&cert_hash));
        assert!(!after.contains(&evicted));

        assert_eq!(
            ledger.apply_certified(&certified, &cert).unwrap(),
            cert_hash
        );
        assert_eq!(ledger.state().unwrap().tip_hash, cert_hash);
        assert!(ledger.pending_ids().unwrap().is_empty());
    }
}
