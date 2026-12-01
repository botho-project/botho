//! Ordinary transfers in the mixed validator pool retain their native ID,
//! relay fee checks and inclusion window across certified confidential blocks.
use super::*;

pub(super) const META: &[u8] = b"ct1/scp/native/meta/";
pub(super) const BODY: &[u8] = b"ct1/scp/native/tx/";
#[derive(Serialize, Deserialize)]
pub(super) struct NativeEntry {
    pub entry: Entry,
    pub density: u64,
}
pub(super) fn decode(raw: &[u8]) -> Result<Transaction> {
    let tx: Transaction = crate::consensus::ct::decode(raw, MAX_TX)?;
    ensure!(
        bincode::serialize(&tx)? == raw,
        "noncanonical native transaction"
    );
    Ok(tx)
}
impl ConfidentialLedger {
    pub(super) fn native_entries(&self, read: &RoTxn<'_>) -> Result<Vec<(Hash, NativeEntry)>> {
        let mut out = Vec::new();
        for row in self.inner.meta_db.prefix_iter(read, META)? {
            let (key, raw) = row?;
            ensure!(out.len() < Self::MAX_POOL_ITEMS, "oversized native mempool");
            let entry: NativeEntry = crate::consensus::ct::decode(raw, MAX_TX)?;
            ensure!(
                (1..=MAX_TX).contains(&entry.entry.size),
                "invalid native entry length"
            );
            out.push((key[META.len()..].try_into()?, entry));
        }
        Ok(out)
    }
    pub(super) fn native_entry(
        &self,
        read: &RoTxn<'_>,
        tx: &Transaction,
        height: u64,
        size: usize,
    ) -> Result<Entry> {
        let view = self.inner.production_view(read);
        view.verify_transfer_for_block(tx, height)?;
        let mut targets = BTreeSet::new();
        for o in &tx.outputs {
            ensure!(
                targets.insert(o.target_key)
                    && self
                        .inner
                        .meta_db
                        .get(read, &target_key(&o.target_key))?
                        .is_none()
                    && view.get_utxo_by_target_key(&o.target_key)?.is_none(),
                "repeated or existing payment output target"
            );
        }
        Ok(Entry {
            size,
            work: ProofWork::default(),
            fee: tx.fee,
            images: tx.key_images().into_iter().collect(),
            targets,
        })
    }
    pub(super) fn native_tx_at(&self, txn: &RoTxn<'_>, id: Hash) -> Result<Transaction> {
        let raw = self
            .inner
            .meta_db
            .get(txn, &[BODY, &id].concat())?
            .context("missing native payment")?;
        let tx = decode(raw)?;
        ensure!(tx.hash() == id, "native payment differs from index");
        Ok(tx)
    }
    pub(crate) fn native_ids(&self, parent: Hash) -> Result<Vec<Hash>> {
        let read = self.inner.env.read_txn()?;
        if self.inner.chain_state_in(&read)?.tip_hash != parent {
            return Ok(vec![]);
        }
        let ids = self
            .inner
            .meta_db
            .prefix_iter(&read, META)?
            .take(Self::MAX_POOL_ITEMS)
            .map(|r| Ok(r?.0[META.len()..].try_into()?))
            .collect();
        ids
    }
    pub(crate) fn native_body(&self, parent: Hash, id: Hash) -> Result<Vec<u8>> {
        let read = self.inner.env.read_txn()?;
        ensure!(
            self.inner.chain_state_in(&read)?.tip_hash == parent,
            "native inventory parent changed"
        );
        Ok(bincode::serialize(&self.native_tx_at(&read, id)?)?)
    }
    /// Remove settled transfers and losing input/output reservations in the
    /// same transaction as certification. Leave unrelated native wires queued.
    pub(in super::super) fn prune_native(&self, w: &mut heed::RwTxn<'_>) -> Result<()> {
        let l = &self.inner;
        for (id, n) in self.native_entries(w)? {
            let mut spent = l.tx_index_db.get(w, &id)?.is_some();
            for image in &n.entry.images {
                spent |= l.key_images_db.get(w, image)?.is_some();
            }
            for target in &n.entry.targets {
                spent |= l.meta_db.get(w, &target_key(target))?.is_some()
                    || l.production_view(w)
                        .get_utxo_by_target_key(target)?
                        .is_some();
            }
            if spent {
                self.remove_native(w, id)?;
            }
        }
        Ok(())
    }
    fn remove_native(&self, w: &mut heed::RwTxn<'_>, id: Hash) -> Result<()> {
        for pre in [META, BODY] {
            self.inner.meta_db.delete(w, &[pre, &id].concat())?;
        }
        Ok(())
    }
    /// Recheck remaining ordinary payments at the new inclusion height. A
    /// database failure is propagated and never classifies a payment as stale.
    pub(crate) fn refresh_native(&self) -> Result<()> {
        let l = &self.inner;
        let read = l.env.read_txn()?;
        let state = l.chain_state_in(&read)?;
        let height = state.height.checked_add(1).context("slot overflow")?;
        let mut expired = Vec::new();
        for (id, entry) in self.native_entries(&read)? {
            let mut used = l.tx_index_db.get(&read, &id)?.is_some();
            for target in &entry.entry.targets {
                used |= l.meta_db.get(&read, &target_key(target))?.is_some()
                    || l.production_view(&read)
                        .get_utxo_by_target_key(target)?
                        .is_some();
            }
            if used {
                expired.push(id);
                continue;
            }

            let tx = self.native_tx_at(&read, id)?;
            match l
                .production_view(&read)
                .verify_transfer_for_block(&tx, height)
            {
                Ok(()) => {}
                Err(LedgerError::InvalidBlock(_)) => expired.push(id),
                Err(e) => return Err(e.into()),
            }
        }
        drop(read);
        if !expired.is_empty() {
            let mut w = l.env.write_txn()?;
            ensure!(
                l.chain_state_in(&w)?.tip_hash == state.tip_hash,
                "parent changed during native pool refresh"
            );
            for id in expired {
                self.remove_native(&mut w, id)?;
            }
            w.commit()?;
        }
        Ok(())
    }
}
