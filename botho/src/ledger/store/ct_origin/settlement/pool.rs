//! Shared reservations for native payments and parent-bound confidential
//! proofs.
use super::*;
use crate::transaction::Transaction;
use serde::{Deserialize, Serialize};
mod native;
use native::NativeEntry;

const PREFIX: &[u8] = b"ct1/scp/pool/";
const PARENT: &[u8] = b"ct1/scp/pool/parent";
const META: &[u8] = b"ct1/scp/pool/meta/";
const BODY: &[u8] = b"ct1/scp/pool/tx/";

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub(super) struct ProofWork {
    pub gates: usize,
    pub constraints: usize,
    pub rings: usize,
}
impl ProofWork {
    pub fn add(self, other: Self) -> Option<Self> {
        let next = Self {
            gates: self.gates.checked_add(other.gates)?,
            constraints: self.constraints.checked_add(other.constraints)?,
            rings: self.rings.checked_add(other.rings)?,
        };
        (next.gates <= 1_048_576 && next.constraints <= 4_194_304 && next.rings <= 5120)
            .then_some(next)
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    work: ProofWork,
    fee: u64,
    size: usize,
    images: BTreeSet<Hash>,
    targets: BTreeSet<Hash>,
}
struct ProposalBudget {
    slots: usize,
    native_bytes: usize,
    total_bytes: usize,
    work: ProofWork,
    fees: u64,
}
impl ProposalBudget {
    fn new(mint_block_size: usize) -> Self {
        let native_bytes =
            mint_block_size + bth_transaction_clsag::lottery_v2::CANDIDATE_MAX_AWARDS * 2048;
        Self {
            slots: crate::consensus::ConsensusConfig::default()
                .max_txs_per_slot
                .saturating_sub(1),
            native_bytes,
            total_bytes: native_bytes + 64,
            work: ProofWork::default(),
            fees: 0,
        }
    }
    fn reserve(&mut self, entry: &Entry, native: bool) -> bool {
        let Some(fees) = self.fees.checked_add(entry.fee) else {
            return false;
        };
        let Some(work) = self.work.add(entry.work) else {
            return false;
        };
        let total = self.total_bytes + entry.size + if native { 0 } else { 4 };
        let native_bytes = self.native_bytes + if native { entry.size } else { 0 };
        if self.slots == 0 || total > MAX_BLOCK || native_bytes > MAX_NATIVE_BLOCK {
            return false;
        }
        self.fees = fees;
        self.work = work;
        self.total_bytes = total;
        self.native_bytes = native_bytes;
        self.slots -= 1;
        true
    }
}
impl ConfidentialLedger {
    pub const MAX_TRANSFER_BYTES: usize = MAX_TX;
    pub const MAX_POOL_ITEMS: usize = 256;

    fn pool_entries(&self, tx: &RoTxn<'_>) -> Result<Vec<(Hash, Entry)>> {
        let mut entries = Vec::new();
        for row in self.inner.meta_db.prefix_iter(tx, META)? {
            let (key, raw) = row?;
            ensure!(
                entries.len() < Self::MAX_POOL_ITEMS,
                "oversized confidential mempool"
            );
            let entry: Entry = crate::consensus::ct::decode(raw, 4096)?;
            ensure!(
                (1..=MAX_TX).contains(&entry.size),
                "invalid mempool body length"
            );
            entries.push((key[META.len()..].try_into()?, entry));
        }
        Ok(entries)
    }
    pub(super) fn clear_pool(&self, tx: &mut heed::RwTxn<'_>) -> Result<()> {
        let meta = self.inner.meta_db;
        let keys = meta
            .prefix_iter(tx, PREFIX)?
            .map(|row| row.map(|(k, _)| k.to_vec()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for key in keys {
            meta.delete(tx, &key)?;
        }
        Ok(())
    }
    /// Both formats reserve inputs and output keys in the same write
    /// transaction. Keep the previous confidential row encoding for
    /// already-enrolled signers.
    pub fn submit_transfer(&self, raw: Vec<u8>) -> Result<Hash> {
        self.admit_wire(raw, None)
    }
    /// Submit only the confidential proof just reviewed by a local wallet.
    /// A stale-parent response authorizes the wallet to prepare a new review.
    /// An already confirmed copy receives its original receipt across tip
    /// changes.
    pub(crate) fn submit_for_parent(&self, parent: Hash, raw: Vec<u8>) -> Result<Option<Hash>> {
        ensure!(
            raw.starts_with(b"BCT1") && raw.len() <= MAX_TX,
            "invalid confidential transfer"
        );
        let id = transaction_id(&raw);
        match self.admit_wire(raw.clone(), Some((parent, id, false))) {
            Ok(id) => Ok(Some(id)),
            Err(error) => {
                let txn = self.inner.env.read_txn()?;
                if self.confirmed_wire(&txn, &id, false, &raw)? {
                    return Ok(Some(id));
                }
                if self.inner.chain_state_in(&txn)?.tip_hash != parent {
                    return Ok(None);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn admit_wire(
        &self,
        raw: Vec<u8>,
        expected: Option<(Hash, Hash, bool)>,
    ) -> Result<Hash> {
        ensure!(
            !raw.is_empty() && raw.len() <= MAX_TX,
            "invalid transfer size"
        );
        let native = if raw.starts_with(b"BCT1") {
            None
        } else {
            Some(native::decode(&raw)?)
        };
        let id = native
            .as_ref()
            .map_or_else(|| transaction_id(&raw), Transaction::hash);
        let is_native = native.is_some();
        let l = &self.inner;
        let read = l.env.read_txn()?;
        ensure!(
            l.meta_db.get(&read, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "wallet intake requires an enrolled validator ledger"
        );
        let state = l.chain_state_in(&read)?;
        ensure!(
            expected.is_none_or(|(tip, pin, kind)| tip == state.tip_hash
                && pin == id
                && kind == is_native),
            "relayed transfer differs from its inventory"
        );
        let body_key = [if is_native { native::BODY } else { BODY }, &id].concat();
        if self.confirmed_wire(&read, &id, is_native, &raw)? {
            return Ok(id);
        }
        if !is_native
            && l.meta_db.get(&read, PARENT)? == Some(&state.tip_hash)
            && l.meta_db.get(&read, &body_key)? == Some(raw.as_slice())
        {
            return Ok(id);
        }
        let next = state.height.checked_add(1).context("slot overflow")?;
        let (entry, density) = match native {
            None => {
                let checked = self.batch_at(
                    &read,
                    state.tip_hash,
                    next,
                    &BTreeSet::new(),
                    std::slice::from_ref(&raw),
                )?;
                drop(read);
                (
                    Entry {
                        work: checked.work,
                        fee: checked.fees,
                        size: raw.len(),
                        images: checked.images,
                        targets: checked.targets,
                    },
                    None,
                )
            }
            Some(tx) => {
                let entry = self.native_entry(&read, &tx, next, raw.len())?;
                drop(read);
                // Use the ordinary node's relay checks and cluster-adjusted priority.
                let mut admission = crate::mempool::Mempool::new();
                admission.add_tx(tx, l)?;
                (
                    entry,
                    Some(
                        admission
                            .admitted_fee_density(&id)
                            .context("missing native priority")?,
                    ),
                )
            }
        };
        let mut w = l.env.write_txn()?;
        if self.confirmed_wire(&w, &id, is_native, &raw)? {
            return Ok(id);
        }
        ensure!(
            l.chain_state_in(&w)?.tip_hash == state.tip_hash,
            "parent changed during transfer verification"
        );
        if l.meta_db.get(&w, PARENT)? != Some(&state.tip_hash) {
            self.clear_pool(&mut w)?;
            l.meta_db.put(&mut w, PARENT, &state.tip_hash)?;
        }
        if let Some(stored) = l.meta_db.get(&w, &body_key)? {
            ensure!(stored == raw, "conflicting transfer identity");
            return Ok(id);
        }
        let ct = self.pool_entries(&w)?;
        let ordinary = self.native_entries(&w)?;
        ensure!(
            ct.len() + ordinary.len() < Self::MAX_POOL_ITEMS,
            "payment mempool full"
        );
        for other in ct
            .iter()
            .map(|(_, e)| e)
            .chain(ordinary.iter().map(|(_, n)| &n.entry))
        {
            ensure!(
                entry.images.is_disjoint(&other.images)
                    && entry.targets.is_disjoint(&other.targets),
                "conflict with pending transfer"
            );
        }
        if let Some(density) = density {
            l.meta_db.put(
                &mut w,
                &[native::META, &id].concat(),
                &bincode::serialize(&NativeEntry { entry, density })?,
            )?;
        } else {
            l.meta_db
                .put(&mut w, &[META, &id].concat(), &bincode::serialize(&entry)?)?;
        }
        l.meta_db.put(&mut w, &body_key, &raw)?;
        w.commit()?;
        Ok(id)
    }
    fn confirmed_wire(&self, txn: &RoTxn<'_>, id: &Hash, native: bool, raw: &[u8]) -> Result<bool> {
        let l = &self.inner;
        if !native {
            return Ok(l.meta_db.get(txn, &tx_key(id))?.is_some());
        }
        let Some(pos) = l.tx_index_db.get(txn, id)? else {
            return Ok(false);
        };
        ensure!(pos.len() == 12, "invalid native transaction position");
        let height = u64::from_le_bytes(pos[..8].try_into()?);
        let index = u32::from_le_bytes(pos[8..].try_into()?) as usize;
        let block = block_at(l.blocks_db, txn, height)?;
        let confirmed = block
            .transactions
            .get(index)
            .context("native index outside certified block")?;
        // The native ID excludes ring signatures. Only the certified wire is
        // an idempotent retry after the input has already been spent.
        ensure!(
            confirmed.hash() == *id && bincode::serialize(confirmed)? == raw,
            "different wire for confirmed native transaction"
        );
        Ok(true)
    }
    fn confirmation(&self, txn: &RoTxn<'_>, id: &Hash) -> Result<Option<u64>> {
        let l = &self.inner;
        let pos = l
            .meta_db
            .get(txn, &tx_key(id))?
            .or(l.tx_index_db.get(txn, id)?);
        pos.map(|raw| {
            ensure!(raw.len() == 12, "invalid transfer index");
            Ok(u64::from_le_bytes(raw[..8].try_into()?))
        })
        .transpose()
    }
    pub(crate) fn pool_ids(&self, parent: Hash) -> Result<Vec<Hash>> {
        let read = self.inner.env.read_txn()?;
        if self.inner.meta_db.get(&read, PARENT)? != Some(&parent) {
            return Ok(Vec::new());
        }
        let ids = self
            .inner
            .meta_db
            .prefix_iter(&read, META)?
            .take(Self::MAX_POOL_ITEMS)
            .map(|row| Ok(row?.0[META.len()..].try_into()?))
            .collect();
        ids
    }
    /// Check the only block allowed to contain a parent-bound proof. A missing
    /// mempool entry alone says nothing about whether another validator has it.
    pub(crate) fn wallet_inclusion(
        &self,
        id: Hash,
        parent: Hash,
        parent_height: u64,
    ) -> Result<serde_json::Value> {
        let ledger = &self.inner;
        let txn = ledger.env.read_txn()?;
        ensure!(
            ledger.meta_db.get(&txn, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "certified wallet ledger required"
        );
        let height = parent_height
            .checked_add(1)
            .context("inclusion height overflow")?;
        let state = ledger.chain_state_in(&txn)?;
        if state.height < height {
            ensure!(
                state.height == parent_height && state.tip_hash == parent,
                "wallet parent differs from accepted tip"
            );
            return Ok(serde_json::json!({"status":"undecided","txHash":hex::encode(id)}));
        }
        let block = block_at(ledger.blocks_db, &txn, height)?;
        ensure!(
            block.header.prev_block_hash == parent
                && ledger.meta_db.get(&txn, &cert_key(height))?.is_some(),
            "no certified decision for the reviewed parent"
        );
        authenticate_body(&txn, ledger.contexts_db, ledger.meta_db, &block)?;
        let body = ledger
            .meta_db
            .get(&txn, &batch_key(height))?
            .context("missing certified transfer batch")?;
        let mut included = false;
        for offset in wire::receipt_offsets(body)? {
            let raw = blob(&mut &body[offset..], MAX_TX)?;
            if transaction_id(raw) == id {
                included = true;
                break;
            }
        }
        ensure!(
            self.confirmation(&txn, &id)? == included.then_some(height),
            "transaction index disagrees with certified batch"
        );
        Ok(
            serde_json::json!({"status": if included {"confirmed"} else {"expired"},
            "txHash":hex::encode(id), "height":height,"parent":hex::encode(parent),"block":hex::encode(block.hash())}),
        )
    }

    pub(crate) fn transfer_status(&self, id: Hash) -> Result<serde_json::Value> {
        let read = self.inner.env.read_txn()?;
        let meta = self.inner.meta_db;
        if let Some(height) = self.confirmation(&read, &id)? {
            return Ok(
                serde_json::json!({"status":"confirmed","height":height,"block":hex::encode(block_at(self.inner.blocks_db,&read,height)?.hash())}),
            );
        }
        let tip = self.inner.chain_state_in(&read)?.tip_hash;
        let pending = (meta.get(&read, PARENT)? == Some(&tip)
            && meta.get(&read, &[BODY, &id].concat())?.is_some())
            || meta.get(&read, &[native::BODY, &id].concat())?.is_some();
        Ok(serde_json::json!({"status":if pending {"pending"} else {"unknown"}}))
    }
    pub(crate) fn pool_body(&self, parent: Hash, id: Hash) -> Result<Vec<u8>> {
        let read = self.inner.env.read_txn()?;
        ensure!(
            self.inner.meta_db.get(&read, PARENT)? == Some(&parent),
            "transfer parent unavailable"
        );
        self.pool_body_at(&read, id)
    }
    fn pool_body_at(&self, read: &RoTxn<'_>, id: Hash) -> Result<Vec<u8>> {
        let raw = self
            .inner
            .meta_db
            .get(read, &[BODY, &id].concat())?
            .context("pending transfer unavailable")?;
        ensure!(
            raw.len() <= MAX_TX && transaction_id(raw) == id,
            "invalid queued transfer"
        );
        Ok(raw.to_vec())
    }
    /// Construct a proposal from a fresh standard mining result and signed
    /// mempool transfers, preserving proof-work and wire limits.
    pub fn mined_candidate(&self, mint: crate::block::MintingTx) -> Result<CandidateBlock> {
        let parent = mint.prev_block_hash;
        let block = crate::consensus::BlockBuilder::build_direct(mint, Vec::new());
        let read = self.inner.env.read_txn()?;
        ensure!(
            self.inner.chain_state_in(&read)?.tip_hash == parent,
            "stale mining result"
        );
        let mut entries: Vec<_> = self
            .native_entries(&read)?
            .into_iter()
            .map(|(id, n)| (id, n.entry, Some(n.density)))
            .collect();
        if self.inner.meta_db.get(&read, PARENT)? == Some(&parent) {
            entries.extend(
                self.pool_entries(&read)?
                    .into_iter()
                    .map(|(id, e)| (id, e, None)),
            );
        }
        // Native priority is already normalized by the node's relay policy.
        // Confidential bids use the signed fee per wire byte. Compare the
        // fractions exactly and use the transaction hash for deterministic ties.
        let rank = |e: &Entry, density: Option<u64>| {
            density.map_or((u128::from(e.fee), e.size as u128), |d| (u128::from(d), 1))
        };
        entries.sort_by(|(a, x, px), (b, y, py)| {
            let (xn, xd) = rank(x, *px);
            let (yn, yd) = rank(y, *py);
            (yn * xd).cmp(&(xn * yd)).then(a.cmp(b))
        });
        let mut native = Vec::new();
        let mut confidential = Vec::new();
        let mut budget = ProposalBudget::new(bincode::serialized_size(&block)? as usize);
        for (id, entry, density) in entries {
            if budget.reserve(&entry, density.is_some()) {
                if density.is_some() {
                    native.push(self.native_tx_at(&read, id)?);
                } else {
                    confidential.push(self.pool_body_at(&read, id)?);
                }
            }
        }
        drop(read);
        self.seal(
            crate::consensus::BlockBuilder::build_direct(block.minting_tx, native),
            confidential,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(size: usize, fee: u64) -> Entry {
        Entry {
            size,
            fee,
            work: ProofWork::default(),
            images: BTreeSet::new(),
            targets: BTreeSet::new(),
        }
    }

    #[test]
    fn shared_slot_count_reserves_one_for_the_mint() {
        let mut budget = ProposalBudget::new(4096);
        let payment = entry(1024, 1);
        for index in 1..crate::consensus::ConsensusConfig::default().max_txs_per_slot {
            assert!(budget.reserve(&payment, index % 2 == 0));
        }
        assert!(!budget.reserve(&payment, true));
        assert!(!budget.reserve(&payment, false));
    }

    #[test]
    fn skipped_item_leaves_budgets_available_for_other_payments() {
        let mut budget = ProposalBudget::new(4096);
        let native_room = MAX_NATIVE_BLOCK - budget.native_bytes;
        assert!(!budget.reserve(&entry(native_room + 1, u64::MAX), true));
        assert!(budget.reserve(&entry(native_room, 1), true));
        let outer_room = MAX_BLOCK - budget.total_bytes - 4;
        assert!(!budget.reserve(&entry(1, u64::MAX), false));
        assert!(!budget.reserve(&entry(outer_room + 1, 0), false));
        let mut excessive = entry(1, 0);
        excessive.work.rings = 5121;
        assert!(!budget.reserve(&excessive, false));
        assert!(budget.reserve(&entry(outer_room, u64::MAX - 1), false));
        assert_eq!(budget.total_bytes, MAX_BLOCK);
        assert_eq!(budget.native_bytes, MAX_NATIVE_BLOCK);
        assert_eq!(budget.fees, u64::MAX);
    }

    #[test]
    fn selection_and_verification_share_inclusive_work_bounds() {
        let limit = ProofWork {
            gates: 1_048_576,
            constraints: 4_194_304,
            rings: 5120,
        };
        assert!(ProofWork::default().add(limit).is_some());
        for extra in [
            ProofWork {
                gates: 1,
                ..Default::default()
            },
            ProofWork {
                constraints: 1,
                ..Default::default()
            },
            ProofWork {
                rings: 1,
                ..Default::default()
            },
            ProofWork {
                gates: usize::MAX,
                ..Default::default()
            },
        ] {
            assert!(limit.add(extra).is_none());
        }
    }
}
