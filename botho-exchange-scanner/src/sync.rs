//! Sync state persistence.
//!
//! This module handles persisting the scanner's sync progress to disk,
//! enabling resumable scanning after restarts.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

/// Customer addresses covered by a checkpoint. Hybrid accounts already have
/// their full address recorded in `SyncState::hybrid_account`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanScope {
    subaddress_min: u64,
    subaddress_max: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    classical_address: Option<String>,
}

impl ScanScope {
    pub fn from_scanner(scanner: &crate::scanner::ExchangeScanner) -> Self {
        let (subaddress_min, subaddress_max) = scanner.subaddress_range();
        let classical_address = (!scanner.can_scan_hybrid())
            .then(|| scanner.view_account_key().default_subaddress().to_string());
        Self {
            subaddress_min,
            subaddress_max,
            classical_address,
        }
    }
}

/// Persistent sync state for the scanner.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncState {
    /// Hash of block zero on the verified RPC network for this checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genesis_hash: Option<String>,

    /// Last fully scanned block height. Only blocks that have reached
    /// `min_confirmations` are ever scanned (#1779), so every deposit at or
    /// below this height has already been credited.
    pub last_scanned_height: u64,

    /// Whether any block (including genesis) has been scanned. Disambiguates
    /// "scanned through block 0" from "nothing scanned yet", both of which
    /// have `last_scanned_height == 0`; without it block 0 would be re-scanned
    /// (and its deposits re-credited) on every pass. Absent in legacy state
    /// files, where it defaults to `false` (the old behavior).
    #[serde(default)]
    pub scanned_any: bool,

    /// Public account identity of the hybrid scanner that verified this
    /// history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hybrid_account: Option<String>,

    /// Address range and classical account identity, recorded before delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_scope: Option<ScanScope>,

    /// Which receipt stream produced the checkpoint. Older files track
    /// deposits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lottery_payouts_only: bool,

    /// Timestamp of last successful sync (Unix timestamp)
    pub last_sync_timestamp: u64,

    /// Total deposits detected so far
    pub total_deposits: u64,

    /// Total amount received (picocredits)
    pub total_amount: u128,

    /// Number of outputs scanned
    pub total_outputs_scanned: u64,
}

impl SyncState {
    /// Create a new empty sync state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep a single scanner writer for this state file across atomic renames.
    /// The OS releases this lock if the scanner exits unexpectedly.
    pub fn lock(path: &Path) -> anyhow::Result<std::fs::File> {
        let mut name = path.as_os_str().to_owned();
        name.push(".lock");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(name)?;
        file.try_lock()
            .with_context(|| format!("Could not lock scanner state {}", path.display()))?;
        Ok(file)
    }

    /// Check identity before any height override or deposit delivery. Older
    /// checkpoints with progress require the operator to identify the chain.
    pub fn check_network(
        &self,
        network: bth_address_codec::Network,
        explicitly_selected: bool,
    ) -> anyhow::Result<()> {
        if let Some(saved) = &self.genesis_hash {
            anyhow::ensure!(
                saved == network.genesis_hash(),
                "Checkpoint genesis differs from the configured {} genesis",
                network.chain_id()
            );
        } else {
            anyhow::ensure!(
                !self.has_progress() || explicitly_selected,
                "Legacy checkpoint has no chain identity. Set network in the configuration to its original chain before resuming"
            );
        }
        Ok(())
    }

    fn has_progress(&self) -> bool {
        self.scanned_any
            || self.last_scanned_height != 0
            || self.last_sync_timestamp != 0
            || self.total_deposits != 0
            || self.total_outputs_scanned != 0
            || self.total_amount != 0
    }

    /// Verify existing coverage before applying a start-height override.
    pub fn check_scope(
        &self,
        scope: &ScanScope,
        hybrid_account: Option<&str>,
        payouts_only: bool,
        adopt_legacy_scope: bool,
    ) -> anyhow::Result<()> {
        let bound = self.has_progress()
            || self.scan_scope.is_some()
            || self.hybrid_account.is_some()
            || self.lottery_payouts_only;
        if bound
            && (self.hybrid_account.as_deref() != hybrid_account
                || self.lottery_payouts_only != payouts_only
                || self.scan_scope.as_ref().is_some_and(|saved| saved != scope))
        {
            anyhow::bail!("checkpoint belongs to another scan configuration (account, subaddress range or receipt stream). Use a fresh state_file to replay the intended range and reconcile deposits by transaction hash and output index");
        }
        anyhow::ensure!(self.scan_scope.is_some() || !self.has_progress() || adopt_legacy_scope,
            "legacy checkpoint has no recorded scan scope. Resume with the original account and subaddress range using --adopt-legacy-scope, or replay into a fresh state_file");
        Ok(())
    }

    /// Load sync state from a file.
    ///
    /// Returns default state if the file doesn't exist.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            tracing::info!("No sync state file found, starting from scratch");
            return Ok(Self::default());
        }

        let content = std::fs::read_to_string(path)?;
        let state: SyncState = serde_json::from_str(&content)?;

        tracing::info!(
            "Loaded sync state: height={}, deposits={}, amount={}",
            state.last_scanned_height,
            state.total_deposits,
            state.total_amount
        );

        Ok(state)
    }

    /// Save sync state to a file.
    ///
    /// Uses atomic write (write to temp file, then rename) to prevent
    /// corruption.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let content = serde_json::to_string_pretty(self)?;

        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut pending = tempfile::NamedTempFile::new_in(directory)?;
        pending.write_all(content.as_bytes())?;
        pending.as_file().sync_all()?;
        pending.persist(path)?;

        tracing::debug!("Saved sync state: height={}", self.last_scanned_height);

        Ok(())
    }

    /// Update state after scanning a batch.
    pub fn update_after_batch(
        &mut self,
        end_height: u64,
        deposits_found: u64,
        amount_received: u128,
        outputs_scanned: u64,
    ) -> anyhow::Result<()> {
        let deposits = self
            .total_deposits
            .checked_add(deposits_found)
            .context("Deposit count exceeds checkpoint capacity")?;
        let amount = self
            .total_amount
            .checked_add(amount_received)
            .context("Deposit amount exceeds checkpoint capacity")?;
        let outputs = self
            .total_outputs_scanned
            .checked_add(outputs_scanned)
            .context("Output count exceeds checkpoint capacity")?;
        self.last_scanned_height = end_height;
        self.scanned_any = true;
        self.last_sync_timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.total_deposits = deposits;
        self.total_amount = amount;
        self.total_outputs_scanned = outputs;
        Ok(())
    }

    /// Get the starting height for the next scan.
    pub fn next_scan_height(&self) -> u64 {
        if self.last_scanned_height == 0 && !self.scanned_any {
            0
        } else {
            self.last_scanned_height + 1
        }
    }

    /// Position the checkpoint so the next scan starts at `height`
    /// (the `--from-height` override).
    pub fn set_start_height(&mut self, height: u64) {
        if height == 0 {
            self.last_scanned_height = 0;
            self.scanned_any = false;
        } else {
            self.last_scanned_height = height - 1;
            self.scanned_any = true;
        }
    }

    /// Plan the next batch: the inclusive block range `[start, end]` to scan,
    /// or `None` if there is nothing confirmed to scan yet.
    ///
    /// The range never extends past [`confirmed_tip`] (#1779): every deposit
    /// in a scanned block already has at least `min_confirmations`, so the
    /// checkpoint can advance to `end` without stranding a not-yet-confirmed
    /// deposit behind it. Blocks above the confirmed tip are left for a later
    /// pass, which will scan them exactly once when they mature. The range is
    /// also capped at `batch_size` blocks (#1656).
    pub fn plan_batch(
        &self,
        chain_height: u64,
        min_confirmations: u64,
        batch_size: u64,
    ) -> Option<(u64, u64)> {
        let start = self.next_scan_height();
        let tip = confirmed_tip(chain_height, min_confirmations)?;
        if start > tip {
            return None;
        }
        let end = std::cmp::min(start.saturating_add(batch_size.max(1) - 1), tip);
        Some((start, end))
    }

    /// Format a human-readable summary.
    pub fn summary(&self) -> String {
        let last_sync = if self.last_sync_timestamp > 0 {
            bth_util_utc::UtcTimestamp::from_unix_seconds(self.last_sync_timestamp as i64)
                .map(bth_util_utc::UtcTimestamp::export_label)
                .unwrap_or_else(|| "unknown".to_string())
        } else {
            "never".to_string()
        };

        let kind = if self.lottery_payouts_only {
            "lottery payouts"
        } else {
            "deposits"
        };
        format!(
            "Sync State:\n  Last height: {}\n  Last sync: {}\n  Total {kind}: {}\n  Total amount: {} picocredits\n  Outputs scanned: {}",
            self.last_scanned_height,
            last_sync,
            self.total_deposits,
            self.total_amount,
            self.total_outputs_scanned
        )
    }
}

/// Highest block whose outputs have at least `min_confirmations`
/// confirmations at `chain_height`, or `None` if no block does yet.
///
/// A block at height `h` has `chain_height - h + 1` confirmations (the tip
/// block itself has one). `min_confirmations` of `0` is treated as `1`: an
/// output cannot be credited before it is in a block.
pub fn confirmed_tip(chain_height: u64, min_confirmations: u64) -> Option<u64> {
    let needed = min_confirmations.max(1);
    chain_height.saturating_add(1).checked_sub(needed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_default_state() {
        let state = SyncState::default();
        assert_eq!(state.last_scanned_height, 0);
        assert_eq!(state.total_deposits, 0);
    }

    #[test]
    fn checkpoint_chain_binding_and_legacy_migration() {
        use bth_address_codec::Network::{Mainnet, Testnet};
        let mut state = SyncState::default();
        state.check_network(Mainnet, false).unwrap();
        state.update_after_batch(0, 0, 0, 0).unwrap();
        assert!(state.check_network(Mainnet, false).is_err());
        state.check_network(Testnet, true).unwrap();
        state.genesis_hash = Some(Testnet.genesis_hash().into());
        state.set_start_height(0);
        assert!(state.check_network(Mainnet, true).is_err());
        state.check_network(Testnet, true).unwrap();
    }

    #[test]
    fn checkpoint_binds_the_classical_account_and_both_range_limits() {
        use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
        use bth_util_from_random::FromRandom;
        use rand_core::SeedableRng;

        let mut rng = rand::rngs::StdRng::seed_from_u64(340);
        let view = RistrettoPrivate::from_random(&mut rng);
        let spend = RistrettoPublic::from(&RistrettoPrivate::from_random(&mut rng));
        let scope = |view, spend, min, max| {
            ScanScope::from_scanner(
                &crate::scanner::ExchangeScanner::new(view, spend, min, max).unwrap(),
            )
        };
        let original = scope(view, spend, 1, 3);
        let mut state = SyncState {
            scan_scope: Some(original.clone()),
            ..Default::default()
        };
        state.check_scope(&original, None, false, false).unwrap();
        let other_key = RistrettoPrivate::from_random(&mut rng);
        for changed in [
            scope(other_key, spend, 1, 3),
            scope(view, RistrettoPublic::from(&other_key), 1, 3),
            scope(view, spend, 0, 3),
            scope(view, spend, 1, 4),
            scope(view, spend, 2, 3),
        ] {
            assert!(state.check_scope(&changed, None, false, true).is_err());
        }
        assert!(state.check_scope(&original, None, true, true).is_err());
        state.update_after_batch(0, 0, 0, 0).unwrap();
        let mut old = serde_json::to_value(&state).unwrap();
        old.as_object_mut().unwrap().remove("scan_scope");
        let old: SyncState = serde_json::from_value(old).unwrap();
        assert!(old.check_scope(&original, None, false, false).is_err());
        old.check_scope(&original, None, false, true).unwrap();
        SyncState::default()
            .check_scope(&original, None, false, false)
            .unwrap();
    }

    #[test]
    fn only_one_scanner_can_bind_or_advance_a_checkpoint() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        let lock = SyncState::lock(&path).unwrap();
        SyncState::new().save(&path).unwrap();
        assert!(SyncState::lock(&path).is_err());
        drop(lock);
        assert!(SyncState::lock(&path).is_ok());
    }

    #[test]
    fn test_save_and_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");

        let state = SyncState {
            last_scanned_height: 12345,
            total_deposits: 42,
            ..SyncState::default()
        };

        state.save(&path).unwrap();

        let loaded = SyncState::load(&path).unwrap();
        assert_eq!(loaded.last_scanned_height, 12345);
        assert_eq!(loaded.total_deposits, 42);
    }

    #[test]
    fn deposit_and_payout_processes_can_checkpoint_together() {
        let dir = tempdir().unwrap();
        let config = crate::config::ScannerConfig {
            state_file: dir.path().join("progress"),
            ..Default::default()
        };
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for payouts_only in [false, true] {
                let barrier = &barrier;
                let path = config.checkpoint_path(payouts_only);
                scope.spawn(move || {
                    let mut state = SyncState {
                        lottery_payouts_only: payouts_only,
                        ..Default::default()
                    };
                    barrier.wait();
                    for h in 1..=12 {
                        state
                            .update_after_batch(h, u64::from(payouts_only), 0, 1)
                            .unwrap();
                        state.save(&path).unwrap();
                        let saved = SyncState::load(&path).unwrap();
                        assert_eq!(saved.lottery_payouts_only, payouts_only);
                        assert_eq!(saved.last_scanned_height, h);
                        assert_eq!(saved.total_deposits, if payouts_only { h } else { 0 });
                    }
                });
            }
        });
    }

    #[test]
    fn test_load_missing_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nonexistent.json");

        let state = SyncState::load(&path).unwrap();
        assert_eq!(state.last_scanned_height, 0);
    }

    #[test]
    fn test_update_after_batch() {
        let mut state = SyncState::default();

        state.update_after_batch(100, 5, 1000000, 500).unwrap();

        assert_eq!(state.last_scanned_height, 100);
        assert_eq!(state.total_deposits, 5);
        assert_eq!(state.total_amount, 1000000);
        assert_eq!(state.total_outputs_scanned, 500);

        state.update_after_batch(200, 3, 500000, 300).unwrap();

        assert_eq!(state.last_scanned_height, 200);
        assert_eq!(state.total_deposits, 8);
        assert_eq!(state.total_amount, 1500000);
    }

    #[test]
    fn test_next_scan_height() {
        let mut state = SyncState::default();
        assert_eq!(state.next_scan_height(), 0);

        state.last_scanned_height = 100;
        assert_eq!(state.next_scan_height(), 101);
    }

    /// Scanning block 0 must not leave the checkpoint where block 0 is
    /// scanned again (and its deposits re-credited) on the next pass.
    #[test]
    fn genesis_is_not_rescanned_after_being_scanned() {
        let mut state = SyncState::default();
        assert_eq!(state.next_scan_height(), 0);
        state.update_after_batch(0, 0, 0, 0).unwrap();
        assert_eq!(state.next_scan_height(), 1);
    }

    #[test]
    fn legacy_state_without_scanned_any_loads() {
        let state: SyncState = serde_json::from_str(
            r#"{"last_scanned_height":7,"last_scanned_hash":"","last_sync_timestamp":0,
                "total_deposits":0,"total_amount":0,"total_outputs_scanned":0}"#,
        )
        .unwrap();
        assert!(!state.scanned_any);
        assert_eq!(state.next_scan_height(), 8);
    }

    #[test]
    fn set_start_height_positions_next_scan() {
        let mut state = SyncState::default();
        state.update_after_batch(50, 0, 0, 0).unwrap();
        state.set_start_height(0);
        assert_eq!(state.next_scan_height(), 0);
        state.set_start_height(1);
        assert_eq!(state.next_scan_height(), 1);
        state.set_start_height(42);
        assert_eq!(state.next_scan_height(), 42);
    }

    #[test]
    fn confirmed_tip_counts_the_tip_block_as_one_confirmation() {
        // Chain at 100, need 10: blocks 0..=91 have >= 10 confirmations.
        assert_eq!(confirmed_tip(100, 10), Some(91));
        assert_eq!(confirmed_tip(100, 1), Some(100));
        assert_eq!(confirmed_tip(100, 0), Some(100));
        assert_eq!(confirmed_tip(9, 10), Some(0));
        assert_eq!(confirmed_tip(8, 10), None);
        assert_eq!(confirmed_tip(0, 1), Some(0));
    }

    #[test]
    fn confirmed_tip_does_not_overflow_at_u64_max() {
        // Saturates rather than panicking/wrapping; an unreachable height
        // is clamped, so the result is conservative (never above the tip).
        assert_eq!(confirmed_tip(u64::MAX, 1), Some(u64::MAX - 1));
        assert_eq!(confirmed_tip(u64::MAX, 0), Some(u64::MAX - 1));
        assert_eq!(confirmed_tip(u64::MAX, 10), Some(u64::MAX - 10));
    }

    /// The stored-hash field was dropped (#1792); state files that still
    /// carry `last_scanned_hash` must keep loading and round-trip cleanly.
    #[test]
    fn legacy_state_with_last_scanned_hash_still_loads() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(
            &path,
            r#"{"last_scanned_height":7,"scanned_any":true,"last_scanned_hash":"deadbeef",
                "last_sync_timestamp":0,"total_deposits":1,"total_amount":2,
                "total_outputs_scanned":3}"#,
        )
        .unwrap();
        let state = SyncState::load(&path).unwrap();
        assert_eq!(state.last_scanned_height, 7);
        state.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("last_scanned_hash"));
    }

    #[test]
    fn plan_batch_stops_at_the_confirmed_tip() {
        let mut state = SyncState::default();
        // Nothing has 10 confirmations yet.
        assert_eq!(state.plan_batch(5, 10, 100), None);
        // Chain at 50: only blocks 0..=41 are confirmed.
        assert_eq!(state.plan_batch(50, 10, 100), Some((0, 41)));
        state.update_after_batch(41, 0, 0, 0).unwrap();
        // No new confirmed blocks until the chain grows.
        assert_eq!(state.plan_batch(50, 10, 100), None);
        assert_eq!(state.plan_batch(53, 10, 100), Some((42, 44)));
    }

    #[test]
    fn plan_batch_respects_the_batch_cap() {
        let mut state = SyncState::default();
        state.update_after_batch(99, 0, 0, 0).unwrap();
        assert_eq!(state.plan_batch(10_000, 10, 1000), Some((100, 1099)));
        // A zero batch size still makes progress one block at a time.
        assert_eq!(state.plan_batch(10_000, 10, 0), Some((100, 100)));
    }
}
