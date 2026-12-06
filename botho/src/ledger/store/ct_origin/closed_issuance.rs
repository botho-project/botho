//! Reuse verified gross issuance for completed origin epochs in this ledger.
use anyhow::Result;
use parking_lot::Mutex;
use std::collections::VecDeque;

#[derive(Default)]
pub(in crate::ledger::store) struct ClosedIssuance(Mutex<Entries>);

#[derive(Default)]
struct Entries {
    snapshot: usize,
    totals: VecDeque<(u64, u128)>,
}

impl ClosedIssuance {
    // One small FIFO per opened ledger, independent of chain age.
    const CAPACITY: usize = 32;

    pub(super) fn get_or_scan(
        &self,
        snapshot: usize,
        epoch: u64,
        scan: impl FnOnce() -> Result<u128>,
    ) -> Result<u128> {
        {
            let entries = self.0.lock();
            if entries.snapshot == snapshot {
                if let Some((_, total)) = entries.totals.iter().find(|(e, _)| *e == epoch) {
                    return Ok(*total);
                }
            }
        }
        // Don't hold the lock across disk reads. A late reader can use its
        // own result, but must never publish it into a newer snapshot.
        let total = scan()?;
        let mut entries = self.0.lock();
        if snapshot > entries.snapshot {
            entries.snapshot = snapshot;
            entries.totals.clear();
        }
        if entries.snapshot == snapshot && !entries.totals.iter().any(|(e, _)| *e == epoch) {
            if entries.totals.len() == Self::CAPACITY {
                entries.totals.pop_front();
            }
            entries.totals.push_back((epoch, total));
        }
        Ok(total)
    }

    /// The caller must have dirtied this top-level write and preserved every
    /// closed epoch's canonical blocks, payout contexts, schema interpretation
    /// and confidential batches. Other writes simply cause a cache miss.
    pub(super) fn commit_preserving_history(&self, write: heed::RwTxn<'_>) -> Result<()> {
        let next = write.id();
        write.commit()?;
        let mut entries = self.0.lock();
        if entries.snapshot.checked_add(1) == Some(next) {
            entries.snapshot = next;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::Ledger;
    use std::cell::Cell;

    #[test]
    fn only_known_commits_reuse_snapshot_totals() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ledger = Ledger::open(dir.path())?;
        let key = b"fixture/epoch-total";
        let note = b"fixture/observation";
        let put = |w: &mut heed::RwTxn<'_>, value: u128| -> Result<()> {
            Ok(ledger.meta_db.put(w, key, &value.to_le_bytes())?)
        };
        let scans = Cell::new(0);
        let read = || -> Result<u128> {
            let txn = ledger.env.read_txn()?;
            ledger.closed_issuance.get_or_scan(txn.id(), 0, || {
                scans.set(scans.get() + 1);
                let value = ledger.meta_db.get(&txn, key)?.unwrap();
                Ok(u128::from_le_bytes(value.try_into()?))
            })
        };
        let mut w = ledger.env.write_txn()?;
        put(&mut w, 42)?;
        w.commit()?;
        assert_eq!((read()?, read()?), (42, 42));

        let mut w = ledger.env.write_txn()?;
        ledger.meta_db.put(&mut w, note, b"new")?;
        ledger.closed_issuance.commit_preserving_history(w)?;
        assert_eq!(read()?, 42);
        let mut w = ledger.env.write_txn()?;
        put(&mut w, 314)?;
        w.abort();
        assert_eq!(read()?, 42);
        assert_eq!(scans.get(), 1);

        let mut w = ledger.env.write_txn()?;
        put(&mut w, 128)?;
        w.commit()?;
        let mut w = ledger.env.write_txn()?;
        ledger.meta_db.put(&mut w, note, b"next")?;
        ledger.closed_issuance.commit_preserving_history(w)?;
        assert_eq!(read()?, 128);
        assert_eq!(scans.get(), 2);
        Ok(())
    }

    #[test]
    fn late_reads_eviction_and_scan_errors_preserve_the_current_value() -> Result<()> {
        let cache = ClosedIssuance::default();
        let failure = || anyhow::bail!("scan unsuccessful");
        assert!(cache.get_or_scan(1, 0, failure).is_err());
        assert_eq!(cache.get_or_scan(1, 0, || Ok(19))?, 19);
        // Publish a new snapshot while a read at the older revision is scanning.
        cache.get_or_scan(1, 1, || {
            cache.get_or_scan(2, 1, || Ok(23))?;
            Ok(20)
        })?;
        assert_eq!(cache.get_or_scan(2, 1, failure)?, 23);
        for epoch in 2..=ClosedIssuance::CAPACITY as u64 + 1 {
            cache.get_or_scan(2, epoch, || Ok(u128::from(epoch)))?;
        }
        assert!(cache.get_or_scan(2, 1, failure).is_err());
        assert_eq!(cache.get_or_scan(2, 2, failure)?, 2);
        Ok(())
    }
}
