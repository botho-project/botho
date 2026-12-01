pub mod minter;

#[cfg(test)]
mod map_full_tests;

use anyhow::Result;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{mpsc::Receiver, Arc, Mutex, OnceLock, RwLock},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tracing::{info, warn};

use crate::{
    block::{calculate_block_reward, difficulty::EmissionController},
    commands::pending,
    config::{ledger_db_path_from_config, Config},
    ledger::Ledger,
    mempool::{Mempool, MempoolError},
    monetary::mainnet_policy,
    transaction::Transaction,
    wallet::Wallet,
};

/// Shared ledger type for RPC access
pub type SharedLedger = Arc<RwLock<Ledger>>;

/// Shared mempool type for RPC access
pub type SharedMempool = Arc<RwLock<Mempool>>;

/// The block-apply serialization point (#1565).
///
/// Every path that commits a block to the ledger locks this mutex around the
/// WHOLE apply: the parent-timestamp read, the emission `record_block`, the
/// ledger commit and the controller adopt. It replaces the old
/// ledger write-lock exclusion, so a commit can run off the node event loop
/// (in `spawn_blocking`) while readers keep their `ledger.read()` guards.
///
/// The mutex OWNS the emission controller rather than handing it back with a
/// job result: an apply that ran in between would otherwise compute
/// emission/difficulty state that skipped a committed block's `record_block`
/// (a #558-class persisted-difficulty divergence).
pub type ApplyState = Arc<Mutex<EmissionController>>;

pub use minter::{MintedMintingTx, Minter, MinterHealth, MintingWork};

// Reconnect runs every five seconds. Keep the epoch dataset across brief
// automatic pauses, and release it on the first status tick after expiry.
const PAUSED_DATASET_TTL: Duration = Duration::from_secs(30);

struct PausedDataset {
    dataset: minter::SharedDataset,
    // A worker in the native dataset builder still owns the allocation.
    // Start the idle period once the last retiring worker has joined.
    idle_since: Arc<OnceLock<Instant>>,
}

/// The main Botho node
pub struct Node {
    config: Config,
    /// Wallet is optional - relay/seed nodes don't need one
    wallet: Option<Wallet>,
    ledger: SharedLedger,
    mempool: SharedMempool,
    minter: Option<Minter>,
    paused_dataset: Option<PausedDataset>,
    /// Worker joins requested by a non-blocking minting stop. Keeping these
    /// handles lets restart refuse to overlap two minting generations and
    /// ensures final node teardown still waits for every worker.
    pending_minter_stops: Vec<JoinHandle<()>>,
    /// Stable, shared health handle for the *current* minter, used by the RPC
    /// layer and the periodic status loop for stuck-miner detection (#538).
    /// `None` until minting first starts; the inner handle is replaced on each
    /// `start_minting` and marked inactive on `stop_minting` so the flag is
    /// always queryable, even across start/stop cycles.
    minter_health: Arc<RwLock<Option<MinterHealth>>>,
    /// Receiver for minted minting transactions (to be submitted to consensus)
    minting_tx_receiver: Option<Receiver<MintedMintingTx>>,
    /// Directory containing config file (for finding pending_txs.bin)
    config_dir: PathBuf,
    queued_wallet_hashes: Mutex<HashSet<[u8; 32]>>,
    /// Emission controller for tx-based monetary policy, owned by the
    /// block-apply mutex (#1565). See [`ApplyState`].
    apply_state: ApplyState,
}

impl Node {
    /// Create a new node from config
    pub fn new(config: Config, config_path: &Path) -> Result<Self> {
        // Wallet is optional - only create if mnemonic is configured
        let wallet = if let Some(wallet_config) = config.wallet.as_ref() {
            Some(Wallet::from_config(wallet_config)?)
        } else {
            info!("Running in relay mode (no wallet configured)");
            None
        };

        // Open the ledger database (in same directory as config)
        let ledger_path = ledger_db_path_from_config(config_path);
        let ledger = Ledger::open_for_network(&ledger_path, config.network_type())
            .map_err(|e| anyhow::anyhow!("Failed to open ledger: {}", e))?;

        // Restore EmissionController from persisted chain state
        let state = ledger
            .get_chain_state()
            .map_err(|e| anyhow::anyhow!("Failed to get chain state: {}", e))?;
        let emission_controller = EmissionController::from_chain_state(
            state.difficulty,
            state.total_mined,
            state.total_fees_burned,
            state.total_tx,
            state.epoch_tx,
            state.epoch_emission,
            state.epoch_burns,
            state.current_reward,
        );

        // Create shared ledger and mempool
        let ledger = Arc::new(RwLock::new(ledger));
        let mempool = Arc::new(RwLock::new(Mempool::new()));

        // Get config directory for finding pending transactions file
        let config_dir = config_path.parent().unwrap_or(Path::new(".")).to_path_buf();

        Ok(Self {
            config,
            wallet,
            ledger,
            mempool,
            minter: None,
            paused_dataset: None,
            pending_minter_stops: Vec::new(),
            minter_health: Arc::new(RwLock::new(None)),
            minting_tx_receiver: None,
            config_dir,
            queued_wallet_hashes: Mutex::new(HashSet::new()),
            apply_state: Arc::new(Mutex::new(emission_controller)),
        })
    }

    /// Check if this node has a wallet configured
    pub fn has_wallet(&self) -> bool {
        self.wallet.is_some()
    }

    fn print_status(&self) -> Result<()> {
        let ledger = self
            .ledger
            .read()
            .map_err(|_| anyhow::anyhow!("Ledger lock poisoned"))?;
        let state = ledger
            .get_chain_state()
            .map_err(|e| anyhow::anyhow!("Failed to get chain state: {}", e))?;

        // Calculate monetary stats
        let net_supply = state.total_mined.saturating_sub(state.total_fees_burned);
        // Use block-based phase from MonetaryPolicy
        let policy = mainnet_policy();
        let phase = if policy.is_halving_phase(state.height) {
            let halving_epoch = state.height / policy.halving_interval;
            format!("Halving (epoch {})", halving_epoch)
        } else {
            "Tail Emission".to_string()
        };
        // Use block-based reward calculation
        let current_reward = calculate_block_reward(state.height + 1, state.total_mined);

        info!("=== Botho Node ===");
        if let Some(ref wallet) = self.wallet {
            info!(
                address = %wallet.address_string().replace('\n', ", "),
                "Wallet configured"
            );
        } else {
            info!("Mode: Relay (no wallet)");
        }
        info!(height = state.height, phase = phase, "Chain status");
        info!(
            block_reward_bth = current_reward as f64 / 1_000_000_000_000.0,
            "Block reward: {:.6} BTH",
            current_reward as f64 / 1_000_000_000_000.0
        );
        info!(
            net_supply_bth = net_supply as f64 / 1_000_000_000_000.0,
            mined_bth = state.total_mined as f64 / 1_000_000_000_000.0,
            burned_bth = state.total_fees_burned as f64 / 1_000_000_000_000.0,
            "Net supply: {:.6} BTH (mined: {:.6}, burned: {:.6})",
            net_supply as f64 / 1_000_000_000_000.0,
            state.total_mined as f64 / 1_000_000_000_000.0,
            state.total_fees_burned as f64 / 1_000_000_000_000.0
        );
        info!(
            peer_count = self.config.network.bootstrap_peers.len(),
            "Bootstrap peers configured"
        );
        // The old "No bootstrap peers configured" warning was removed (#1578):
        // an empty list still resolves to DNS / the built-in fallback seeds,
        // and `run` now logs the actual bootstrap source at resolution time.
        Ok(())
    }

    fn start_minting(&mut self) -> Result<()> {
        self.reap_minter_stops();
        if !self.pending_minter_stops.is_empty() {
            return Err(anyhow::anyhow!(
                "previous minting workers are still shutting down"
            ));
        }

        // Minting requires a wallet to receive rewards
        let wallet = self.wallet.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Cannot mine without a wallet. Run 'botho init' to create one.")
        })?;

        // `minting.threads == 0` means auto-detect. Route through
        // `default_mint_threads` so the default is RAM-aware: with one shared
        // RandomX dataset (#568) all threads share ONE ~2 GB dataset (not the
        // `N × 2 GB` that OOM-halted the live testnet, #539), and the count is
        // clamped to avoid oversubscribing a many-core box.
        // Shared with the RPC layer's reported thread count (#1436).
        let threads = minter::effective_mint_threads(self.config.minting.threads);

        info!(
            "Starting minting with {} threads (one shared ~2 GB RandomX dataset \
             across all threads, #568)",
            threads
        );

        // Each minter owns its own shutdown flag (see `Minter::new`). We must
        // NOT pass the node-wide `self.shutdown` here: `Minter::stop` sets the
        // shutdown flag permanently, so reusing a shared flag would make every
        // minter after the first stop a no-op (issue #388).
        let address = wallet.default_address();

        // Set initial work from chain state
        let ledger = self
            .ledger
            .read()
            .map_err(|_| anyhow::anyhow!("Ledger lock poisoned"))?;
        let state = ledger
            .get_chain_state()
            .map_err(|e| anyhow::anyhow!("Failed to get chain state: {}", e))?;
        drop(ledger);

        let work = MintingWork {
            prev_block_hash: state.tip_hash,
            height: state.height + 1,
            difficulty: state.difficulty,
            total_minted: state.total_mined,
            min_timestamp: state.next_min_timestamp(),
        };
        self.expire_paused_dataset(Instant::now());
        let dataset = self
            .paused_dataset
            .take()
            .map(|paused| paused.dataset)
            .unwrap_or_default();
        let mut minter = Minter::with_dataset(threads, address, dataset);
        self.minting_tx_receiver = minter.take_tx_receiver();
        minter.update_work(work);

        minter.start();

        // Publish this minter's health handle for RPC / stall detection (#538).
        // `start()` has already marked it active (begins the startup grace).
        if let Ok(mut h) = self.minter_health.write() {
            *h = Some(minter.health());
        }

        self.minter = Some(minter);

        Ok(())
    }

    /// Stop the workers immediately and keep only their epoch dataset for a
    /// short automatic pause. Start still waits for all retiring workers.
    pub(crate) fn pause_minting(&mut self) {
        if let Some(minter) = self.minter.take() {
            let idle_since = Arc::new(OnceLock::new());
            self.paused_dataset = Some(PausedDataset {
                dataset: minter.dataset(),
                idle_since: Arc::clone(&idle_since),
            });
            self.pending_minter_stops
                .push(minter.stop_async_then(move || {
                    let _ = idle_since.set(Instant::now());
                }));
        }
    }

    pub(crate) fn expire_paused_dataset(&mut self, now: Instant) {
        if self
            .paused_dataset
            .as_ref()
            .and_then(|paused| paused.idle_since.get())
            .is_some_and(|stopped| now.saturating_duration_since(*stopped) >= PAUSED_DATASET_TTL)
        {
            self.paused_dataset = None;
        }
    }

    fn stop_minting(&mut self) {
        if let Some(minter) = self.minter.take() {
            // Signal shutdown and mark health inactive immediately, but move
            // potentially expensive worker joins off the network event loop.
            self.pending_minter_stops.push(minter.stop_async());
        }
    }

    pub(crate) fn paused_workers_have_stopped(&self) -> bool {
        !self.pending_minter_stops.is_empty()
            && self
                .pending_minter_stops
                .iter()
                .all(JoinHandle::is_finished)
    }

    fn reap_minter_stops(&mut self) {
        let mut pending = std::mem::take(&mut self.pending_minter_stops);
        pending.retain(|handle| !handle.is_finished());
        self.pending_minter_stops = pending;
    }

    /// Wait for all detached minting workers during final node shutdown.
    pub fn finish_minting_shutdown(&mut self) {
        self.paused_dataset = None;
        if let Some(minter) = self.minter.take() {
            self.pending_minter_stops.push(minter.stop_async());
        }
        for handle in self.pending_minter_stops.drain(..) {
            let _ = handle.join();
        }
    }

    /// Clone the shared minter-health handle for stall detection / RPC
    /// reporting (#538). Returns the `Option`-wrapped handle: `None` inner
    /// means minting has never started; otherwise it reflects the
    /// current/last minter.
    pub fn minter_health(&self) -> Arc<RwLock<Option<MinterHealth>>> {
        self.minter_health.clone()
    }

    // --- Network integration methods ---

    /// Get the config
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Start minting (public for network integration)
    pub fn start_minting_public(&mut self) -> Result<()> {
        self.start_minting()
    }

    /// Stop minting (public for network integration)
    pub fn stop_minting_public(&mut self) {
        self.paused_dataset = None;
        self.stop_minting()
    }

    /// Print status (public for network integration)
    pub fn print_status_public(&self) -> Result<()> {
        self.print_status()
    }

    /// The block-apply mutex (#1565). Every off-loop apply job (#1566) holds
    /// it for the whole job: across the lottery computation and
    /// [`commit_block_locked`] for a consensus job, across every block of a
    /// sync batch.
    pub fn apply_state(&self) -> ApplyState {
        self.apply_state.clone()
    }

    /// Post-commit step, run on the node loop after a successful commit:
    /// purge the mempool against the new tip and hand the minter new work.
    ///
    /// `remove_invalid` here is what purges any transaction admitted to the
    /// mempool from a pre-commit ledger view while the commit was running
    /// (#1565 ledger reader audit).
    pub fn after_block_commit(&self, block: &crate::block::Block, new_difficulty: u64) {
        // Remove confirmed transactions from mempool and update dynamic fee state
        if let Ok(mut mempool) = self.mempool.write() {
            mempool.remove_confirmed(&block.transactions);
            // Also clean up any now-invalid transactions
            if let Ok(ledger) = self.ledger.read() {
                mempool.remove_invalid(&*ledger);
            }
        }

        if let Err(err) = self.acknowledge_queued_transactions(&block.transactions) {
            warn!("Failed to acknowledge confirmed wallet transactions: {err:#}");
        }

        // Note: Dynamic fee update is handled by the caller who has access to
        // consensus timing information. See update_dynamic_fee_after_block().

        // Update minter with new work if minting
        if let Some(ref minter) = self.minter {
            if let Ok(ledger) = self.ledger.read() {
                if let Ok(state) = ledger.get_chain_state() {
                    let work = MintingWork {
                        prev_block_hash: state.tip_hash,
                        height: state.height + 1,
                        difficulty: new_difficulty,
                        total_minted: state.total_mined,
                        min_timestamp: state.next_min_timestamp(),
                    };
                    info!(
                        height = work.height,
                        prev_hash = hex::encode(&work.prev_block_hash[0..8]),
                        "Updating minter work after block"
                    );
                    minter.update_work(work);
                }
            }
        }
    }

    /// Check if we've minted a minting transaction (non-blocking)
    /// Returns the raw MintedMintingTx for consensus submission (doesn't build
    /// block)
    pub fn check_minted_minting_tx(&mut self) -> Result<Option<MintedMintingTx>> {
        if let Some(ref receiver) = self.minting_tx_receiver {
            if let Ok(mined) = receiver.try_recv() {
                return Ok(Some(mined));
            }
        }
        Ok(None)
    }

    /// Get the current work version from the minter
    /// Returns 0 if minting is not active
    pub fn current_minting_work_version(&self) -> u64 {
        self.minter
            .as_ref()
            .map(|m| m.current_work_version())
            .unwrap_or(0)
    }

    // --- Mempool methods ---

    /// Submit a transaction to the mempool
    pub fn submit_transaction(&self, tx: Transaction) -> Result<[u8; 32], MempoolError> {
        let ledger = self
            .ledger
            .read()
            .map_err(|_| MempoolError::LedgerError("Ledger lock poisoned".to_string()))?;
        let mut mempool = self
            .mempool
            .write()
            .map_err(|_| MempoolError::LedgerError("Mempool lock poisoned".to_string()))?;
        mempool.add_tx(tx, &*ledger)
    }

    /// Get pending transaction count
    pub fn pending_tx_count(&self) -> usize {
        self.mempool.read().map(|m| m.len()).unwrap_or(0)
    }

    /// Get transactions from mempool for block building
    pub fn get_pending_transactions(&self, max_count: usize) -> Vec<Transaction> {
        self.mempool
            .read()
            .map(|m| m.get_transactions(max_count))
            .unwrap_or_default()
    }

    /// Get the shared mempool reference
    pub fn shared_mempool(&self) -> SharedMempool {
        self.mempool.clone()
    }

    /// Get the shared ledger reference
    pub fn shared_ledger(&self) -> SharedLedger {
        self.ledger.clone()
    }

    /// Get the wallet's view public key bytes (None if no wallet configured)
    pub fn wallet_view_key(&self) -> Option<[u8; 32]> {
        self.wallet
            .as_ref()
            .map(|w| w.default_address().view_public_key().to_bytes())
    }

    /// Get the wallet's spend public key bytes (None if no wallet configured)
    pub fn wallet_spend_key(&self) -> Option<[u8; 32]> {
        self.wallet
            .as_ref()
            .map(|w| w.default_address().spend_public_key().to_bytes())
    }

    /// Clean up invalid transactions from mempool
    pub fn cleanup_mempool(&self) {
        if let Ok(mut mempool) = self.mempool.write() {
            if let Ok(ledger) = self.ledger.read() {
                mempool.remove_invalid(&*ledger);
            }
            mempool.evict_old();
        }
    }

    /// Update dynamic fee state after a block is finalized.
    ///
    /// Call this after each block is added to update fee calculations based on
    /// congestion.
    ///
    /// # Arguments
    /// * `tx_count` - Number of transactions in the finalized block
    /// * `max_tx_count` - Maximum transactions per block (from consensus
    ///   config)
    /// * `at_min_block_time` - Whether block timing is at minimum (triggers fee
    ///   adjustment)
    ///
    /// # Returns
    /// The new fee base, or None if mempool lock failed
    pub fn update_dynamic_fee_after_block(
        &self,
        tx_count: usize,
        max_tx_count: usize,
        at_min_block_time: bool,
    ) -> Option<u64> {
        self.mempool.write().ok().map(|mut mempool| {
            mempool.update_dynamic_fee(tx_count, max_tx_count, at_min_block_time)
        })
    }

    /// Get the current dynamic fee state for diagnostics/RPC
    pub fn dynamic_fee_state(&self) -> Option<bth_cluster_tax::DynamicFeeState> {
        self.mempool
            .read()
            .ok()
            .map(|mempool| mempool.dynamic_fee_state())
    }

    fn acknowledge_queued_transactions(&self, transactions: &[Transaction]) -> Result<()> {
        if transactions.is_empty() {
            return Ok(());
        }
        let mut tracked = self
            .queued_wallet_hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if tracked.is_empty() {
            return Ok(());
        }
        let confirmed = transactions
            .iter()
            .map(Transaction::hash)
            .filter(|hash| tracked.contains(hash))
            .collect();
        pending::remove_hashes(
            &self.config_dir.join(pending::FILE_NAME),
            &confirmed,
            pending::LockMode::Try,
        )?;
        for hash in confirmed {
            tracked.remove(&hash);
        }
        Ok(())
    }

    /// Restore locally queued payments. Mempool admission is volatile, so the
    /// disk copy is acknowledged only after a successful ledger commit.
    pub fn load_pending_transactions(&self) -> Result<Vec<Transaction>> {
        let path = self.config_dir.join(pending::FILE_NAME);
        let transactions = pending::load_pending_txs(&path)?;
        if transactions.is_empty() {
            return Ok(Vec::new());
        }
        let mut tracked = self
            .queued_wallet_hashes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut confirmed = HashSet::new();
        let mut loaded = Vec::new();
        for tx in transactions {
            let hash = tx.hash();
            if self
                .ledger
                .read()
                .map_err(|_| anyhow::anyhow!("ledger lock poisoned"))?
                .get_transaction_location(&hash)?
                .is_some()
            {
                confirmed.insert(hash);
                continue;
            }
            tracked.insert(hash);
            match self.submit_transaction(tx.clone()) {
                Ok(_) => loaded.push(tx),
                Err(err) => warn!(
                    "Queued transaction {} remains on disk: {err:#}",
                    hex::encode(hash)
                ),
            }
        }
        // Covers a crash after the ledger committed but before queue cleanup.
        if let Err(err) = pending::remove_hashes(&path, &confirmed, pending::LockMode::Try) {
            warn!("Failed to acknowledge already-confirmed wallet transactions: {err:#}");
        }
        Ok(loaded)
    }
}

/// True when `error` (from [`commit_block_locked`]) is the ledger's LMDB map
/// filling up (`MDB_MAP_FULL`, #1535): a local storage fault, not an invalid
/// block. The node cannot store any further block until it is restarted with
/// a larger map, so callers must not penalize the peer that served the block
/// or treat the block as rejected.
pub fn is_ledger_map_full(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::ledger::LedgerError>()
        .is_some_and(crate::ledger::LedgerError::is_map_full)
}

/// Operator message logged when a block write hits `MDB_MAP_FULL` (#1535).
pub const LEDGER_MAP_FULL_MESSAGE: &str = "LEDGER STORAGE FULL: the LMDB map is exhausted \
     (MDB_MAP_FULL), so this node cannot store any more blocks and its height will not \
     advance. This is a local storage fault, not an invalid block or a misbehaving peer. \
     Restart the node on a build with a larger ledger map size; the chain is intact and \
     the refused block is accepted after restart (see docs/operations/memory-budget.md)";

/// Commit `block` with the apply mutex ALREADY held by the caller
/// (`controller` is the guarded emission controller). The only commit path:
/// used by every off-loop apply job (#1566). A consensus job holds one guard
/// across `apply_lottery_to_block` and this commit so the lottery sees
/// exactly the state `add_block_inner` validates against.
///
/// Parent-timestamp read, emission `record_block`, the single-txn commit and
/// the controller adopt all happen under that one guard. No ledger write lock:
/// the mutex is the writer exclusion, and `add_block_with_emission` takes
/// `&self` (LMDB serializes the write txn itself).
pub fn commit_block_locked(
    ledger: &SharedLedger,
    controller: &mut EmissionController,
    block: &crate::block::Block,
) -> Result<u64> {
    info!(
        "Adding block {} from network (hash: {})",
        block.height(),
        hex::encode(&block.hash()[0..8])
    );

    // M5 (#554): capture the PARENT tip timestamp BEFORE adding the block.
    // After `add_block` the chain tip becomes this very block, so the parent
    // delta must be read first to drive the time-based difficulty controller.
    // Read under the apply mutex (#1565), so no other commit can land between
    // this read and the commit below.
    let parent_timestamp: Option<u64> = ledger
        .read()
        .ok()
        .and_then(|l| l.get_chain_state().ok())
        .map(|s| s.tip_timestamp);

    // Update emission controller with block data. Only the burn share of
    // fees is destroyed; the rest is redistributed via the lottery pool
    // (audit cycle 6, M4). Mirror the ledger's accounting by using the
    // validated burn amount, not the gross fee total, so the emission
    // controller's supply/burn figures stay consistent with chain state.
    let tx_count = block.transactions.len() as u64;
    let reward_paid = block.minting_tx.reward;
    let fees_burned: u64 = block.lottery_summary.amount_burned;

    // M5 (#554): difficulty is driven by observed block TIME, not tx count.
    // Derive the inter-block time from the parent's timestamp captured above.
    // Protocol 8.0.0 (#1848): acceptance now only requires `ts > MTP`, so the
    // gap to the parent may be zero or negative; `observed_block_time` floors
    // it at MIN_OBSERVED_BLOCK_TIME_SECS (a backward stamp is one bounded
    // hardening step, not a free pass). `None` when there is no usable parent
    // (genesis / first block, where tip_timestamp is 0) leaves difficulty
    // unchanged for that block.
    let observed_secs: Option<u64> = parent_timestamp.and_then(|parent| {
        crate::block::difficulty::observed_block_time(parent, block.header.timestamp)
    });

    // H3 (#558): compute the prospective emission state on a CLONE so the
    // in-memory controller is not mutated until the atomic DB write below
    // succeeds. The block and the emission/difficulty counters must commit
    // in a SINGLE LMDB write txn — a crash between two separate commits
    // would advance the chain height while leaving difficulty/epoch state
    // stale, and on restart the node would compute a hard-validated
    // difficulty that diverges from peers (permanent fork from one crash).
    let old_difficulty = controller.difficulty;
    let mut next_controller = controller.clone();
    let (new_difficulty, new_reward) =
        next_controller.record_block(tx_count, reward_paid, fees_burned, observed_secs);

    if new_difficulty != old_difficulty {
        info!(
            "Difficulty adjustment at height {} (observed block time {:?}s): {} -> {}",
            block.height(),
            observed_secs,
            old_difficulty,
            new_difficulty,
        );
    }

    let emission = crate::ledger::EmissionStateUpdate {
        difficulty: new_difficulty,
        total_tx: next_controller.total_tx,
        epoch_tx: next_controller.epoch_tx,
        epoch_emission: next_controller.epoch_emission,
        epoch_burns: next_controller.epoch_burns,
        current_reward: new_reward,
    };

    // Single atomic write: block + emission state share one wtxn/commit.
    // Through a READ guard (#1565): the apply mutex, not the RwLock, excludes
    // concurrent writers, and `add_block_inner`'s read-validate-then-write is
    // serialized by that mutex.
    ledger
        .read()
        .map_err(|_| anyhow::anyhow!("Ledger lock poisoned"))?
        .add_block_with_emission(block, emission)
        .map_err(|e| {
            // Keep the typed `LedgerError` as the source (#1535) so callers
            // can tell a local storage fault (`is_ledger_map_full`) from an
            // invalid block. The context repeats it so `{}` keeps the former
            // "Failed to add network block: <ledger error>" message.
            let message = format!("Failed to add network block: {e}");
            anyhow::Error::new(e).context(message)
        })?;

    // The atomic write committed: now adopt the mutated controller in
    // memory, still inside the apply mutex. Doing this only AFTER a
    // successful commit keeps the in-memory controller consistent with
    // persisted chain state even if the write had failed (the block-add path
    // is the sole mutator of this state).
    *controller = next_controller;

    Ok(new_difficulty)
}

impl Drop for Node {
    fn drop(&mut self) {
        self.finish_minting_shutdown();
    }
}

#[cfg(test)]
mod paused_dataset_tests {
    use super::*;
    use bth_transaction_types::constants::Network;

    #[test]
    fn paused_dataset_expires_at_deadline_or_on_explicit_stop() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_relay(Network::Testnet);
        let mut node = Node::new(config, &dir.path().join("config.toml")).unwrap();
        let deadline = Instant::now() + PAUSED_DATASET_TTL;
        let dataset = minter::SharedDataset::default();
        let retained = Arc::downgrade(&dataset);
        let idle_since = Arc::new(OnceLock::new());
        node.paused_dataset = Some(PausedDataset {
            dataset,
            idle_since: Arc::clone(&idle_since),
        });
        node.expire_paused_dataset(deadline);
        assert!(
            retained.upgrade().is_some(),
            "a retiring worker still owns this dataset"
        );
        idle_since.set(deadline - PAUSED_DATASET_TTL).unwrap();
        node.expire_paused_dataset(deadline - Duration::from_nanos(1));
        assert!(retained.upgrade().is_some());
        node.expire_paused_dataset(deadline);
        assert!(retained.upgrade().is_none());

        let dataset = minter::SharedDataset::default();
        let retained = Arc::downgrade(&dataset);
        node.paused_dataset = Some(PausedDataset {
            dataset,
            idle_since: Arc::new(OnceLock::new()),
        });
        node.stop_minting_public();
        assert!(retained.upgrade().is_none());
    }
}
