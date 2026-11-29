//! Pending signed transfers for the exact parent named by their proofs.
use super::*;
use serde::{Deserialize, Serialize};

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
    /// Verify the signed transfer at one immutable parent before competing for
    /// the writer lock. The writer checks the parent again and reserves all
    /// spent images and new targets against concurrent submissions.
    pub fn submit_transfer(&self, raw: Vec<u8>) -> Result<Hash> {
        ensure!(
            !raw.is_empty() && raw.len() <= MAX_TX,
            "invalid confidential transfer size"
        );
        let l = &self.inner;
        let read = l.env.read_txn()?;
        ensure!(
            l.meta_db.get(&read, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "confidential intake requires an enrolled validator ledger"
        );
        let state = l.chain_state_in(&read)?;
        let id = transaction_id(&raw);
        if l.meta_db.get(&read, &tx_key(&id))?.is_some() {
            return Ok(id);
        }
        let key = [BODY, &id].concat();
        if l.meta_db.get(&read, PARENT)? == Some(&state.tip_hash)
            && l.meta_db.get(&read, &key)? == Some(raw.as_slice())
        {
            return Ok(id);
        }
        let checked = self.batch_at(
            &read,
            state.tip_hash,
            state.height.checked_add(1).context("slot overflow")?,
            &BTreeSet::new(),
            std::slice::from_ref(&raw),
        )?;
        drop(read);
        let mut w = l.env.write_txn()?;
        if l.meta_db.get(&w, &tx_key(&id))?.is_some() {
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
        if let Some(stored) = l.meta_db.get(&w, &key)? {
            ensure!(stored == raw, "conflicting transfer identity");
            return Ok(id);
        }
        let entries = self.pool_entries(&w)?;
        ensure!(
            entries.len() < Self::MAX_POOL_ITEMS,
            "confidential mempool full"
        );
        for (_, other) in entries {
            ensure!(
                checked.images.is_disjoint(&other.images)
                    && checked.targets.is_disjoint(&other.targets),
                "conflict with pending confidential transfer"
            );
        }
        let entry = Entry {
            work: checked.work,
            fee: checked.fees,
            size: raw.len(),
            images: checked.images,
            targets: checked.targets,
        };
        l.meta_db
            .put(&mut w, &[META, &id].concat(), &bincode::serialize(&entry)?)?;
        l.meta_db.put(&mut w, &key, &raw)?;
        w.commit()?;
        Ok(id)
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
    pub(crate) fn transfer_status(&self, id: Hash) -> Result<serde_json::Value> {
        let read = self.inner.env.read_txn()?;
        let meta = self.inner.meta_db;
        if let Some(pos) = meta.get(&read, &tx_key(&id))? {
            ensure!(pos.len() == 12, "invalid settled transaction position");
            let height = u64::from_le_bytes(pos[..8].try_into()?);
            return Ok(
                serde_json::json!({"status":"confirmed","height":height,"block":hex::encode(block_at(self.inner.blocks_db,&read,height)?.hash())}),
            );
        }
        let tip = self.inner.chain_state_in(&read)?.tip_hash;
        let pending = meta.get(&read, PARENT)? == Some(&tip)
            && meta.get(&read, &[BODY, &id].concat())?.is_some();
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
        let block = crate::consensus::BlockBuilder::build_direct(mint, Vec::new());
        let parent = block.header.prev_block_hash;
        let read = self.inner.env.read_txn()?;
        ensure!(
            self.inner.chain_state_in(&read)?.tip_hash == parent,
            "stale mining result"
        );
        let mut transfers = Vec::new();
        if self.inner.meta_db.get(&read, PARENT)? == Some(&parent) {
            let mut entries = self.pool_entries(&read)?;
            entries.sort_by(|(a, x), (b, y)| {
                (u128::from(y.fee) * x.size as u128)
                    .cmp(&(u128::from(x.fee) * y.size as u128))
                    .then(a.cmp(b))
            });
            let mut work = ProofWork::default();
            // The lottery appends at most four outputs. Each has three
            // 32-byte keys, fixed amounts and a 1,088-byte ML-KEM envelope.
            let lottery_reserve = bth_transaction_clsag::lottery_v2::CANDIDATE_MAX_AWARDS * 2048;
            let mut used = bincode::serialized_size(&block)? as usize + 64 + lottery_reserve;
            for (id, entry) in entries {
                if let Some(next) = work.add(entry.work) {
                    if used + 4 + entry.size <= MAX_BLOCK {
                        transfers.push(self.pool_body_at(&read, id)?);
                        used += 4 + entry.size;
                        work = next;
                    }
                }
            }
        }
        drop(read);
        self.seal(block, transfers)
    }
}

#[cfg(test)]
mod tests {
    use super::ProofWork;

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
