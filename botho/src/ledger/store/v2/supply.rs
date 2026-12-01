//! Monetary values exposed by the public chain and supply RPCs.
use super::{
    db_op, fixed, DerivationReads, Ledger, LedgerError, ProductionView, META_DIFFICULTY,
    META_FEES_BURNED, META_TOTAL_MINED,
};

pub(crate) struct SupplySnapshot {
    pub height: u64,
    pub tip_hash: [u8; 32],
    pub difficulty: u64,
    pub total_mined: u128,
    pub total_fees_burned: u128,
    pub circulating_supply: u128,
    pub lottery_pool: u128,
}

impl Ledger {
    /// Read the tip, monetary counters and lottery pool at a single committed
    /// height.
    pub(crate) fn supply_snapshot(&self) -> Result<SupplySnapshot, LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("supply read txn"))?;
        self.production_view(&txn).supply_snapshot()
    }
}

impl ProductionView<'_, '_> {
    pub(in crate::ledger::store) fn supply_snapshot(&self) -> Result<SupplySnapshot, LedgerError> {
        let height = self.height()?;
        let read = |key: &[u8]| {
            self.ledger
                .meta_db
                .get(self.txn, key)
                .map_err(db_op("read supply metadata"))?
                .ok_or_else(|| {
                    LedgerError::InconsistentRecord(format!(
                        "missing {}",
                        String::from_utf8_lossy(key)
                    ))
                })
        };
        let counter = |key: &[u8]| -> Result<u128, LedgerError> {
            let bytes = read(key)?;
            // Existing genesis stores wrote two eight-byte zeroes. Applied blocks
            // and V2 snapshot restores write the full u128 counters.
            if height == 0 && bytes == [0; 8] {
                return Ok(0);
            }
            Ok(u128::from_le_bytes(fixed(bytes)?))
        };
        let total_mined = counter(META_TOTAL_MINED)?;
        let total_fees_burned = counter(META_FEES_BURNED)?;
        let circulating_supply = total_mined.checked_sub(total_fees_burned).ok_or_else(|| {
            LedgerError::InconsistentRecord("burned fees exceed gross issuance".into())
        })?;
        Ok(SupplySnapshot {
            height,
            tip_hash: self.tip_hash()?,
            difficulty: u64::from_le_bytes(fixed(read(META_DIFFICULTY)?)?),
            total_mined,
            total_fees_burned,
            circulating_supply,
            lottery_pool: self.lottery_pool()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::store::{META_HEIGHT, META_LOTTERY_POOL};
    use tempfile::tempdir;

    #[test]
    fn supply_snapshot_reads_one_revision_including_legacy_genesis() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let mut legacy = ledger.env.write_txn().unwrap();
        for key in [META_TOTAL_MINED, META_FEES_BURNED] {
            assert_eq!(
                ledger.meta_db.get(&legacy, key).unwrap(),
                Some(&[0u8; 16][..])
            );
            ledger
                .meta_db
                .put(&mut legacy, key, &0u64.to_le_bytes())
                .unwrap();
        }
        legacy.commit().unwrap();
        assert_eq!(ledger.get_chain_state().unwrap().total_mined, 0);
        let first = ledger.env.read_txn().unwrap();
        let original = ledger.production_view(&first);
        assert_eq!(original.supply_snapshot().unwrap().circulating_supply, 0);
        assert_eq!(original.supply_snapshot().unwrap().lottery_pool, 0);
        let issued = u128::from(u64::MAX) + 5;
        let mut update = ledger.env.write_txn().unwrap();
        for (key, value) in [
            (META_TOTAL_MINED, issued),
            (META_FEES_BURNED, 7),
            (META_LOTTERY_POOL, 19),
        ] {
            ledger
                .meta_db
                .put(&mut update, key, &value.to_le_bytes())
                .unwrap();
        }
        ledger
            .meta_db
            .put(&mut update, META_HEIGHT, &1u64.to_le_bytes())
            .unwrap();
        update.commit().unwrap();
        let old = original.supply_snapshot().unwrap();
        assert_eq!((old.height, old.total_mined, old.lottery_pool), (0, 0, 0));
        drop(first);
        let new = ledger.supply_snapshot().unwrap();
        assert_eq!(
            (new.height, new.circulating_supply, new.lottery_pool),
            (1, issued - 7, 19)
        );
    }

    #[test]
    fn chain_state_and_snapshot_require_complete_controller_and_tip() {
        use crate::ledger::store::{v2_tests::ledger_at_height_one, META_EPOCH_TX};
        let dir = tempdir().unwrap();
        let (ledger, tip) = ledger_at_height_one(dir.path());
        let state = ledger.get_chain_state().unwrap();
        assert_eq!(state.tip_timestamp, tip.header.timestamp);
        let mut txn = ledger.env.write_txn().unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_EPOCH_TX, &1u64.to_le_bytes())
            .unwrap();
        txn.commit().unwrap();
        assert!(ledger.get_chain_state().is_err());
        assert!(ledger.create_snapshot().is_err());

        ledger.update_emission_state(1000, 1, 2, 3, 4, 5).unwrap();
        assert_eq!(ledger.get_chain_state().unwrap().current_reward, 5);
        let mut txn = ledger.env.write_txn().unwrap();
        ledger.meta_db.put(&mut txn, META_EPOCH_TX, &[3]).unwrap();
        txn.commit().unwrap();
        assert!(ledger.get_chain_state().is_err());

        ledger.update_emission_state(1000, 1, 2, 3, 4, 5).unwrap();
        let mut txn = ledger.env.write_txn().unwrap();
        ledger.blocks_db.delete(&mut txn, &tip.height()).unwrap();
        txn.commit().unwrap();
        assert!(ledger.get_chain_state().is_err());
        assert!(ledger.create_snapshot().is_err());
    }

    #[test]
    fn supply_snapshot_requires_valid_counters_after_genesis() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let mut txn = ledger.env.write_txn().unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_HEIGHT, &1u64.to_le_bytes())
            .unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_TOTAL_MINED, &0u64.to_le_bytes())
            .unwrap();
        txn.commit().unwrap();
        assert!(ledger.supply_snapshot().is_err());
        assert!(ledger.get_chain_state().is_err());
        let mut txn = ledger.env.write_txn().unwrap();
        for key in [META_TOTAL_MINED, META_FEES_BURNED] {
            ledger
                .meta_db
                .put(&mut txn, key, &0u128.to_le_bytes())
                .unwrap();
        }
        txn.commit().unwrap();
        assert!(ledger.supply_snapshot().is_err()); // missing pool
        let mut txn = ledger.env.write_txn().unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_LOTTERY_POOL, &[0; 8])
            .unwrap();
        txn.commit().unwrap();
        assert!(ledger.supply_snapshot().is_err());
        let mut txn = ledger.env.write_txn().unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_LOTTERY_POOL, &[0; 16])
            .unwrap();
        ledger
            .meta_db
            .put(&mut txn, META_FEES_BURNED, &1u128.to_le_bytes())
            .unwrap();
        txn.commit().unwrap();
        assert!(ledger.supply_snapshot().is_err()); // burns exceed issuance
    }
}
