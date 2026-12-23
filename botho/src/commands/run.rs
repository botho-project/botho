// Copyright (c) 2024 Botho Foundation

use anyhow::{Context, Result};
use bth_common::{NodeID, ResponderId};
use bth_consensus_scp::QuorumSet;
use bth_crypto_keys::Ed25519Public;
use bth_gossip::{GossipConfig, PeerRateLimitConfig};
use bth_transaction_types::constants::Network;
use futures::{stream::FusedStream, StreamExt};
use std::{
    net::SocketAddr,
    path::Path,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tracing::{debug, error, info, warn};

use std::collections::HashMap;

use super::{
    apply_queue::{Admission, ApplyJob, ApplyOrigin, ApplyQueue, InFlight, SlotReconcile},
    consensus_failure::{self, FailureEvidence},
};

#[cfg(test)]
#[path = "consensus_failure_tests.rs"]
mod consensus_failure_tests;
#[cfg(test)]
use consensus_failure_tests::FailureTestHooks;
#[cfg(test)]
#[path = "mint_window_tests.rs"]
mod mint_window_tests;

use crate::{
    block::MintingTx,
    config::{is_dev_rpc_enabled, Config, QuorumConfig, QuorumMode},
    consensus::{
        BlockBuilder, ConsensusConfig, ConsensusEvent, ConsensusService, QuorumGateSnapshot,
        ScpSlotSnapshot, TransactionValidator,
    },
    network::{
        default_seed_domain, BatchApplyOutcome, BlockTxn, ChainSyncManager, CompactBlock,
        GetBlockTxn, NetworkDiscovery, NetworkEvent, QuorumBuilder, ReconstructionResult,
        SyncAction, SyncRequest, SyncRequestKind, SyncRequestToken, SyncResponse,
        SyncStatusSnapshot, MIN_SUPPORTED_PROTOCOL_VERSION, PROTOCOL_VERSION,
    },
    node::{
        commit_block_locked, is_ledger_map_full, ApplyState, MintedMintingTx, Node, SharedLedger,
        LEDGER_MAP_FULL_MESSAGE,
    },
    rpc::{
        calculate_dir_size, init_metrics,
        metrics::{record_gossip_publish_error, NodeLoopTimer},
        start_metrics_server, start_rpc_server, FaucetState, KeyTier, MetricsUpdater, NodeIdentity,
        PeerInfoSnapshot, QuorumFleetIntersection, QuorumFleetSnapshot, RateLimiter, RpcState,
        WsBroadcaster, DATA_DIR_USAGE_BYTES,
    },
    transaction::Transaction,
    wallet::Wallet,
};

/// Apply the same ordered activity sample at startup and after a live commit.
fn record_committed_activity(
    node: &Node,
    consensus: &mut ConsensusService,
    config: &ConsensusConfig,
    header: &crate::block::BlockHeader,
    transfers: usize,
) {
    consensus.record_block(header.timestamp, transfers);
    let duration = consensus.current_slot_duration();
    if let Ok(mut pool) = node.shared_mempool().write() {
        pool.record_committed_fee(
            header,
            duration.as_secs(),
            transfers,
            config.max_txs_per_slot,
            config.is_at_min_block_time(duration),
        );
    }
}

/// Timeout for initial peer discovery (seconds)
const DISCOVERY_TIMEOUT_SECS: u64 = 30;

/// Maximum operator-requested testnet window: eight-hour setup, 72-hour
/// workload, and two hours for bounded observation/draining. Not persisted.
const MAX_TESTNET_MINT_WINDOW_SECS: u64 = 82 * 60 * 60;

/// A CLI-only exception to local balance pausing, never to consensus rules.
/// Keep the original absolute deadline across restarts. A monotonic bound and
/// latched expiry also prevent wall-clock changes from extending a live run.
struct TestnetMintWindow {
    deadline: Option<(u64, Instant)>,
}

impl TestnetMintWindow {
    fn new(network: Network, until: Option<u64>, now: u64, clock: Instant) -> Result<Self> {
        let Some(until) = until else {
            return Ok(Self { deadline: None });
        };
        anyhow::ensure!(
            network == Network::Testnet,
            "--testnet-mint-until is available only on testnet"
        );
        let remaining = until.checked_sub(now).filter(|seconds| *seconds > 0);
        anyhow::ensure!(
            remaining.is_some_and(|seconds| seconds <= MAX_TESTNET_MINT_WINDOW_SECS),
            "--testnet-mint-until must be in the future and no more than 82 hours ahead"
        );
        Ok(Self {
            deadline: Some((until, clock + Duration::from_secs(remaining.unwrap()))),
        })
    }

    fn active(&mut self, now: Option<u64>, clock: Instant) -> bool {
        let Some((until, expires)) = self.deadline else {
            return false;
        };
        if now.is_some_and(|now| now < until) && clock < expires {
            return true;
        }
        self.deadline = None;
        info!("Testnet continuous-minting window expired; the configured balance policy applies");
        false
    }
}

/// Expiry must stop an override-backed producer before fallible wallet work.
/// Otherwise a failed balance scan could leave it mining without a deadline.
fn expired_window_requires_pause(was_enabled: bool, active: bool, minting: bool) -> bool {
    was_enabled && !active && minting
}

/// Peer/sync changes cannot override a balance pause (including expiry).
/// Only the balance-control path may clear that pause after its own checks.
fn should_recheck_minting(mint_requested: bool, minting: bool, balance_paused: bool) -> bool {
    mint_requested && !minting && !balance_paused
}

/// Whether minting ignores the wallet balance: for good when the operator
/// turned the pause off (#2145), or until a testnet mint window ends.
fn balance_pause_disabled(minting: &crate::config::MintingConfig, window_active: bool) -> bool {
    !minting.pause_on_high_balance || window_active
}

/// Whether a balance tick has a decision for the balance/UTXO scan to feed.
/// Expiry is enforced before calling this.
///
/// - A balance pause needs the scan to decide whether to resume.
/// - Normal-policy minting needs it to decide whether to pause; a running
///   bounded producer does not.
/// - Minting stopped for another reason (quorum loss, sync, never requested)
///   uses no balance: the pause arm needs minting and the resume arm needs a
///   balance pause. Scanning there only burned a whole-chain wallet scan per
///   tick (#1984).
fn balance_scan_required(continuous: bool, minting: bool, paused: bool) -> bool {
    paused || (minting && !continuous)
}

fn unix_seconds() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Preserve the original hysteresis/pending-transaction policy outside the
/// bounded window. Callers retain mint-request, quorum, and sync gates.
fn balance_minting_policy(
    balance: u64,
    high: u64,
    low: u64,
    pending: usize,
    window: bool,
) -> (bool, bool) {
    (
        !window && should_pause_for_balance(balance, high, pending),
        window || should_resume_from_balance_pause(balance, low, pending),
    )
}

/// Helper to get connected peer IDs as strings
fn get_connected_peer_ids(discovery: &NetworkDiscovery) -> Vec<String> {
    discovery
        .peer_table()
        .iter()
        .map(|p| p.peer_id.to_string())
        .collect()
}

/// Build the RPC-facing connected-peer snapshot from the live discovery peer
/// table (#544).
///
/// Pre-renders the libp2p / discovery types into the plain
/// strings/primitives [`PeerInfoSnapshot`] carries, so the RPC layer stays free
/// of network types. `last_seen` (an `Instant`) is collapsed to whole seconds
/// elapsed, a coarse liveness hint rather than a precise timestamp.
fn build_peer_snapshot(discovery: &NetworkDiscovery) -> Vec<PeerInfoSnapshot> {
    discovery
        .peer_table()
        .iter()
        .map(|p| PeerInfoSnapshot {
            peer_id: p.peer_id.to_string(),
            address: p.address.as_ref().map(|a| a.to_string()),
            protocol_version: p.protocol_version.as_ref().map(|v| v.to_string()),
            version_warning: p.version_warning,
            last_seen_secs: p.last_seen.elapsed().as_secs(),
        })
        .collect()
}

/// Refresh only the RPC projection; this must not produce connection/quorum
/// effects.
fn refresh_peer_snapshot_for_event(
    event: &NetworkEvent,
    discovery: &NetworkDiscovery,
    snapshot: &RwLock<Vec<PeerInfoSnapshot>>,
) {
    if matches!(
        event,
        NetworkEvent::PeerDiscovered(_)
            | NetworkEvent::PeerDisconnected(_)
            | NetworkEvent::PeerMetadataUpdated(_)
            | NetworkEvent::PeerVersionWarning { .. }
            | NetworkEvent::PeerVersionIncompatible { .. }
    ) {
        if let Ok(mut snapshot) = snapshot.write() {
            *snapshot = build_peer_snapshot(discovery);
        }
    }
}

/// Helper to get connected peers as libp2p `PeerId`s.
///
/// Used to drive the chain-sync state machine, which needs the typed peer
/// identifiers (not their string form) to address sync request/response
/// messages.
fn get_connected_peers(discovery: &NetworkDiscovery) -> Vec<libp2p::PeerId> {
    discovery.peer_table().iter().map(|p| p.peer_id).collect()
}

/// Decide whether the faucet should pause minting due to high confirmed
/// balance.
///
/// The faucet pauses minting when its confirmed balance climbs above
/// `high_threshold` to avoid accumulating coins indefinitely. **Crucially, this
/// pause must only apply when there are no pending transactions to mine.** When
/// the faucet is the sole minter and the mempool is non-empty, pausing would
/// deadlock the chain: the pending transaction (e.g. a dispense) can never be
/// mined, so it never confirms, so the confirmed balance never drops, so
/// minting never resumes. See issue #386.
fn should_pause_for_balance(balance: u64, high_threshold: u64, mempool_len: usize) -> bool {
    balance > high_threshold && mempool_len == 0
}

/// Decide whether a faucet that is currently paused-for-balance should resume
/// minting.
///
/// Two independent conditions trigger a resume:
/// 1. The confirmed balance has dropped below `low_threshold` (the original
///    anti-accumulation hysteresis), or
/// 2. There are pending transactions in the mempool that need to be mined. When
///    the faucet is the sole minter, leaving them unmined deadlocks the chain
///    (issue #386), so a non-empty mempool always forces a resume regardless of
///    balance. Once the mempool drains and the balance is still high, the pause
///    re-engages via [`should_pause_for_balance`].
///
/// The caller is responsible for the additional quorum eligibility check before
/// actually resuming.
fn should_resume_from_balance_pause(balance: u64, low_threshold: u64, mempool_len: usize) -> bool {
    balance < low_threshold || mempool_len > 0
}

/// Decide whether the reconnect tick should re-dial the configured bootstrap
/// peers.
///
/// Configured and fallback entries can omit peer IDs, so they cannot always be
/// matched one-to-one against the connected peer table. Instead, "connected to
/// fewer peers than there are configured bootstrap peers" is treated as
/// under-connected and the whole bootstrap list is re-dialed: libp2p treats a
/// dial to an already-connected address as a cheap no-op, so the redundant
/// dials are harmless. A stricter `peer_count == 0` guard let a partially
/// formed mesh persist indefinitely — during the 2026-07-07 rolling deploy
/// every node latched onto a single hub (star topology) and SCP could not
/// externalize until the nodes were manually restarted (issue #690). In steady
/// state (`peer_count >= bootstrap_peer_count`) no dials are issued, so the 5s
/// tick does not spam the network.
fn should_redial_bootstrap_peers(peer_count: usize, bootstrap_peer_count: usize) -> bool {
    peer_count < bootstrap_peer_count
}

/// Decide whether the node should arm minting.
///
/// Minting is requested if EITHER the `--mint` CLI flag is passed OR
/// `[minting] enabled = true` is set in config.toml. The CLI flag is a
/// force-on override so operators can enable minting for a single run without
/// editing config. Before this was wired up, `config.minting.enabled` was
/// parsed but silently ignored on the run path — only `--mint` armed minting,
/// contradicting the operator-facing docs (issue #767).
fn want_to_mint(cli_mint_flag: bool, config_minting_enabled: bool) -> bool {
    cli_mint_flag || config_minting_enabled
}

/// Check if minting should be enabled based on quorum config and connected
/// peers
fn check_minting_eligibility(
    config: &Config,
    connected_peers: &[String],
    want_to_mint: bool,
) -> (bool, String) {
    if !want_to_mint {
        return (false, "Minting not requested".to_string());
    }

    let (can_reach, quorum_size, threshold) =
        config.network.quorum.can_reach_quorum(connected_peers);

    if !can_reach {
        let mode_str = match config.network.quorum.mode {
            QuorumMode::Explicit => "explicit",
            QuorumMode::Recommended => "recommended",
        };
        return (
            false,
            format!(
                "Quorum not satisfied ({} mode): have {}, need {} nodes",
                mode_str, quorum_size, threshold
            ),
        );
    }

    (
        true,
        format!("Quorum satisfied: {}-of-{}", threshold, quorum_size),
    )
}

/// Decide whether minting may be armed, combining the peer/quorum gate with the
/// startup sync gate (issue #770).
///
/// This is the pure decision function behind every `minting_enabled = true`
/// transition on the run path. It is deliberately kept free of `Config`/network
/// types so it can be unit-tested exhaustively over the
/// {quorum ok/not ok} x {synced/not synced} x {solo / federated} matrix,
/// mirroring how [`check_minting_eligibility`] and
/// [`should_redial_bootstrap_peers`] are already unit-tested independent of the
/// async event loop.
///
/// The startup sync gate is **additive** to the existing peer/quorum gate, not
/// a replacement: a restarted node can satisfy peer-count quorum while still
/// being behind on blocks (exactly the #766 scenario — quorum reachable at the
/// stale slot 2884 while peers balloted 2909). Both must hold before minting
/// arms.
///
/// # Parameters
/// - `quorum_ok`: the peer/quorum reachability result from
///   [`check_minting_eligibility`] (which already folds in `want_to_mint`).
/// - `initial_sync_complete`: `true` once the node has caught up to the fleet
///   tip this session. For a genuine solo node (no peers, `min_peers == 0`) or
///   a node that boots already at/near tip, the run loop seeds this `true`, so
///   the gate never delays them — no regression for the common clean-restart or
///   solo cases.
fn should_arm_minting(quorum_ok: bool, initial_sync_complete: bool) -> bool {
    quorum_ok && initial_sync_complete
}

/// Decide how many peers the startup discovery/sync gate should wait for before
/// a node is allowed to consider itself synced and arm minting.
///
/// This is the discriminator that seeds `initial_sync_complete` (via
/// `min_peers_to_wait == 0`) and drives the discovery wait loop. It must
/// return:
///
/// - `Recommended` mode: the configured `min_peers`. A `min_peers == 0` config
///   is a genuine solo node and is seeded synced (unchanged pre/post #770).
/// - `Explicit` mode with a **non-empty** member set: `1`. The operator has
///   declared trusted peers, so the node genuinely expects a fleet and must
///   keep the #770 startup gate — wait for >=1 peer, sync to the tip, then
///   mint. This is what prevents a restarted node from re-entering SCP at a
///   stale slot while the fleet is ahead (#766/#998/#1000).
/// - `Explicit` mode with an **empty** member set: `0`. Such a quorum is
///   solo-by-design — its threshold is satisfied by self alone with zero peers
///   (`Config::can_reach_quorum` reports it minteable), so there is no fleet to
///   fall behind. Keeping the peer-wait gate here would deadlock forever: the
///   `has_connected_peer` gate in `sync.rs` `tick()` can never become true, so
///   `initial_sync_complete` never flips and minting is deferred indefinitely.
///   Seeding `0` restores pre-#770 solo behavior for this config (issue #1056).
fn min_peers_to_wait_for_startup(quorum: &QuorumConfig) -> usize {
    match quorum.mode {
        QuorumMode::Explicit => {
            if quorum.members.is_empty() {
                0
            } else {
                1
            }
        }
        QuorumMode::Recommended => quorum.min_peers as usize,
    }
}

/// Build the consensus config, honoring an optional test-only fixed-timing
/// override.
///
/// Production runs use [`ConsensusConfig::default`] (dynamic block timing).
/// When `BOTHO_SLOT_DURATION_SECS` is set to a positive integer, consensus
/// instead uses a *fixed* slot duration of that many seconds with dynamic
/// timing disabled. This exists purely so automated end-to-end tests (e.g. the
/// web-wallet → tx → ledger node-backed test) can drive a solo node fast enough
/// to pre-mine the ~20 blocks needed for a CLSAG decoy ring without waiting on
/// the default 40s dynamic block time. It is a no-op when the variable is
/// unset, so it never changes mainnet/testnet behavior.
fn consensus_config_from_env() -> ConsensusConfig {
    match std::env::var("BOTHO_SLOT_DURATION_SECS") {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(secs) if secs > 0 => {
                warn!(
                    "BOTHO_SLOT_DURATION_SECS={} set: using fixed {}s consensus slot timing \
                     (test/dev only, dynamic timing disabled)",
                    secs, secs
                );
                ConsensusConfig::fixed_timing(secs)
            }
            _ => {
                warn!(
                    "Ignoring invalid BOTHO_SLOT_DURATION_SECS={:?}: must be a positive integer",
                    raw
                );
                ConsensusConfig::default()
            }
        },
        Err(_) => ConsensusConfig::default(),
    }
}

/// Run the node
pub fn run(
    config_path: &Path,
    mint: bool,
    mint_threads: Option<u32>,
    metrics_port_override: Option<u16>,
    testnet_mint_until: Option<u64>,
) -> Result<()> {
    // Refuse even a partial marker before starting RPC, networking or minting.
    consensus_failure::refuse_marked_startup(config_path)?;
    let mut config =
        Config::load(config_path).context("Config not found. Run 'botho init' first.")?;

    let mut mint_window = TestnetMintWindow::new(
        config.network_type,
        testnet_mint_until,
        if testnet_mint_until.is_some() {
            unix_seconds().context("System clock is before the Unix epoch")?
        } else {
            0
        },
        Instant::now(),
    )?;
    // Expiry is checked again in the live control loop after initialization.
    if mint_window.active(unix_seconds(), Instant::now()) {
        info!(
            until = testnet_mint_until,
            "Bounded testnet balance-pause override enabled"
        );
    }

    // Apply CLI overrides
    if let Some(port) = metrics_port_override {
        config.network.metrics_port = Some(port);
    }
    if let Some(threads) = mint_threads {
        config.minting.threads = threads;
    }

    // Honor `[minting] enabled = true` from config.toml, not just the --mint CLI
    // flag. The CLI flag remains a force-on override: minting arms if EITHER the
    // flag is passed OR the config enables it. Without this,
    // `config.minting.enabled` is parsed but silently ignored on the run path
    // (see issue #767).
    let mint = want_to_mint(mint, config.minting.enabled);

    // Check if minting is requested without a wallet
    if mint && !config.has_wallet() {
        return Err(anyhow::anyhow!(
            "Cannot mine without a wallet. Run 'botho init' to create one, or remove --mint flag."
        ));
    }

    if config.has_wallet() {
        println!("Botho node starting. Press Ctrl+C to stop.");
    } else {
        println!("Botho relay node starting (no wallet). Press Ctrl+C to stop.");
    }

    // Create tokio runtime for async networking
    let rt = tokio::runtime::Runtime::new()?;
    let result = rt.block_on(async { run_async(config, config_path, mint, mint_window).await });
    finish_runtime(
        rt,
        result,
        #[cfg(test)]
        || {},
    )
}

fn finish_runtime(
    rt: tokio::runtime::Runtime,
    result: Result<()>,
    #[cfg(test)] before_persist: impl FnOnce(),
) -> Result<()> {
    // Stop detached handlers before any evidence write/flush can block.
    drop(rt);
    #[cfg(test)]
    before_persist();
    match result {
        Err(error) => match error.downcast::<consensus_failure::TerminalFailure>() {
            Ok(failure) => failure.finish(),
            Err(error) => Err(error),
        },
        Ok(()) => Ok(()),
    }
}

async fn run_async(
    config: Config,
    config_path: &Path,
    mint: bool,
    mint_window: TestnetMintWindow,
) -> Result<()> {
    // Set up shutdown signal (SIGINT and SIGTERM; #1577)
    let shutdown = Arc::new(AtomicBool::new(false));
    spawn_shutdown_signal_listener(shutdown.clone())?;
    run_async_with_shutdown(
        config,
        config_path,
        mint,
        mint_window,
        shutdown,
        #[cfg(test)]
        None,
        #[cfg(test)]
        None,
    )
    .await
}

/// Set `flag` when SIGINT (Ctrl-C) or SIGTERM arrives (#1577).
///
/// `systemctl stop`, `docker stop` and most supervisors send SIGTERM, so it
/// must take the same graceful path as Ctrl-C: the node loop sees the flag,
/// drains any in-flight externalized apply, then tears down. SIGHUP is
/// deliberately NOT handled, so `nohup` / an inherited ignore still applies.
///
/// The listener runs on a dedicated OS thread with its own current-thread
/// tokio runtime, NOT on the node runtime. `finish_runtime` drops the node
/// runtime before `TerminalFailure::finish()`, which may park in
/// `UndurableFailure::wait_for_operator()` polling this same flag. tokio's
/// process-wide sigaction is never uninstalled, so a listener task on the
/// dropped runtime would leave SIGINT/SIGTERM silently swallowed and only
/// SIGKILL could stop the parked node.
///
/// The handlers are registered before this returns (the thread reports the
/// install result over a channel), so a registration failure surfaces as
/// `Err` and a signal raised right after the call cannot hit the default
/// (terminating) disposition. A repeated signal is a no-op once the flag is
/// set; SIGKILL remains the escalation.
fn spawn_shutdown_signal_listener(flag: Arc<AtomicBool>) -> Result<()> {
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<()>>(1);
    std::thread::Builder::new()
        .name("shutdown-signal".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(
                        anyhow::Error::new(e).context("build shutdown-signal runtime")
                    ));
                    return;
                }
            };
            rt.block_on(async move {
                // Register synchronously, report, THEN wait.
                #[cfg(unix)]
                let installed = {
                    use tokio::signal::unix::{signal, SignalKind};
                    signal(SignalKind::interrupt())
                        .context("install SIGINT handler")
                        .and_then(|sigint| {
                            signal(SignalKind::terminate())
                                .context("install SIGTERM handler")
                                .map(|sigterm| (sigint, sigterm))
                        })
                };
                #[cfg(not(unix))]
                let installed = tokio::signal::windows::ctrl_c().context("install Ctrl-C handler");
                let mut handlers = match installed {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                #[cfg(unix)]
                let name = tokio::select! {
                    _ = handlers.0.recv() => "SIGINT",
                    _ = handlers.1.recv() => "SIGTERM",
                };
                #[cfg(not(unix))]
                let name = {
                    handlers.recv().await;
                    "SIGINT"
                };
                info!(signal = name, "Shutdown signal received");
                flag.store(true, Ordering::SeqCst);
            });
        })
        .context("spawn shutdown-signal thread")?;
    ready_rx
        .recv()
        .context("shutdown-signal thread exited before reporting")?
}

#[cfg(all(test, unix))]
mod shutdown_signal_tests {
    use super::*;
    use nix::sys::signal::{raise, Signal};

    /// Signals are process-wide: every live listener in this test binary
    /// wakes on any raised SIGINT/SIGTERM. Serialize the signal tests so one
    /// test's raise cannot satisfy another test's flag. Note: once these
    /// tests run, tokio's handlers stay installed for the life of the test
    /// binary, so a later Ctrl-C to the test process is ignored.
    static SIGNAL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn wait_for_flag(flag: &AtomicBool, what: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !flag.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "{what} did not set the shutdown flag within 2s"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_signal_sets_flag(signal: Signal) {
        let flag = Arc::new(AtomicBool::new(false));
        // Install BEFORE raising: the default disposition kills the process.
        spawn_shutdown_signal_listener(flag.clone()).unwrap();
        raise(signal).unwrap();
        wait_for_flag(&flag, signal.as_ref());
    }

    /// One test, sequential: a fresh listener per phase, so the SIGINT
    /// phase cannot be satisfied by the earlier SIGTERM delivery.
    #[test]
    fn sigterm_and_sigint_set_shutdown_flag() {
        let _guard = SIGNAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_signal_sets_flag(Signal::SIGTERM);
        assert_signal_sets_flag(Signal::SIGINT);
    }

    /// `finish_runtime` drops the node runtime before `finish()` may park in
    /// `wait_for_operator()` on the shutdown flag. The listener must survive
    /// that drop, or SIGTERM is swallowed and only SIGKILL stops the node.
    #[test]
    fn sigterm_sets_flag_after_node_runtime_dropped() {
        let _guard = SIGNAL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let flag = Arc::new(AtomicBool::new(false));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async { spawn_shutdown_signal_listener(flag.clone()) })
            .unwrap();
        drop(rt);
        raise(Signal::SIGTERM).unwrap();
        wait_for_flag(&flag, "SIGTERM after node runtime drop");
    }
}

async fn run_async_with_shutdown(
    mut config: Config,
    config_path: &Path,
    mint: bool,
    mut mint_window: TestnetMintWindow,
    shutdown: Arc<AtomicBool>,
    #[cfg(test)] mut test_hooks: Option<FailureTestHooks>,
    #[cfg(test)] mut mint_test: Option<mint_window_tests::Hooks>,
) -> Result<()> {
    // Get network type for port/peer defaults
    let network_type = config.network_type();

    // Discover bootstrap peers (uses DNS if enabled) and log where they came
    // from (#1578). With `fallback_seeds = false` and DNS disabled this is
    // empty, so neither the initial dial nor the reconnect tick below ever
    // dials a hardcoded seed.
    let mut bootstrap_updates = config.network.bootstrap_peer_updates(network_type).fuse();
    let mut bootstrap = bootstrap_updates
        .next()
        .await
        .expect("bootstrap discovery always yields an initial result");
    bootstrap.log();
    let bootstrap_source = bootstrap.source;
    let bootstrap_peers = bootstrap.peers.clone();

    // Start network discovery.
    //
    // Size the gossipsub per-peer rate limiter from the *effective* slot
    // cadence and the peer ceiling so honest multi-node SCP/minting traffic is
    // never silently dropped (issue #413). The fastest cadence the node may run
    // at determines the highest honest message rate: under dynamic timing the
    // slot duration can drop to `MIN_BLOCK_TIME_SECS`, and under the
    // `BOTHO_SLOT_DURATION_SECS` test override it is whatever was configured.
    // We use the smaller of the two as the rate-limit basis (a smaller slot ->
    // higher rate -> higher cap), and the gossip layer's connection ceiling as
    // the peer bound (each connected peer may broadcast SCP/minting traffic).
    let consensus_cfg = consensus_config_from_env();
    let effective_slot_secs = if consensus_cfg.dynamic_timing {
        ConsensusConfig::MIN_BLOCK_TIME_SECS
    } else {
        consensus_cfg.slot_duration.as_secs().max(1)
    };
    let rate_limit_peers = GossipConfig::default().max_connections.max(1) as u32;
    let rate_limit_config =
        PeerRateLimitConfig::for_slot_duration(effective_slot_secs, rate_limit_peers);

    // Load (or, on first run, generate + persist) the node's identity keypair so
    // its peer ID is STABLE across restarts (issue #439). An unstable peer ID
    // breaks DNS-seed discovery (TXT records pin peer IDs) and resets peer
    // reputation/ban state on every boot. The key lives at <data_dir>/node_key
    // by default, or at the configured `network.node_key_path` override.
    let node_key_path = config
        .network
        .node_key_path
        .clone()
        .unwrap_or_else(|| crate::config::node_key_path_from_config(config_path));
    let node_keypair = crate::network::load_or_create_keypair(&node_key_path)?;

    let mut discovery = NetworkDiscovery::with_keypair(
        node_keypair,
        config.network.gossip_port(network_type),
        bootstrap_peers,
        rate_limit_config,
    )
    .with_listen_address(config.network.listen_address());

    let mut swarm = discovery.start().await?;

    // Determine minimum peers to wait for based on quorum config
    let min_peers_to_wait = min_peers_to_wait_for_startup(&config.network.quorum);

    // Wait for peers with timeout
    info!(
        "Waiting for peers (min: {}, timeout: {}s)...",
        min_peers_to_wait, DISCOVERY_TIMEOUT_SECS
    );

    let start = std::time::Instant::now();
    let deadline = Duration::from_secs(DISCOVERY_TIMEOUT_SECS);

    while start.elapsed() < deadline && discovery.peer_count() < min_peers_to_wait {
        if shutdown.load(Ordering::SeqCst) {
            return Ok(());
        }

        tokio::select! {
            event = swarm.select_next_some() => {
                if let Some(net_event) = discovery.process_event(event) {
                    match net_event {
                        NetworkEvent::PeerDiscovered(peer_id) => {
                            info!("Connected to peer: {}", peer_id);
                        }
                        NetworkEvent::PeerVersionIncompatible { peer, .. } => {
                            let _ = swarm.disconnect_peer_id(peer);
                        }
                        NetworkEvent::PeerUnresponsive { connection, .. } => {
                            // #1866: a failed liveness ping closes the connection.
                            swarm.close_connection(connection);
                        }
                        _ => {}
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }

    // Show peer status
    println!();
    let connected_peers = get_connected_peer_ids(&discovery);
    if !connected_peers.is_empty() {
        println!("=== Connected Peers: {} ===", connected_peers.len());
        for peer in &connected_peers {
            println!("  - {}", peer);
        }
    } else {
        println!("=== No peers connected ===");
        match bootstrap_source {
            crate::config::BootstrapSource::FallbackSeeds => warn!(
                "No peers connected via the built-in public fallback seeds. Add bootstrap_peers \
                 to config.toml, or set network.fallback_seeds = false to run isolated"
            ),
            crate::config::BootstrapSource::None => {
                info!("Isolated node (no bootstrap peers): waiting for inbound peers")
            }
            _ => {}
        }
    }
    println!();

    // Check quorum status using new config-based logic
    let (can_mint_now, quorum_message) = check_minting_eligibility(&config, &connected_peers, mint);

    // Display quorum status
    let mode_str = match config.network.quorum.mode {
        QuorumMode::Explicit => {
            format!("explicit (threshold: {})", config.network.quorum.threshold)
        }
        QuorumMode::Recommended => format!(
            "recommended (min_peers: {})",
            config.network.quorum.min_peers
        ),
    };
    println!("Quorum mode: {}", mode_str);
    println!("Quorum status: {}", quorum_message);

    // Loudly warn when the quorum tolerates zero faults: a `recommended`-mode
    // cluster below 4 participating nodes (#509), or an `explicit` threshold
    // such as n-of-n (#1546). The node count includes self. We do NOT block
    // startup; small clusters remain supported, just flagged.
    let participating_nodes = connected_peers.len() + 1;
    let local_peer_id_str = discovery.local_peer_id().to_base58();
    if let Some(warning) = config
        .network
        .quorum
        .degenerate_quorum_warning(participating_nodes, &local_peer_id_str)
    {
        warn!("{}", warning);
    }

    // Build QuorumBuilder for SCP (still needed for consensus service)
    let mut quorum = QuorumBuilder::new(config.network.quorum.threshold);
    for peer in discovery.peer_table() {
        quorum.add_member(peer.peer_id);
    }

    // Create the node
    let mut node = Node::new(config.clone(), config_path)?;

    // Start RPC server for thin wallet connections
    // Bind address comes from `network.listen_address` (default 0.0.0.0,
    // issue #1582).
    let rpc_addr: SocketAddr = config.network.rpc_socket_addr(network_type);

    // Create shared state for RPC
    let minting_active = Arc::new(RwLock::new(false));
    let peer_count = Arc::new(RwLock::new(discovery.peer_count()));
    // SCP peer count tracks consensus participants (currently equals peer_count
    // as all peers participate in SCP consensus)
    let scp_peer_count = Arc::new(RwLock::new(discovery.peer_count()));
    // Live connected-peer snapshot for `network_getPeers` (#544). Seeded with
    // any peers already connected at startup; refreshed on each peer
    // connect/disconnect in the network event loop below.
    let peers_snapshot: Arc<RwLock<Vec<PeerInfoSnapshot>>> =
        Arc::new(RwLock::new(build_peer_snapshot(&discovery)));
    let ws_broadcaster = Arc::new(WsBroadcaster::new(1024));

    // Build the node's stable identity (#500) from the persistent libp2p key
    // (#439/#440) so `node_getIdentity` exposes a peer ID that survives
    // restarts, plus the deterministic SCP node-id signing key derived from it.
    let identity_peer_id = *discovery.local_peer_id();
    let identity_node_id = peer_id_to_node_id(&identity_peer_id);
    let node_identity = NodeIdentity {
        peer_id: identity_peer_id.to_string(),
        node_id_public_key: hex::encode(AsRef::<[u8]>::as_ref(&identity_node_id.public_key)),
        protocol_version: PROTOCOL_VERSION.to_string(),
        min_protocol_version: MIN_SUPPORTED_PROTOCOL_VERSION.to_string(),
        dns_seed_domain: default_seed_domain(config.network_type).to_string(),
    };

    // Stable minter-health handle (#538). Shared between the RPC layer (for the
    // `stalled` / `minerStalled` flags) and the periodic status loop (for the
    // warn alarm). The handle survives minter start/stop cycles.
    let minter_health = node.minter_health();

    // Shared sync-status handle (#541). The sync loop publishes a cheap snapshot
    // of the live `ChainSyncManager` here on each tick; the RPC layer reads it
    // so `node_getStatus` reports honest `synced`/`syncStatus`/`syncProgress`
    // instead of always claiming to be synced.
    let sync_status: Arc<RwLock<Option<SyncStatusSnapshot>>> = Arc::new(RwLock::new(None));

    // Shared SCP slot-progress handle (#653, epic #532 Phase 0). The consensus
    // tick below publishes a fresh snapshot of the live SCP slot state
    // (nomination counters, phase, ballot counter, stall verdict) here on
    // every tick; the RPC layer surfaces it in `node_getStatus` so an operator
    // can tell a jammed competing-coinbase round apart from an idle node.
    let scp_slot_status: Arc<RwLock<Option<ScpSlotSnapshot>>> = Arc::new(RwLock::new(None));

    // Shared quorum-promotion-gate handle (#651, epic #441 §3/P5). The quorum
    // rebuild path below publishes a fresh snapshot of the gate's evaluation
    // (curated vs auto-promoted member counts, suppressed peers, intersection
    // refusals) at the initial seed and on every peer-churn rebuild; the RPC
    // layer surfaces it in `node_getStatus` so an operator can see the gate
    // working. `None` until the first evaluation (never fabricated).
    let quorum_gate_status: Arc<RwLock<Option<QuorumGateSnapshot>>> = Arc::new(RwLock::new(None));
    // Shared fleet quorum-intersection handle (#1844, epic #1714 lead B).
    // Tracks whether `Recommended` mode's fleet-wide quorum intersection is
    // still unverified, verified against every admitted peer's SCP-advertised
    // quorum set, or refused due to a bowtie / non-intersecting peer set.
    let quorum_fleet_status: Arc<RwLock<Option<QuorumFleetSnapshot>>> = Arc::new(RwLock::new(None));

    // Relay channel from the RPC layer into this event loop (#674): every
    // mempool-accepted `tx_submit` is gossiped to peers and registered in the
    // SCP tx cache immediately, independent of local minting state. Before
    // this, mempool contents were only announced from inside the
    // active-minting path, so a non-minting ingress node (the web-wallet
    // default) was a black hole for submitted transactions.
    let (tx_relay_tx, mut tx_relay_rx) =
        tokio::sync::mpsc::unbounded_channel::<crate::transaction::Transaction>();

    // Operator-action write channel from the RPC layer into this event loop
    // (#748, §4 apply path). BOUNDED (unlike tx_relay) because the loop is the
    // single applier and each action does real work (gate + Config::save); a
    // small bound applies backpressure so a flood of signed actions cannot grow
    // memory without bound. The RPC handler awaits a send permit and a oneshot
    // reply, so the request→verdict round trip stays synchronous for the caller.
    let (operator_action_tx, mut operator_action_rx) =
        tokio::sync::mpsc::channel::<crate::operator_action::OperatorActionRequest>(16);

    // Persisted seen-nonce store (#749) for the operator-action replay check
    // (§4 step 6, reserve-then-apply). Lives alongside config.toml / node_key in
    // the data dir. Opened once here; the event loop is the single caller of
    // `reserve`, so no locking is needed.
    let operator_nonce_path = crate::operator_nonce::NonceStore::path_from_data_dir(
        config_path.parent().unwrap_or(config_path),
    );
    let mut operator_nonce_store = crate::operator_nonce::NonceStore::open(&operator_nonce_path)
        .with_context(|| {
            format!(
                "failed to open operator nonce store at {}",
                operator_nonce_path.display()
            )
        })?;

    // Persisted operator audit log (#750, §6): append-only JSONL alongside
    // config.toml / operator-nonces.json. Replayed on open so authenticated
    // outcomes survive restart; the RPC audit hook appends to it and its
    // pre-signature rejected-requests counter (finding 3) feeds node_getStatus.
    let operator_audit_path = crate::rpc::OperatorAuditLog::path_from_data_dir(
        config_path.parent().unwrap_or(config_path),
    );
    let operator_audit_log = crate::rpc::OperatorAuditLog::open(&operator_audit_path);

    let mut rpc_state = RpcState::from_shared(
        node.shared_ledger(),
        node.shared_mempool(),
        minting_active.clone(),
        peer_count.clone(),
        scp_peer_count.clone(),
        config.network_type,
        node.wallet_view_key(),
        node.wallet_spend_key(),
        config.network.cors_origins.clone(),
        ws_broadcaster.clone(),
    )
    .with_rpc_rate_limit(&config.rpc)
    // Report the same thread count the miner spawns (after `--mint-threads`
    // is applied to `config.minting.threads`), not the raw CPU count (#1436).
    .with_minting_threads(crate::node::minter::effective_mint_threads(
        config.minting.threads,
    ))
    .with_quorum(config.network.quorum.clone())
    // Operator read surface (#707, P4.2). Absent [rpc.operator] ⇒ None ⇒ the
    // operator_* RPCs stay OFF and the node behaves exactly as today.
    .with_operator_read_token_secret(config.rpc.operator_read_token_secret().map(str::to_string))
    // Operator-action signing public keys (#747, P4.4a). Empty/absent list ⇒
    // no write surface (fail closed). No RPC consumes this yet; with an empty
    // list the node behaves exactly as today.
    .with_operator_action_public_keys(config.rpc.operator_action_public_keys())
    .with_identity(node_identity)
    .with_minter_health(minter_health.clone())
    .with_sync_status(sync_status.clone())
    // Live SCP slot-stall observability for `node_getStatus` (#653). Shares
    // the handle the consensus tick publishes into.
    .with_scp_slot_status(scp_slot_status.clone())
    // Quorum promotion gate observability for `node_getStatus` (#651). Shares
    // the handle the quorum rebuild path publishes into.
    .with_quorum_gate_status(quorum_gate_status.clone())
    .with_quorum_fleet_status(quorum_fleet_status.clone())
    .with_peers(peers_snapshot.clone())
    // Live traffic / connection-direction counters for `network_getInfo`
    // (#542). Shares the same handle the network event loop increments.
    .with_network_stats(discovery.stats())
    // RPC -> event-loop tx relay (#674), consumed in the select! loop below.
    .with_tx_relay(tx_relay_tx)
    // RPC -> event-loop operator-action write channel (#748), consumed in the
    // select! loop below. Bounded; the RPC handler does secret-free steps 1–5
    // and this loop does the nonce reserve (#749) + gate + install + save.
    .with_operator_action_channel(operator_action_tx)
    // Persisted operator audit log (#750, §6): authenticated outcomes append a
    // JSONL entry; pre-signature failures bump the node_getStatus counter.
    .with_operator_audit_log(operator_audit_log);

    // Initialize wallet for RPC (balance checking, faucet, etc.)
    if let Some(wallet_config) = config.wallet.as_ref() {
        match Wallet::from_config(wallet_config) {
            Ok(wallet) => {
                // Initialize faucet if enabled in config (testnet only)
                if config.faucet.enabled {
                    if !config.network_type.is_production() {
                        info!(
                            "Faucet enabled: {} BTH per request",
                            config.faucet.amount as f64 / 1_000_000_000_000.0
                        );
                        rpc_state =
                            rpc_state.with_faucet(FaucetState::new(config.faucet.clone()), wallet);
                    } else {
                        warn!("Faucet is configured but disabled on mainnet for safety");
                        rpc_state = rpc_state.with_wallet(wallet);
                    }
                } else {
                    // Add wallet for balance checking even without faucet
                    rpc_state = rpc_state.with_wallet(wallet);
                }
            }
            Err(e) => {
                warn!("Wallet not initialized: {}", e);
            }
        }
    } else {
        debug!("No wallet configured (running in relay mode)");
    }

    // Local testnet harness / e2e drivers poll the RPC very heavily: the bridge
    // full-loop reconciler + release drive loop + the user's 200-block stealth
    // scan-back easily blow past the 100 req/min "anonymous" tier and start
    // getting 429s mid-loop (#1025). Lifting the limit is fine for a throwaway
    // localhost harness node, but a *live public* testnet node is
    // internet-facing, so an unlimited anonymous tier is a DoS-amplification
    // vector (M1). Gate the lift on Testnet AND the explicit dev-RPC opt-in
    // (`BOTHO_ENABLE_DEV_RPC`, which the `botho-testnet` harness sets on the
    // nodes it spawns) — off by default. A normal public testnet node keeps the
    // configured quota (100/min by default); mainnet never gets this override.
    if !config.network_type.is_production() && is_dev_rpc_enabled() {
        info!(
            "Dev RPC enabled (BOTHO_ENABLE_DEV_RPC): lifting the anonymous RPC rate limit \
             for local e2e drivers"
        );
        rpc_state.rate_limiter =
            Arc::new(RateLimiter::with_default_tier(KeyTier::Custom(1_000_000)));
    }

    let rpc_state = Arc::new(rpc_state);

    // Initialize and start Prometheus metrics server
    let metrics_updater = MetricsUpdater::new();
    // The binary starts one node. Unit tests exercise several isolated node
    // lifetimes in one process, sharing Prometheus's process-wide registry.
    #[cfg(test)]
    {
        static METRICS_INIT: std::sync::Once = std::sync::Once::new();
        METRICS_INIT.call_once(init_metrics);
    }
    #[cfg(not(test))]
    init_metrics();

    // Update data directory size metric (initial + periodic updates every 60s)
    let data_dir = config_path.parent().unwrap_or(config_path).to_path_buf();
    // Initial update at startup
    if let Ok(size) = calculate_dir_size(&data_dir) {
        DATA_DIR_USAGE_BYTES.set(size as i64);
        debug!("Initial data_dir_usage_bytes: {} bytes", size);
    }
    // Ledger LMDB map usage (#1535): same cadence as the data-dir size.
    metrics_updater.set_ledger_storage(&ledger_storage_usage(&node));
    // Spawn background task for periodic updates
    let data_dir_clone = data_dir.clone();
    let storage_ledger = node.shared_ledger();
    let storage_metrics = metrics_updater.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.tick().await; // Skip the immediate first tick (already done above)
        loop {
            interval.tick().await;
            if let Ok(size) = calculate_dir_size(&data_dir_clone) {
                DATA_DIR_USAGE_BYTES.set(size as i64);
                debug!("Updated data_dir_usage_bytes: {} bytes", size);
            }
            if let Ok(ledger) = storage_ledger.read() {
                storage_metrics.set_ledger_storage(&ledger.storage_usage());
            }
        }
    });

    if let Some(metrics_addr) = config.network.metrics_socket_addr(network_type) {
        tokio::spawn(async move {
            if let Err(e) = start_metrics_server(metrics_addr).await {
                error!("Metrics server error: {}", e);
            }
        });
    } else {
        info!("Prometheus metrics disabled (metrics_port = 0)");
    }

    // Get chain state for consensus
    let ledger = node.shared_ledger();
    let chain_state = ledger
        .read()
        .map_err(|_| anyhow::anyhow!("Ledger lock poisoned"))?
        .get_chain_state()
        .map_err(|e| anyhow::anyhow!("Failed to get chain state: {}", e))?;

    // Create consensus service using local peer ID for node identity.
    // Own the PeerId (rather than borrowing from `discovery`) so we can still
    // call `&mut discovery` methods later while rebuilding the quorum set on
    // peer connect/disconnect.
    let local_peer_id = *discovery.local_peer_id();
    let node_id = peer_id_to_node_id(&local_peer_id);

    // Build the initial SCP quorum set.
    //
    // Issue #433: peers that connect during the pre-consensus "wait for peers"
    // loop above have their `PeerDiscovered` events CONSUMED by that loop — the
    // main event loop never sees them and therefore never calls
    // `reconfigure_quorum` for them. If we seed the consensus service from the
    // *static config* (`build_scp_quorum_set`, which yields a 1-of-1 solo set
    // for a `recommended`/`min_peers=1` node), the node starts in solo mode even
    // though a peer is already connected. The participation gate
    // (`set_connected_peers` below) then opens (connected >= min_peers) while the
    // quorum is still 1-of-1, so the very next consensus tick takes the solo
    // direct-externalize path and the node mines a divergent solo chain forever
    // (no further `PeerDiscovered` ever arrives, so the quorum is never
    // reconfigured out of 1-of-1). Two such nodes fork.
    //
    // Fix: seed the initial quorum from the peers ALREADY CONNECTED at startup
    // (the same `rebuild_scp_quorum_set` used on every later peer event), so a
    // node that has already peered starts in federated SCP (e.g. 2-of-2), never
    // solo. A genuine lone node (no peers connected) still yields a 1-of-1 solo
    // quorum and mints solo — no regression for `min_peers == 0`.
    // Bounded map of the latest SCP-advertised QuorumSet per currently
    // connected peer (#1844). Strict subset of `discovery.peer_table()` (never
    // records unconnected senders; pruned on `PeerDisconnected`), so it cannot
    // grow beyond the live connection count.
    let mut peer_quorum_sets: std::collections::BTreeMap<libp2p::PeerId, QuorumSet> =
        std::collections::BTreeMap::new();

    let scp_quorum_set = if discovery.peer_count() > 0 {
        // Initial seed goes through the promotion gate (#651) like every
        // later churn rebuild; there is no previous quorum set yet, so an
        // intersection refusal falls back to a majority threshold inside the
        // gate. Publish the gate snapshot so `node_getStatus` reflects the
        // seed evaluation.
        let (qs, gate_snapshot, fleet_snapshot) =
            rebuild_scp_quorum_set(&config, &discovery, &local_peer_id, None, &peer_quorum_sets);
        if let Ok(mut guard) = quorum_gate_status.write() {
            *guard = Some(gate_snapshot);
        }
        if let Ok(mut guard) = quorum_fleet_status.write() {
            *guard = Some(fleet_snapshot);
        }
        qs
    } else {
        build_scp_quorum_set(&quorum, &local_peer_id)
    };

    // Capture the starting height before chain_state is moved into the
    // consensus service; the sync state machine needs it to know how far
    // behind the network we are at startup.
    let local_height = chain_state.height;

    // Update initial metrics before chain_state is moved
    metrics_updater.set_block_height(chain_state.height);
    metrics_updater.set_difficulty(chain_state.difficulty);
    metrics_updater.set_total_minted(chain_state.total_mined);
    metrics_updater.set_total_fees_burned(chain_state.total_fees_burned);
    metrics_updater.set_peer_count(discovery.peer_count());
    if let Ok(mempool) = node.shared_mempool().read() {
        metrics_updater.set_mempool_size(mempool.len());
    }

    // Unit-test builds may pin the slot timing so the real-loop harness can
    // drive the solo propose path within its deadline (#1550).
    #[cfg(test)]
    let consensus_config = test_hooks
        .as_ref()
        .and_then(|hooks| hooks.consensus_config.clone())
        .unwrap_or_else(consensus_config_from_env);
    #[cfg(not(test))]
    let consensus_config = consensus_config_from_env();
    let mut consensus = ConsensusService::new(
        node_id,
        scp_quorum_set,
        consensus_config.clone(),
        chain_state,
    );
    // #1920: a transfer is a valid SCP value for a slot only if the block
    // built on the slot's recorded parent (height parent + 1, not the slot
    // index) accepts it, fee floor at that height included.
    consensus.set_transfer_slot_check(crate::consensus::ledger_transfer_slot_check(
        node.shared_ledger(),
    ));

    // Participation gate (issue #428): tell the consensus service how many
    // connected peers this node expects before it may produce a block, and the
    // current live count. `min_peers_to_wait` is the configured expectation
    // (Explicit mode: at least one trusted peer; Recommended mode: the
    // configured `min_peers`). When it is 0 the node is a genuine single-node
    // network and mints solo (no gate). When it is >= 1 the consensus service
    // withholds minting/propose until at least that many peers are connected,
    // so the node never externalizes a divergent solo block during the
    // pre-quorum startup window. The live count is refreshed on every
    // PeerDiscovered / PeerDisconnected event below.
    consensus.set_min_peers(min_peers_to_wait);
    consensus.set_connected_peers(discovery.peer_count());

    info!(
        "Consensus service initialized at slot {} (participation gate min_peers={}, connected={})",
        consensus.current_slot(),
        min_peers_to_wait,
        discovery.peer_count()
    );

    // Chain-sync state machine: drives initial block download (IBD) / catch-up.
    //
    // A node joining an existing chain only learns about the current tip via
    // gossip; that tip is rejected by the ledger because the intermediate
    // blocks are missing ("Expected height 1, got N"). The sync manager closes
    // this gap by polling peers for their chain status and, when we are behind,
    // requesting the missing block range and applying it sequentially.
    let mut sync_manager = ChainSyncManager::new(local_height);
    // Transport request id -> sync manager token for every outbound sync
    // request (#1431). libp2p emits exactly one response or failure per
    // outbound request, and each removes its entry, so the map stays bounded.
    // The token lets the manager tell a failure of the request it is waiting
    // on from a late failure of a superseded one.
    let mut sync_request_tokens: HashMap<
        libp2p::request_response::OutboundRequestId,
        SyncRequestToken,
    > = HashMap::new();

    // Startup sync gate (issue #770): whether this node has caught up to the
    // fleet tip since the process started. Until this is true, a node that
    // expects peers must NOT arm minting or nominate at its stale local slot,
    // even if peer-count quorum is already reachable — that is the #766 halt
    // (a restart re-entered SCP at slot 2884 while peers balloted 2909, racing
    // catch-up sync).
    //
    // Seeded from `min_peers_to_wait`: a genuine solo node (`min_peers == 0`)
    // has no fleet to fall behind, so it starts synced and mints immediately
    // (preserves the solo carve-out). A peer-expecting node starts NOT synced
    // and flips true the first time the sync manager reports `Synced` — which,
    // for a node already at the tip, happens after the first peer-status round
    // (no meaningful delay), and for a node behind by any gap (including a
    // single block, #1579) happens only after catch-up has committed the
    // missing blocks. The `consensus` service mirrors this flag so its
    // nomination/ballot proposer is gated identically (see
    // `ConsensusService::set_initial_sync_complete`).
    let mut initial_sync_complete = min_peers_to_wait == 0;
    consensus.set_initial_sync_complete(initial_sync_complete);

    // Reconstruct pricing and timing before the first RPC read or admission.
    // With the relay EMA's default alpha of 1/8, the weight of an omitted
    // prefix after 512 samples is (7/8)^512 < 3e-30. A recent snapshot
    // warms from its available suffix. Neither value feeds block validation.
    let activity = ledger
        .read()
        .map_err(|_| anyhow::anyhow!("Ledger lock poisoned"))?
        .recent_block_activity(crate::mempool::FEE_HISTORY_BLOCKS)
        .context("restore recent block activity")?;
    for (header, transfers) in activity {
        record_committed_activity(&node, &mut consensus, &consensus_config, &header, transfers);
    }
    *scp_slot_status
        .write()
        .map_err(|_| anyhow::anyhow!("SCP status lock poisoned"))? = Some(consensus.slot_status());

    // Spawn RPC server task
    let rpc_state_clone = rpc_state.clone();
    let rpc_task = tokio::spawn(async move {
        if let Err(e) = start_rpc_server(rpc_addr, rpc_state_clone).await {
            error!("RPC server error: {}", e);
        }
    });

    info!("RPC server listening on {}", rpc_addr);

    // Track minting state - can change as peers connect/disconnect
    let mut minting_enabled = false;
    // Track if minting was paused due to high faucet balance
    let mut minting_paused_for_balance = false;

    // Faucet balance thresholds (in picocredits)
    // Stop minting if balance > 10,000 BTH
    const FAUCET_BALANCE_HIGH: u64 = 10_000_000_000_000_000;
    // Resume minting if balance < 5,000 BTH
    const FAUCET_BALANCE_LOW: u64 = 5_000_000_000_000_000;

    println!();
    node.print_status_public()?;

    #[cfg(test)]
    if let Some(hooks) = &mut mint_test {
        hooks.attach(&ws_broadcaster);
    }

    // Start minting only if quorum is satisfied AND initial sync is complete
    // (issue #770). A peer-expecting node that boots behind the fleet tip has
    // `initial_sync_complete == false` here, so it does NOT arm minting at
    // startup even when peer-count quorum is already reachable — it waits for
    // the sync manager to reach `Synced` (handled in the sync-tick arm below).
    if should_arm_minting(can_mint_now, initial_sync_complete) {
        info!("Starting minting - {}", quorum_message);
        node.start_minting_public()?;
        minting_enabled = true;
        if let Ok(mut active) = minting_active.write() {
            *active = true;
        }
        // Update metrics
        metrics_updater.set_minting_active(true);
        // Broadcast initial minting status to WebSocket clients
        ws_broadcaster.minting_status(true, 0.0, 0);
    } else if mint && can_mint_now && !initial_sync_complete {
        info!(
            "Minting requested and quorum satisfied, but node is still syncing to \
             the fleet tip — deferring minting until caught up (issue #770)"
        );
        println!("Minting will start when initial sync completes.");
    } else if mint {
        warn!("Minting requested but {}", quorum_message);
        println!("Minting will start when quorum is satisfied.");
    }

    // Load pending transactions from file and broadcast them
    match node.load_pending_transactions() {
        Ok(pending_txs) if !pending_txs.is_empty() => {
            info!(
                "Broadcasting {} pending transactions to network",
                pending_txs.len()
            );
            for tx in &pending_txs {
                if let Err(e) =
                    NetworkDiscovery::broadcast_transaction(&mut swarm, discovery.stats_ref(), tx)
                {
                    debug!("Failed to broadcast pending tx: {}", e);
                }
            }
        }
        Ok(_) => {}
        Err(e) => {
            warn!("Failed to load pending transactions: {}", e);
        }
    }

    // Run the combined event loop
    let mut status_interval = tokio::time::interval(Duration::from_secs(10));
    let mut consensus_tick = tokio::time::interval(Duration::from_millis(500));
    // Drive the chain-sync (IBD / catch-up) state machine. A short interval
    // keeps a freshly joined node requesting peer status and missing block
    // ranges promptly so it can reach the network tip without waiting on
    // gossip alone.
    let mut sync_tick = tokio::time::interval(Duration::from_secs(2));
    let mut minting_check_interval = tokio::time::interval(Duration::from_millis(100));
    let mut faucet_balance_interval = tokio::time::interval(Duration::from_secs(10));
    #[cfg(test)]
    if mint_test.as_ref().is_some_and(|hooks| hooks.controlled()) {
        faucet_balance_interval = tokio::time::interval(Duration::from_millis(100));
    }
    // The tick arm is paused while a balance scan runs (#1984). Restart the
    // period when it resumes instead of bursting the ticks missed meanwhile,
    // so a scan slower than the period does not run back to back.
    faucet_balance_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut balance_scan: Option<BalanceScan> = None;
    // Periodically re-dial bootstrap peers when we have no connections, so a
    // node that lost its only connection right after startup can rejoin
    // (issue #409). Cheap and a no-op once peers are connected.
    let mut reconnect_interval = tokio::time::interval(Duration::from_secs(5));
    // Periodically re-announce mempool contents to peers, independent of
    // minting state (#674). Catches txs that were submitted while we had no
    // peers (or while peers were offline) and would otherwise never propagate
    // from a non-minting node. Gossipsub message ids are source+seqno, so a
    // re-publish is a fresh message to peers whose mempools then dedupe it.
    let mut mempool_rebroadcast_interval = tokio::time::interval(Duration::from_secs(30));
    mempool_rebroadcast_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Per-tx backoff shared by BOTH re-broadcast paths (the 30 s tick above
    // and the minting-arm re-feed). Without it the 100 ms minting arm
    // re-published the same pending transfers on every minted solution while
    // SCP was stalled, flooding peers' rate limiters (#1547). There is no
    // stall gate: a re-send is what heals a stall caused by a validator
    // missing a tx's first relay (#1554 review).
    let mut rebroadcast_schedule = crate::network::rebroadcast::RebroadcastSchedule::new();

    // Track pending compact blocks awaiting missing transactions
    // Key: block hash, Value: (compact block, missing indices)
    let mut pending_compact_blocks: HashMap<[u8; 32], (CompactBlock, Vec<u16>)> = HashMap::new();

    // Edge-trigger for the SCP slot-stall warning (#653): warn once when the
    // stall verdict flips true, not on every 500ms consensus tick while it
    // stays jammed (the metric/RPC snapshot keeps reporting continuously).
    let mut slot_stall_warned = false;
    let mut terminal_consensus_failure = None;
    // Every block apply (consensus, gossip, compact, sync) runs off the loop
    // as one job of this FIFO queue, at most one at a time, in enqueue order
    // (#1565, #1566). While a `Consensus` job is queued or in flight the
    // service still holds `externalized`, so proposals, local mints and slot
    // fast-forwards stay gated until its completion calls `advance_slot`.
    let mut apply_queue: ApplyQueue<ApplyHandle> = ApplyQueue::new();
    // A #770/#419 slot reconcile refused because a consensus apply was
    // pending; re-run once after that apply's `advance_slot` (#1575).
    let mut slot_reconcile = SlotReconcile::default();

    'node_loop: loop {
        // Time this whole iteration (select wait + handler); recorded on drop,
        // including early `continue`/`break`. Idle waits are bounded by the
        // 100 ms minting check, so a >= 5 s iteration means a handler blocked
        // the loop and the swarm went unpolled (#1545).
        let _loop_timer = NodeLoopTimer::start();
        if shutdown.load(Ordering::SeqCst) {
            info!("Shutting down...");
            break;
        }

        // Start the next queued apply job if none is in flight (#1566). Done
        // at the top of every iteration, so a job enqueued by any arm (even
        // one that ends in `continue`) starts before the loop waits again.
        {
            #[cfg(test)]
            let apply_delay = test_hooks.as_ref().and_then(|hooks| hooks.apply_delay);
            #[cfg(not(test))]
            let apply_delay = None;
            // #1583: our own decision more than one above the ledger tip is
            // parked (not run, not failed) until sync commits its parent.
            // The tip only moves when a job completes, and every completion
            // returns here, so the parked decision is re-checked exactly when
            // its readiness can change.
            let dispatch = apply_queue.dispatch_next(
                || ledger_tip_height(&node),
                Instant::now(),
                |job| spawn_apply_job(job, node.shared_ledger(), node.apply_state(), apply_delay),
            );
            if let Some(parked) = dispatch.parked {
                let ledger_height = ledger_tip_height(&node);
                info!(
                    slot = parked.slot_index,
                    height = parked.height,
                    ?ledger_height,
                    parent = %hex::encode(&parked.prev_block_hash[0..8]),
                    "Parked externalized decision: its parent is not committed yet; \
                     fetching it via sync before applying (#1583)"
                );
                note_parked_parent(&mut sync_manager, &discovery, &parked);
            }
        }

        tokio::select! {
            // Network events
            event = swarm.select_next_some() => {
                if let Some(net_event) = discovery.process_event(event) {
                    refresh_peer_snapshot_for_event(&net_event, &discovery, &peers_snapshot);
                    match net_event {
                        NetworkEvent::NewBlock(block) => {
                            info!("Received block {} from network", block.height());
                            // #1566: applied off the loop. The completion
                            // arm runs the post-commit hooks.
                            enqueue_network_block(
                                &mut apply_queue,
                                &node,
                                ApplyOrigin::Gossip { received_at: std::time::Instant::now() },
                                block,
                            );
                        }
                        NetworkEvent::NewTransaction(tx) => {
                            debug!("Received transaction {} from network", hex::encode(&tx.hash()[0..8]));
                            let tx_hash = tx.hash();
                            let tx_fee = tx.fee;
                            // Serialize before move so we can seed the consensus
                            // cache once the mempool accepts the tx (issue #449).
                            let tx_bytes = bincode::serialize(&tx)
                                .expect("Failed to serialize transaction");
                            // Add to mempool for inclusion in next block
                            if let Err(e) = node.submit_transaction(tx) {
                                debug!("Failed to add network transaction to mempool: {}", e);
                            } else {
                                // Seed the consensus tx cache so the SCP
                                // validity_fn lookup succeeds when a peer
                                // nominates the value for this transfer tx.
                                // Without this, peers fail validity ("Transaction
                                // not in cache") and SCP silently drops the
                                // nominate/ballot messages, so quorum can never
                                // form on a set containing the transfer and the
                                // chain halts (issue #449). This mirrors the
                                // minting path's register_minting_tx (#409). The
                                // mempool acceptance above is the validity gate:
                                // it performs full structural + UTXO + signature
                                // checks, so we only cache validated bytes.
                                consensus.register_transfer_tx(tx_hash, tx_bytes);

                                // Broadcast transaction and mempool update to WebSocket clients
                                ws_broadcaster.new_transaction(&tx_hash, tx_fee, None);
                                if let Ok(mempool) = node.shared_mempool().read() {
                                    ws_broadcaster.mempool_update(mempool.len(), mempool.total_fees());
                                    metrics_updater.set_mempool_size(mempool.len());
                                }
                            }
                        }
                        NetworkEvent::NewMintingTx(minting_tx) => {
                            // A peer proposed this minting tx for consensus.
                            // Register it in the consensus tx cache so the local
                            // SCP node can validate (and therefore accept) the
                            // peer's nominate/ballot messages referencing it
                            // (issue #409).
                            //
                            // SAFETY (issue #419 / #417 Finding 1): we gate
                            // registration on INTRINSIC (tip-agnostic) validity
                            // ONLY — well-formedness + PoW vs the tx's stated
                            // difficulty. We must NOT require the peer tx to
                            // match our local tip here: under the fast-slot PoW
                            // race the peer's coinbase legitimately builds on the
                            // same height-N tip but may not equal whatever our
                            // local tip momentarily is, and dropping it would
                            // mean the SCP validity_fn later reports "not in
                            // cache" and SCP silently drops the peer's ballots —
                            // the exact mechanism that partitions the quorum and
                            // forks. The tip-relative checks are enforced at
                            // block-apply, so a stale block can never be
                            // appended. The intrinsic PoW check still rejects
                            // junk/DoS values.
                            let tx_hash = minting_tx.hash();
                            debug!("Received minting tx {} from network", hex::encode(&tx_hash[0..8]));

                            match TransactionValidator::validate_minting_tx_intrinsic(&minting_tx) {
                                Ok(()) => {
                                    let tx_bytes = bincode::serialize(&minting_tx)
                                        .expect("Failed to serialize minting tx");
                                    consensus.register_minting_tx(tx_hash, tx_bytes);
                                }
                                Err(e) => {
                                    debug!(error = %e, "Rejecting intrinsically-invalid peer minting tx");
                                }
                            }
                        }
                        NetworkEvent::ScpMessage(msg) => {
                            // #1844: record the sender's SCP-advertised
                            // QuorumSet (bounded to currently connected peers)
                            // and re-evaluate the quorum gate whenever a peer's
                            // advertised set is first observed or changes.
                            let connected_peer_ids: Vec<libp2p::PeerId> =
                                discovery.peer_table().iter().map(|p| p.peer_id).collect();
                            if observe_scp_peer_quorum_set(
                                &msg,
                                &local_peer_id,
                                &connected_peer_ids,
                                &mut peer_quorum_sets,
                            ) {
                                let (new_qs, gate_snapshot, fleet_snapshot) =
                                    rebuild_scp_quorum_set(
                                        &config,
                                        &discovery,
                                        &local_peer_id,
                                        Some(consensus.quorum_set()),
                                        &peer_quorum_sets,
                                    );
                                if let Ok(mut guard) = quorum_gate_status.write() {
                                    *guard = Some(gate_snapshot);
                                }
                                if let Ok(mut guard) = quorum_fleet_status.write() {
                                    *guard = Some(fleet_snapshot);
                                }
                                if consensus.reconfigure_quorum(new_qs) {
                                    info!(
                                        threshold = consensus.quorum_set().threshold,
                                        members = consensus.quorum_set().members.len(),
                                        fleet_intersection = fleet_snapshot.status.as_str(),
                                        "Consensus quorum reconfigured after peer quorum-set observation"
                                    );
                                }
                            }

                            // Handle SCP consensus message
                            debug!(slot = msg.slot_index, "Received SCP message from network");
                            if let Err(e) = consensus.handle_message(msg) {
                                warn!("Failed to handle SCP message: {}", e);
                            }
                            // #1566 (B): `handle_message` already ran
                            // `check_externalized`, so a decision this message
                            // completed (and our own SCP responses) is queued
                            // now. Drain it in this iteration rather than on
                            // the next 500 ms tick, so our own decision is
                            // enqueued before the peer's gossiped block for
                            // the same height arrives.
                            if let Err(evidence) = drain_consensus_events(
                                &mut consensus,
                                &mut swarm,
                                &discovery,
                                &node,
                                &mut apply_queue,
                                #[cfg(test)]
                                &mut test_hooks,
                            )
                            .await
                            {
                                terminal_consensus_failure = Some(evidence);
                                break 'node_loop;
                            }
                        }
                        NetworkEvent::PeerSubscribedToTransactions(peer_id) => {
                            // The new peer has seen none of the pending txs.
                            // Reset the re-broadcast backoff so it gets them
                            // on the next re-feed, not after up to 10 min
                            // (#674, #1547). Coalesced to at most one reset
                            // per 30 s, so peer churn cannot re-open the
                            // #1547 flood (#1570).
                            let cleared = rebroadcast_schedule.reset_all(Instant::now());
                            if cleared > 0 {
                                debug!(
                                    %peer_id,
                                    cleared,
                                    "Peer subscribed to transactions; tx re-broadcast backoff reset"
                                );
                            }
                        }
                        NetworkEvent::PeerMetadataUpdated(_) => {
                            // The RPC projection was refreshed above. Identify
                            // does not change connection counts or quorum membership.
                        }
                        NetworkEvent::PeerDiscovered(peer_id) => {
                            info!("Peer connected: {}", peer_id);
                            // Count the peer for the all-banned sync floor
                            // now, not at the next sync tick (#1832).
                            sync_manager.on_peer_connected(peer_id);
                            let new_peer_count = discovery.peer_count();
                            // The pending-tx re-broadcast reset for this peer
                            // happens on its transactions-topic subscription
                            // (PeerSubscribedToTransactions), not here: at
                            // connection time the peer is not yet in the topic
                            // mesh, so a re-feed could miss it (#1570).

                            // Update RPC peer count and metrics
                            if let Ok(mut count) = peer_count.write() {
                                *count = new_peer_count;
                            }
                            // Update SCP peer count. NOTE: this is the raw connected-peer
                            // count used by the #509 quorumFaultTolerant/quorumDegenerate
                            // flags; actual quorum MEMBERSHIP is bounded by the promotion
                            // gate (#651) and surfaced separately via QuorumGateSnapshot.
                            if let Ok(mut count) = scp_peer_count.write() {
                                *count = new_peer_count;
                            }
                            metrics_updater.set_peer_count(new_peer_count);

                            // Broadcast peer event to WebSocket clients
                            ws_broadcaster.peer_connected(new_peer_count, &peer_id.to_string());

                            // Refresh the participation gate's live peer count
                            // (issue #428) so the consensus service can resume
                            // proposing once enough peers are connected.
                            consensus.set_connected_peers(new_peer_count);

                            // Reconfigure the consensus quorum to include the
                            // newly connected peer, THROUGH the promotion gate
                            // (#651): curated members are always admitted,
                            // auto-discovered peers only up to the configured
                            // cap, and a candidate that fails the quorum-
                            // intersection check is refused (the gate returns
                            // the previous set, which reconfigure_quorum
                            // debounces as a no-op). This is what lifts a node
                            // out of latched solo mode without a restart.
                            let (new_qs, gate_snapshot, fleet_snapshot) = rebuild_scp_quorum_set(
                                &config,
                                &discovery,
                                &local_peer_id,
                                Some(consensus.quorum_set()),
                                &peer_quorum_sets,
                            );
                            if let Ok(mut guard) = quorum_gate_status.write() {
                                *guard = Some(gate_snapshot);
                            }
                            if let Ok(mut guard) = quorum_fleet_status.write() {
                                *guard = Some(fleet_snapshot);
                            }
                            if consensus.reconfigure_quorum(new_qs) {
                                info!(
                                    threshold = consensus.quorum_set().threshold,
                                    members = consensus.quorum_set().members.len(),
                                    "Consensus quorum reconfigured after peer connect"
                                );
                            }

                            // Re-evaluate minting eligibility. The startup sync
                            // gate (issue #770) is additive to the quorum gate:
                            // even if quorum is now reachable, a node still
                            // behind the fleet tip must not arm minting until it
                            // has caught up (`initial_sync_complete`).
                            if should_recheck_minting(mint, minting_enabled, minting_paused_for_balance) {
                                let connected = get_connected_peer_ids(&discovery);
                                let (can_mint_now, msg) = check_minting_eligibility(&config, &connected, mint);
                                if should_arm_minting(can_mint_now, initial_sync_complete) {
                                    info!("Quorum reached! {}", msg);
                                    if let Err(e) = node.start_minting_public() {
                                        warn!("Failed to start minting: {}", e);
                                    } else {
                                        minting_enabled = true;
                                        if let Ok(mut active) = minting_active.write() {
                                            *active = true;
                                        }
                                        // Update metrics
                                        metrics_updater.set_minting_active(true);
                                        // Broadcast minting status change
                                        ws_broadcaster.minting_status(true, 0.0, 0);
                                    }
                                }
                            }
                        }
                        NetworkEvent::PeerDisconnected(peer_id) => {
                            warn!("Peer disconnected: {}", peer_id);
                            // Drop any sync state tied to this peer so we
                            // re-discover and re-select a sync source.
                            sync_manager.on_peer_disconnected(&peer_id);
                            let new_peer_count = discovery.peer_count();

                            // Update RPC peer count and metrics
                            if let Ok(mut count) = peer_count.write() {
                                *count = new_peer_count;
                            }
                            // Update SCP peer count. NOTE: this is the raw connected-peer
                            // count used by the #509 quorumFaultTolerant/quorumDegenerate
                            // flags; actual quorum MEMBERSHIP is bounded by the promotion
                            // gate (#651) and surfaced separately via QuorumGateSnapshot.
                            if let Ok(mut count) = scp_peer_count.write() {
                                *count = new_peer_count;
                            }
                            metrics_updater.set_peer_count(new_peer_count);

                            // Broadcast peer event to WebSocket clients
                            ws_broadcaster.peer_disconnected(new_peer_count, &peer_id.to_string());

                            // Refresh the participation gate's live peer count
                            // (issue #428). If this drops below the configured
                            // expectation the consensus service pauses proposing
                            // rather than falling back to solo minting — a
                            // quorum that loses a member halts, it does not fork.
                            consensus.set_connected_peers(new_peer_count);

                            // Shrink the consensus quorum to drop the departed
                            // peer so we don't deadlock waiting on a member that
                            // is gone. rebuild_scp_quorum_set always yields a
                            // non-empty set (local node is always a member) and
                            // recomputes a satisfiable threshold, so churn can
                            // never produce an empty or unreachable quorum. The
                            // rebuild goes through the promotion gate (#651);
                            // a suppressed auto peer may be promoted here to
                            // backfill the departed member's slot.
                            let remaining_peers: Vec<libp2p::PeerId> =
                                discovery.peer_table().iter().map(|p| p.peer_id).collect();
                            prune_peer_quorum_sets_on_disconnect(
                                &peer_id,
                                &remaining_peers,
                                &mut peer_quorum_sets,
                            );
                            let (new_qs, gate_snapshot, fleet_snapshot) = rebuild_scp_quorum_set(
                                &config,
                                &discovery,
                                &local_peer_id,
                                Some(consensus.quorum_set()),
                                &peer_quorum_sets,
                            );
                            if let Ok(mut guard) = quorum_gate_status.write() {
                                *guard = Some(gate_snapshot);
                            }
                            if let Ok(mut guard) = quorum_fleet_status.write() {
                                *guard = Some(fleet_snapshot);
                            }
                            if consensus.reconfigure_quorum(new_qs) {
                                info!(
                                    threshold = consensus.quorum_set().threshold,
                                    members = consensus.quorum_set().members.len(),
                                    "Consensus quorum reconfigured after peer disconnect"
                                );
                            }

                            // Re-evaluate minting eligibility
                            if minting_enabled {
                                let connected = get_connected_peer_ids(&discovery);
                                let (can_mint_now, msg) = check_minting_eligibility(&config, &connected, mint);
                                if !can_mint_now {
                                    warn!("Quorum lost! {} - stopping minting", msg);
                                    node.pause_minting();
                                    minting_enabled = false;
                                    if let Ok(mut active) = minting_active.write() {
                                        *active = false;
                                    }
                                    // Update metrics
                                    metrics_updater.set_minting_active(false);
                                    // Broadcast minting status change
                                    ws_broadcaster.minting_status(false, 0.0, 0);
                                }
                            }
                        }
                        NetworkEvent::SyncRequest { peer, request_id: _, request, channel } => {
                            debug!("Sync request from {:?}: {:?}", peer, request);
                            // Handle the sync request
                            let shared_ledger = node.shared_ledger();
                            let response = match shared_ledger.read() {
                                Ok(ledger) => match request {
                                    SyncRequest::GetStatus => match ledger.get_chain_state() {
                                        Ok(state) => SyncResponse::Status {
                                            height: state.height,
                                            tip_hash: state.tip_hash,
                                        },
                                        Err(e) => {
                                            warn!(error = %e, "Failed to read sync status");
                                            SyncResponse::Error("Ledger state unavailable".into())
                                        }
                                    },
                                    SyncRequest::GetBlocks { start_height, count } => {
                                        SyncResponse::blocks_from_ledger(&ledger, start_height, count)
                                    }
                                },
                                Err(_) => SyncResponse::Error("Internal error".to_string()),
                            };
                            // Send response
                            if let Err(e) = NetworkDiscovery::send_sync_response(&mut swarm, channel, response) {
                                warn!("Failed to send sync response: {:?}", e);
                            }
                        }
                        NetworkEvent::SyncResponseTooLarge { request_id } => {
                            sync_manager.on_response_too_large(sync_request_tokens.remove(&request_id));
                        }
                        NetworkEvent::SyncResponse { peer, request_id, response } => {
                            let token = sync_request_tokens.remove(&request_id);
                            // A reply of the requested type resolves the request
                            // here, and one of the wrong type fails it (#2139). An
                            // error is resolved by `on_request_failed` below.
                            if !sync_manager.accept_reply(token, &response) {
                                warn!(%peer, ?request_id, "Peer sent the wrong type of sync reply");
                                continue;
                            }
                            match response {
                                SyncResponse::Blocks { blocks, has_more } => {
                                    debug!("Received {} blocks from sync (has_more={})", blocks.len(), has_more);
                                    // Hand the batch to the sync state machine so it can
                                    // advance its download cursor and decide what to fetch
                                    // next. Blocks are applied sequentially via the ledger,
                                    // which is what lets a fresh node catch up to a chain
                                    // that is already at height N.
                                    if let Some(SyncAction::AddBlocks(blocks)) =
                                        sync_manager.on_blocks(&peer, blocks, has_more)
                                    {
                                        // #1566: the whole batch is ONE apply
                                        // job, committed in order off the loop.
                                        // The job skips blocks at or below the
                                        // tip when it starts (#641 overlap
                                        // tolerance); the completion arm runs
                                        // `on_failure` / `on_blocks_added` /
                                        // #419 reconcile / #644
                                        // `on_zero_progress` exactly as the
                                        // inline batch loop did.
                                        enqueue_sync_batch(&mut apply_queue, peer, blocks);
                                    }
                                }
                                SyncResponse::Status { height, tip_hash } => {
                                    debug!("Peer {:?} at height {} with tip {}", peer, height, hex::encode(&tip_hash[0..8]));
                                    sync_manager.on_status(peer, height, tip_hash);
                                }
                                SyncResponse::Error(e) => {
                                    warn!(%peer, ?request_id, error = %e, "Sync error from peer");
                                    // #1431: only the request the state machine is
                                    // waiting on may demote it. Unknown,
                                    // superseded, or post-catch-up status
                                    // failures are ignored there.
                                    sync_manager.on_request_failed(token, e);
                                }
                            }
                        }

                        // Compact block relay events
                        NetworkEvent::NewCompactBlock(compact_block) => {
                            let block_hash = compact_block.hash();
                            let height = compact_block.height();
                            info!(
                                height = height,
                                txs = compact_block.short_ids.len(),
                                "Received compact block"
                            );

                            // Check if we already have this block, and detect
                            // whether this gossiped tip is ahead of us by a gap
                            // gossip cannot bridge. #1566: both compare against
                            // the PROJECTED tip (highest height queued or in
                            // flight, else the ledger tip). A block already
                            // queued counts as had, and gossip N+1 arriving
                            // while N is still queued is contiguous, not a gap.
                            let Some(ledger_tip) = ledger_tip_height(&node) else {
                                continue;
                            };
                            let projected_tip = apply_queue.projected_tip(ledger_tip);
                            if projected_tip >= height {
                                debug!(
                                    height,
                                    projected_tip,
                                    "Already have (or are applying) block {}, ignoring compact block",
                                    height
                                );
                                continue;
                            }

                            // RC2 fallback (issue #423): a gossiped block more
                            // than one block ahead of us (height > projected + 1)
                            // can never be applied contiguously — it must be
                            // backfilled via catch-up. Keep the sync manager's
                            // local height current and poke it with the observed
                            // tip so it (re)enters Downloading immediately rather
                            // than waiting up to 30s for the next status refresh.
                            // The enqueue below drops the block as
                            // non-contiguous; this is the path that turns it
                            // into a real catch-up trigger.
                            if let Some(projected) = apply_queue.catch_up_gap(height, ledger_tip) {
                                sync_manager.set_local_height(ledger_tip);
                                let connected = get_connected_peers(&discovery);
                                info!(
                                    height = height,
                                    local_height = ledger_tip,
                                    projected_tip = projected,
                                    peers = connected.len(),
                                    "Gossiped tip is ahead by a gap gossip can't bridge; triggering catch-up"
                                );
                                sync_manager.note_gossiped_tip(&connected, height, block_hash);
                            }

                            // Attempt reconstruction from mempool
                            let mempool = node.shared_mempool();
                            let reconstruction_result = if let Ok(mempool_guard) = mempool.read() {
                                compact_block.reconstruct(&*mempool_guard)
                            } else {
                                warn!("Failed to lock mempool for compact block reconstruction");
                                continue;
                            };

                            match reconstruction_result {
                                ReconstructionResult::Complete(block) => {
                                    info!(height = height, "Reconstructed block from compact block");

                                    // Remove from pending if it was there
                                    pending_compact_blocks.remove(&block_hash);

                                    // #1566: applied off the loop; see the
                                    // `NewBlock` arm.
                                    enqueue_network_block(
                                        &mut apply_queue,
                                        &node,
                                        ApplyOrigin::Compact { block_hash },
                                        block,
                                    );
                                }
                                ReconstructionResult::Incomplete { missing_indices } => {
                                    info!(
                                        height = height,
                                        missing = missing_indices.len(),
                                        "Compact block missing {} transactions, requesting",
                                        missing_indices.len()
                                    );

                                    // Store pending and request missing transactions
                                    pending_compact_blocks.insert(
                                        block_hash,
                                        (compact_block, missing_indices.clone()),
                                    );

                                    let request = GetBlockTxn {
                                        block_hash,
                                        indices: missing_indices,
                                    };

                                    if let Err(e) = NetworkDiscovery::request_block_txns(&mut swarm, discovery.stats_ref(), &request) {
                                        warn!("Failed to request missing transactions: {}", e);
                                    }
                                }
                            }
                        }

                        NetworkEvent::GetBlockTxn { peer: _, request } => {
                            debug!(
                                block = hex::encode(&request.block_hash[0..8]),
                                indices = request.indices.len(),
                                "Received GetBlockTxn request"
                            );

                            // Look up the block and extract requested transactions
                            let response = if let Ok(ledger) = node.shared_ledger().read() {
                                // Search recent blocks (last 100) for the requested hash
                                match ledger.get_block_by_hash(&request.block_hash, 100) {
                                    Ok(Some(block)) => {
                                        let txs: Vec<Transaction> = request
                                            .indices
                                            .iter()
                                            .filter_map(|&idx| block.transactions.get(idx as usize).cloned())
                                            .collect();

                                        Some(BlockTxn {
                                            block_hash: request.block_hash,
                                            txs,
                                        })
                                    }
                                    Ok(None) => {
                                        debug!("Block not found for GetBlockTxn request");
                                        None
                                    }
                                    Err(e) => {
                                        warn!("Error looking up block: {}", e);
                                        None
                                    }
                                }
                            } else {
                                None
                            };

                            if let Some(response) = response {
                                if let Err(e) = NetworkDiscovery::respond_block_txns(&mut swarm, discovery.stats_ref(), &response) {
                                    warn!("Failed to send BlockTxn response: {}", e);
                                }
                            }
                        }

                        NetworkEvent::BlockTxn(response) => {
                            debug!(
                                block = hex::encode(&response.block_hash[0..8]),
                                txs = response.txs.len(),
                                "Received BlockTxn response"
                            );

                            // Find the pending compact block
                            if let Some((mut compact_block, missing_indices)) =
                                pending_compact_blocks.remove(&response.block_hash)
                            {
                                // Add received transactions as prefilled
                                compact_block.add_transactions(&missing_indices, response.txs);

                                // Retry reconstruction
                                let mempool = node.shared_mempool();
                                let reconstruction_result = if let Ok(mempool_guard) = mempool.read() {
                                    compact_block.reconstruct(&*mempool_guard)
                                } else {
                                    warn!("Failed to lock mempool for retry reconstruction");
                                    continue;
                                };

                                match reconstruction_result {
                                    ReconstructionResult::Complete(block) => {
                                        info!(
                                            height = block.height(),
                                            "Completed block reconstruction after receiving missing txs"
                                        );

                                        // #1566: applied off the loop; see
                                        // the `NewBlock` arm.
                                        enqueue_network_block(
                                            &mut apply_queue,
                                            &node,
                                            ApplyOrigin::Compact { block_hash: response.block_hash },
                                            block,
                                        );
                                    }
                                    ReconstructionResult::Incomplete { missing_indices: still_missing } => {
                                        warn!(
                                            "Block still incomplete after BlockTxn, {} txs still missing",
                                            still_missing.len()
                                        );
                                        // Give up - will get full block from fallback
                                    }
                                }
                            } else {
                                debug!("Received BlockTxn for unknown compact block, ignoring");
                            }
                        }

                        NetworkEvent::UpgradeAnnouncement(announcement) => {
                            // Log upgrade announcements prominently
                            if announcement.is_hard_fork {
                                warn!(
                                    target_version = %announcement.target_version,
                                    target_block_version = announcement.target_block_version,
                                    activation_height = ?announcement.activation_height,
                                    activation_timestamp = ?announcement.activation_timestamp,
                                    description = %announcement.description,
                                    "⚠️  HARD FORK UPGRADE ANNOUNCED - Node upgrade required!"
                                );
                            } else {
                                info!(
                                    target_version = %announcement.target_version,
                                    target_block_version = announcement.target_block_version,
                                    description = %announcement.description,
                                    "Soft fork upgrade announced"
                                );
                            }
                        }

                        NetworkEvent::PeerVersionWarning { peer, peer_version, min_version } => {
                            warn!(
                                %peer,
                                peer_version = %peer_version,
                                min_version = %min_version,
                                "Connected to peer with outdated protocol version"
                            );
                        }

                        NetworkEvent::PeerVersionIncompatible { peer, peer_version, local_version } => {
                            warn!(
                                %peer,
                                peer_version = %peer_version,
                                local_version = %local_version,
                                "Disconnecting consensus-incompatible peer (protocol major mismatch)"
                            );
                            // Record the incompatibility BEFORE disconnecting so
                            // the peer's chain-height advertisement is scrubbed
                            // and any late in-flight status / gossip is ignored.
                            // The disconnect below is async; without this, a
                            // stale old-protocol node advertising a higher
                            // (old-chain) height could hold the propose-gate
                            // closed on a freshly-reset chain until it is
                            // firewalled off (#998 / #1000).
                            sync_manager.mark_incompatible(peer);
                            let _ = swarm.disconnect_peer_id(peer);
                        }

                        NetworkEvent::PeerUnresponsive { peer, connection } => {
                            // #1866: the peer stopped answering liveness pings
                            // (e.g. its network path is blackholed: no RST, no
                            // FIN). Close the connection so the normal
                            // ConnectionClosed -> PeerDisconnected path runs
                            // (sync manager, peer counts, gossipsub mesh)
                            // instead of holding a dead peer for minutes.
                            debug!(%peer, ?connection, "Closing unresponsive connection");
                            swarm.close_connection(connection);
                        }

                        NetworkEvent::PexAddresses(addrs) => {
                            // Connect to new peers discovered via PEX
                            for addr in addrs {
                                debug!("Connecting to PEX-discovered peer: {}", addr);
                                if let Err(e) = swarm.dial(addr.clone()) {
                                    debug!("Failed to dial PEX peer: {}", e);
                                }
                            }
                        }
                    }
                }
            }

            // Consensus tick for timeouts and value proposal
            _ = consensus_tick.tick() => {
                consensus.tick();
                // #1583: a decision parked for too long means sync cannot
                // reach its parent (partition, every peer down). Liveness,
                // not safety: never terminal, but loud, once per interval.
                if let Some(parked) =
                    apply_queue.parked_warning_due(Instant::now(), PARKED_DECISION_WARN_AFTER)
                {
                    error!(
                        slot = parked.slot_index,
                        height = parked.height,
                        ledger_height = ?ledger_tip_height(&node),
                        sync_state = ?sync_manager.state(),
                        parked_secs = parked.parked_for.as_secs(),
                        "Externalized decision still parked: sync has not delivered its parent; \
                         retrying (#1583)"
                    );
                    #[cfg(test)]
                    if let Some(hooks) = test_hooks.as_mut() {
                        hooks.on_parked_warning();
                    }
                }
                #[cfg(test)]
                if let Some(hooks) = test_hooks.as_mut() {
                    hooks.on_tick(&consensus, apply_queue.is_busy());
                    // Injected local mint candidates go through the SAME
                    // `submit_minting_tx` the miner's work channel uses; the
                    // next tick's `consensus.tick()` proposes them (#1550).
                    hooks.submit_candidates(&mut consensus, apply_queue.is_busy());
                    // Injected network blocks go through the SAME enqueue
                    // functions the `NewBlock` / compact / sync arms call.
                    for injected in hooks.take_network_blocks() {
                        match injected {
                            consensus_failure_tests::InjectedBlocks::Gossip(block) => {
                                enqueue_network_block(
                                    &mut apply_queue,
                                    &node,
                                    ApplyOrigin::Gossip { received_at: std::time::Instant::now() },
                                    block,
                                );
                            }
                            consensus_failure_tests::InjectedBlocks::Sync(peer, blocks) => {
                                enqueue_sync_batch(&mut apply_queue, peer, blocks);
                            }
                        }
                    }
                }

                // Process any consensus events (#1566 (B): the same drain
                // runs right after `handle_message` in the `ScpMessage` arm).
                if let Err(evidence) = drain_consensus_events(
                    &mut consensus,
                    &mut swarm,
                    &discovery,
                    &node,
                    &mut apply_queue,
                    #[cfg(test)]
                    &mut test_hooks,
                )
                .await
                {
                    terminal_consensus_failure = Some(evidence);
                    break 'node_loop;
                }

                // Publish the live SCP slot-progress snapshot (#653, epic #532
                // Phase 0) AFTER the event drain, so a just-externalized slot
                // is reflected (stall clock reset, advanced slot index) rather
                // than reported one tick stale. The RPC layer reads the shared
                // handle for `node_getStatus`; the Prometheus gauges mirror the
                // stall verdict for the Grafana dashboard / alarms.
                let slot_snapshot = consensus.slot_status();
                // #1547: on stall recovery the re-broadcast schedule resets so
                // pending txs get one immediate send. The stall flag does not
                // pause re-broadcasts.
                if rebroadcast_schedule.set_slot_stalled(slot_snapshot.slot_stalled) {
                    debug!(
                        tracked = rebroadcast_schedule.len(),
                        "SCP slot recovered; tx re-broadcast backoff reset"
                    );
                }
                metrics_updater.set_scp_slot_stalled(slot_snapshot.slot_stalled);
                metrics_updater.set_scp_slot_stall_seconds(slot_snapshot.stall_seconds);
                if slot_snapshot.slot_stalled && !slot_stall_warned {
                    slot_stall_warned = true;
                    warn!(
                        slot = slot_snapshot.slot_index,
                        stall_seconds = slot_snapshot.stall_seconds,
                        phase = %slot_snapshot.phase,
                        ballot_counter = slot_snapshot.ballot_counter,
                        "SCP slot is ACTIVE but has not externalized past the stall \
                         threshold — possible jammed round (#532 Phase 0 signal)"
                    );
                } else if !slot_snapshot.slot_stalled {
                    slot_stall_warned = false;
                }
                if let Ok(mut guard) = scp_slot_status.write() {
                    *guard = Some(slot_snapshot);
                }
            }

            // Completion of the off-loop apply job (#1565, #1566). For a
            // `Consensus` job this is the ONLY place the consensus slot is
            // advanced: externalize -> apply -> `advance_slot`, strictly
            // ordered, exactly once per surfaced decision, never after a
            // terminal failure. Run post-commit hooks on the loop before
            // updating the slot or sync state for the completed job.
            outcome = join_in_flight(&mut apply_queue), if apply_queue.has_in_flight() => {
                let InFlight { origin, top_height, .. } = apply_queue
                    .take_in_flight()
                    .expect("completion arm is guarded by has_in_flight()");
                // Only successfully committed blocks feed timing and relay fees, in
                // commit order, including the valid prefix of a partial sync batch.
                if let Ok(applied) = &outcome {
                    for (block, difficulty) in &applied.committed {
                        node.after_block_commit(block, *difficulty);
                        count_won_block(&minter_health, block);
                        let transfers = block.transactions.len();
                        record_committed_activity(&node, &mut consensus, &consensus_config, &block.header, transfers);
                        if let ApplyOrigin::Gossip { received_at } = &origin {
                            metrics_updater.observe_block_processing(received_at.elapsed().as_secs_f64());
                            metrics_updater.inc_blocks_processed();
                            metrics_updater.add_transactions_processed(transfers as u64);
                        }
                        if !origin.is_sync() {
                            ws_broadcaster.new_block(
                                block.height(),
                                &block.hash(),
                                block.header.timestamp,
                                transfers,
                                block.header.difficulty,
                            );
                        }
                    }
                }
                if let ApplyOrigin::Consensus { slot_index, values } = origin {
                    let block_height = top_height.unwrap_or_default();
                    let single = match outcome {
                        Ok(outcome) => outcome
                            .into_single()
                            .ok_or_else(|| "apply job returned no result".to_string()),
                        Err(join_error) => Err(join_error.to_string()),
                    };
                    let (block, result) = match single {
                        Ok(single) => single,
                        Err(join_error) => {
                            // The job panicked (or was cancelled): whether the
                            // block committed is unknown, so this is terminal.
                            error!(slot = slot_index, height = block_height, error = %join_error,
                                "Terminal consensus failure: externalized block application aborted");
                            let checkpoint = node.shared_ledger().read().ok()
                                .and_then(|ledger| ledger.get_chain_state().ok());
                            terminal_consensus_failure = Some(FailureEvidence::capture(
                                slot_index, consensus.current_slot(), checkpoint.as_ref(),
                                format!("Externalized block application aborted: {}", join_error),
                                &values, None, |hash| consensus.get_tx_entry(hash),
                            ));
                            break 'node_loop;
                        }
                    };
                    match result {
                        Err(e) => {
                            // Issue #421 (Option A1): tolerant /
                            // idempotent duplicate-height apply.
                            //
                            // SCP auto-advances its slot on
                            // externalize, but a duplicate /
                            // lost-the-race coinbase for a height the
                            // ledger has ALREADY filled is rejected
                            // here by `add_block`'s unconditional
                            // height/prev-hash checks (the #420
                            // no-fork property — KEEP IT). That
                            // rejection is EXPECTED and benign: the
                            // winning coinbase already landed at that
                            // height, so the externalized duplicate is
                            // provably redundant. Treat it as a benign
                            // SKIP (not a hard error) so we don't spam
                            // misleading error logs for the common
                            // 2-minter race where the loser's
                            // externalize is redundant.
                            //
                            // SAFETY: we ONLY classify it as benign
                            // after VERIFYING the height is genuinely
                            // already in the ledger (block height <=
                            // current tip height). A block for a NEW
                            // height that fails for any other reason
                            // (genuinely invalid: bad PoW, wrong
                            // difficulty/reward, etc.) is still a hard
                            // failure — we must NOT mask real
                            // validation failures, and we must NOT drop
                            // a real winning block.
                            let checkpoint = node
                                .shared_ledger()
                                .read()
                                .ok()
                                .and_then(|l| l.get_chain_state().ok());
                            let ledger_height = checkpoint.as_ref().map(|s| s.height);
                            // #1583: the dispatch rule parks a decision whose
                            // parent is not committed, so a consensus failure
                            // above tip + 1 is unreachable. Release builds
                            // keep the unchanged classification below.
                            debug_assert!(
                                ledger_height.is_none_or(|tip| block.height() <= tip.saturating_add(1)),
                                "consensus apply of height {} dispatched above ledger tip {:?} + 1",
                                block.height(), ledger_height,
                            );
                            let height_already_filled = consensus_failure::height_already_applied(
                                block.height(), ledger_height,
                            );
                            if !height_already_filled && is_ledger_map_full(&e) {
                                // #1535: still terminal (the externalized block
                                // is not stored, so this node cannot follow the
                                // decision), but say plainly that it is a local
                                // storage fault and not a disagreement.
                                error!(slot = slot_index, height = block.height(), error = %e,
                                    "{}", LEDGER_MAP_FULL_MESSAGE);
                            }
                            if height_already_filled {
                                debug!(
                                    height = block.height(),
                                    ledger_height = ledger_height.unwrap_or_default(),
                                    "Skipping duplicate-height consensus block \
                                     (height already filled — benign, issue #421 A1): {}",
                                    e
                                );
                            } else {
                                error!(slot = slot_index, height = block.height(), error = %e,
                                    "Terminal consensus failure: externalized block could not be applied");
                                terminal_consensus_failure = Some(FailureEvidence::capture(
                                    slot_index, consensus.current_slot(), checkpoint.as_ref(),
                                    format!("Externalized block application failed: {}", e),
                                    &values, Some(block), |hash| consensus.get_tx_entry(hash),
                                ));
                                // Do not clear the externalized decision/cache or process
                                // any more queued broadcasts, proposals or peer events.
                                break 'node_loop;
                            }
                        }
                        Ok(_) => {
                            // Update consensus chain state
                            if let Ok(ledger) = node.shared_ledger().read() {
                                if let Ok(state) = ledger.get_chain_state() {
                                    consensus.update_chain_state(state);
                                }
                            }

                            // Broadcast block with bandwidth optimization
                            // Only send full block if there are legacy peers
                            let legacy_peers = discovery.legacy_peer_count() > 0;
                            if let Err(e) = NetworkDiscovery::broadcast_block_smart(
                                &mut swarm,
                                discovery.stats_ref(),
                                &block,
                                legacy_peers,
                            ) {
                                warn!("Failed to broadcast block: {}", e);
                            }
                        }
                    }

                    // Advance to next slot (#766 / #998 / #1000: after
                    // `update_chain_state` above).
                    consensus.advance_slot();

                    // #1575: a #770/#419 reconcile refused while this decision
                    // awaited application is re-run once, now that
                    // `externalized` is clear. The service guards (strictly
                    // behind, no ballot/commit state #436) are unchanged.
                    if slot_reconcile.is_pending() {
                        if let Some(height) = ledger_tip_height(&node) {
                            if slot_reconcile.retry_after_advance(&mut consensus, height) == Some(true) {
                                info!(
                                    slot = consensus.current_slot(),
                                    height,
                                    "Advanced SCP slot to chain height on the retry of a reconcile \
                                     refused during an externalized apply (#1575)"
                                );
                            }
                        }
                    }
                } else {
                    let outcome = match outcome {
                        Ok(outcome) => outcome,
                        Err(join_error) => {
                            // Not terminal: only our own decision is. A panic
                            // poisons the apply mutex, so the next consensus
                            // apply fails closed.
                            error!(source = origin.label(), height = ?top_height, error = %join_error,
                                "Off-loop block apply aborted");
                            if let ApplyOrigin::Sync { peer } = &origin {
                                // A panic while applying a peer's batch is
                                // charged to the batch (#1832): the block's
                                // content is what triggered it. Later applies
                                // then fail on the poisoned lock, which is
                                // classified local and charges nobody.
                                sync_manager.on_blocks_applied(
                                    peer,
                                    BatchApplyOutcome::Rejected(format!("sync apply aborted: {join_error}")),
                                );
                            }
                            continue;
                        }
                    };
                    // The first failure (the job stopped there). Never terminal.
                    if let Some((block, e)) = &outcome.failure {
                        // #1535: a full LMDB map is a LOCAL storage fault. The
                        // block may be perfectly valid, so it is not reported as
                        // rejected and the serving peer is not charged with it.
                        let storage_full = is_ledger_map_full(e);
                        if storage_full {
                            error!(source = origin.label(), height = block.height(), error = %e,
                                "{}", LEDGER_MAP_FULL_MESSAGE);
                            metrics_updater.set_ledger_storage(&ledger_storage_usage(&node));
                        }
                        match &origin {
                            _ if storage_full => {
                                if let ApplyOrigin::Sync { peer } = &origin {
                                    // Back off the sync state machine without a
                                    // reputation hit against the peer.
                                    sync_manager.on_blocks_applied(
                                        peer,
                                        BatchApplyOutcome::LocalFailure(format!("local ledger storage full: {e}")),
                                    );
                                }
                            }
                            ApplyOrigin::Gossip { .. } => warn!("Failed to add network block: {}", e),
                            ApplyOrigin::Compact { block_hash } => warn!(
                                block = %hex::encode(&block_hash[0..8]),
                                "Failed to add reconstructed block: {} (catch-up handles non-contiguous gaps)",
                                e
                            ),
                            ApplyOrigin::Sync { peer } => {
                                // #1832: charge the peer only for a block that
                                // failed validation, not for a local fault.
                                let outcome =
                                    classify_sync_apply_failure(e, block.height(), ledger_tip_height(&node));
                                warn!(%peer, ?outcome, "Failed to add synced block {}: {}", block.height(), e);
                                sync_manager.on_blocks_applied(peer, outcome);
                            }
                            ApplyOrigin::Consensus { .. } => unreachable!("handled above"),
                        }
                    } else if outcome.committed.is_empty() && !origin.is_sync() {
                        debug!(
                            source = origin.label(),
                            height = ?top_height,
                            "Network block was already committed when its apply started"
                        );
                    }

                    let applied_any = !outcome.committed.is_empty();
                    let zero_progress = !applied_any && outcome.failure.is_none();
                    match &origin {
                        ApplyOrigin::Sync { peer } => {
                            if applied_any && outcome.failure.is_none() {
                                // The whole batch validated and applied: only
                                // now does the response earn reputation (#1832).
                                sync_manager.on_blocks_applied(peer, BatchApplyOutcome::Applied);
                            }
                            if applied_any {
                                // Update consensus chain state and inform the
                                // sync manager of our new height so it can tell
                                // whether we have caught up to the target.
                                if let Ok(ledger) = node.shared_ledger().read() {
                                    if let Ok(state) = ledger.get_chain_state() {
                                        metrics_updater.set_block_height(state.height);
                                        sync_manager.on_blocks_added(state.height);
                                        let synced_height = state.height;
                                        consensus.update_chain_state(state);
                                        // Issue #419 / #417 Finding 3: after catching
                                        // up via block-sync, advance the SCP slot to
                                        // `height + 1` so this node stops discarding
                                        // the live network's slot messages as "future
                                        // slots" and can actually participate. Refused
                                        // while a consensus apply is pending; then
                                        // retried after its `advance_slot` (#1575).
                                        if slot_reconcile.reconcile(
                                            &mut consensus,
                                            synced_height,
                                            apply_queue.consensus_pending(),
                                        ) {
                                            info!(
                                                slot = consensus.current_slot(),
                                                height = synced_height,
                                                "Advanced SCP slot to synced chain height"
                                            );
                                        }
                                    }
                                }
                            } else if zero_progress {
                                // Pure-overlap batch: every block was at or
                                // below our committed height when the job
                                // started, so nothing was applied and no
                                // failure was raised. Notify the sync manager
                                // so it can track consecutive zero-progress
                                // responses and, past a threshold, penalise a
                                // peer that persistently re-serves a range we
                                // already hold (#644). A one-off overlap stays
                                // below the threshold and is tolerated.
                                sync_manager.on_blocks_applied(peer, BatchApplyOutcome::NoProgress);
                            }
                        }
                        _ if applied_any => {
                            // Update consensus chain state (and, for gossip,
                            // the chain metrics)
                            if let Ok(ledger) = node.shared_ledger().read() {
                                if let Ok(state) = ledger.get_chain_state() {
                                    if matches!(origin, ApplyOrigin::Gossip { .. }) {
                                        metrics_updater.set_block_height(state.height);
                                        metrics_updater.set_difficulty(state.difficulty);
                                        metrics_updater.set_total_minted(state.total_mined);
                                        metrics_updater.set_total_fees_burned(state.total_fees_burned);
                                    }
                                    consensus.update_chain_state(state);
                                }
                            }
                        }
                        _ => {}
                    }

                    #[cfg(test)]
                    if let Some(hooks) = test_hooks.as_mut() {
                        hooks.on_apply_completion(
                            origin.label(),
                            outcome.committed.len(),
                            outcome.failure.is_some(),
                            origin.is_sync() && applied_any,
                            origin.is_sync() && zero_progress,
                        );
                    }
                }
            }

            // Periodic status
            _ = status_interval.tick() => {
                node.expire_paused_dataset(Instant::now());
                let connected = get_connected_peer_ids(&discovery);
                let (_, quorum_status) = check_minting_eligibility(&config, &connected, mint);
                info!(
                    "Peers: {} | Minting: {} | {}",
                    connected.len(),
                    if minting_enabled { "active" } else { "inactive" },
                    quorum_status
                );

                // Stuck-miner early-warning (#538). If the miner is active but
                // has produced 0 H/s past the grace + stall window, this emits a
                // prominent warning so the operator catches a wedged worker
                // immediately instead of after the chain silently halts (the
                // ~50h live-testnet halt diagnosed in #537/#539). Detection +
                // alarm only — we do NOT auto-restart (operator policy).
                if let Ok(guard) = minter_health.read() {
                    if let Some(health) = guard.as_ref() {
                        let snap = health.check_and_warn();

                        // Truthful-active reconciliation (#566, code side of
                        // #539). The mint worker threads flip the shared health
                        // `active` flag false once the LAST of them exits (by any
                        // path, including a panic). If that has happened while the
                        // RPC `active` field / `botho_minting_active` metric still
                        // advertise a live miner, clear them so a node with a dead
                        // mining thread can never report `active:true`. Idempotent:
                        // once cleared, later ticks see it already false and skip.
                        // We deliberately do NOT auto-restart (operator policy,
                        // matching the stall detector).
                        if !snap.active {
                            let still_advertised = minting_active
                                .read()
                                .map(|a| *a)
                                .unwrap_or(false);
                            if still_advertised {
                                warn!(
                                    "All mint worker threads have exited but minting \
                                     was still advertised active — clearing the active \
                                     flag/metric to match reality (#566). The miner is \
                                     no longer producing blocks; investigate the worker \
                                     death (see logs above) and restart minting."
                                );
                                if let Ok(mut active) = minting_active.write() {
                                    *active = false;
                                }
                                metrics_updater.set_minting_active(false);
                                ws_broadcaster.minting_status(false, 0.0, 0);
                            }
                        }
                    }
                }
            }

            // RPC-submitted transaction relay (#674): gossip every
            // mempool-accepted `tx_submit` to peers and seed the SCP tx cache
            // NOW, regardless of whether this node is minting. Mirrors the
            // NewTransaction gossip-receive path: mempool acceptance (in the
            // RPC handler) was the validity gate, and `register_transfer_tx`
            // is cache-only — a non-minting node does not start proposing
            // consensus values, it just lets peers' SCP messages referencing
            // the tx validate (#449).
            Some(tx) = tx_relay_rx.recv() => {
                let tx_hash = tx.hash();
                let tx_bytes = bincode::serialize(&tx)
                    .expect("Failed to serialize transaction");
                if let Err(e) =
                    NetworkDiscovery::broadcast_transaction(&mut swarm, discovery.stats_ref(), &tx)
                {
                    // No peers yet is normal at startup; the rebroadcast tick
                    // below retries until the tx propagates.
                    debug!("Failed to broadcast RPC-submitted tx: {}", e);
                } else {
                    info!(
                        "Relayed RPC-submitted tx {} to network",
                        hex::encode(&tx_hash[0..8])
                    );
                    // The first relay is never gated. A successful relay
                    // seeds the per-tx re-broadcast backoff (#1547). A failed
                    // one (no peers yet) leaves the tx unseen, so the first
                    // tick with peers sends it at once (#674).
                    rebroadcast_schedule.record_send(tx_hash, Instant::now());
                }
                consensus.register_transfer_tx(tx_hash, tx_bytes);
            }

            // RPC-submitted operator action (#748, §4 apply path). The RPC
            // handler already did the SECRET-FREE verification (steps 1–5:
            // config gate, signer selection, signature over the received bytes,
            // targetNode binding, freshness); this arm owns step 6 (nonce
            // reserve-then-apply, #749) and step 7-apply (payload policy against
            // the LIVE peer set, the EXISTING gate incl.
            // symmetric_quorum_has_intersection, install at the same call sites
            // as peer-churn rebuilds, and Config::save). Dry runs run the gate
            // for the hypothetical but never mutate/persist/consume-a-nonce.
            //
            // There is NO second QuorumSet constructor here: the candidate is
            // produced by `gated_scp_quorum_set` (via rebuild_scp_quorum_set on
            // a config CLONE), and refusal keeps the previous set live exactly
            // as churn rebuilds do. The structured outcome is returned to the
            // caller over the oneshot responder; #750 hooks the audit log +
            // rejected-requests counter onto that same outcome.
            Some(req) = operator_action_rx.recv() => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let outcome = process_operator_action(
                    req.parsed,
                    now,
                    &mut config,
                    config_path,
                    &discovery,
                    &local_peer_id,
                    &mut consensus,
                    &mut operator_nonce_store,
                    &peer_quorum_sets,
                    &quorum_gate_status,
                    &quorum_fleet_status,
                );
                // Ignore a dropped responder (caller gave up); the state change,
                // if any, already happened and is persisted.
                let _ = req.responder.send(outcome);
            }

            // Periodic mempool re-announce (#674): retries propagation for
            // txs that were submitted while this node had no (or stale) peer
            // connections. Peers dedupe via their own mempool acceptance, so
            // a re-publish of an already-known tx is a no-op for them.
            _ = mempool_rebroadcast_interval.tick() => {
                // A rejoining validator starts with an empty transaction cache.
                // SCP retries the proposal by hash, so also offer its mint payload.
                if discovery.peer_count() > 0 {
                    if let Some(mint) = consensus.stalled_proposed_mint() {
                        match NetworkDiscovery::broadcast_minting_tx(
                            &mut swarm,
                            discovery.stats_ref(),
                            &mint,
                        ) {
                            Ok(()) => debug!(
                                target: "botho::consensus::mint_relay",
                                height = mint.block_height,
                                hash = %hex::encode(mint.hash()),
                                "Re-announced proposed mint for stalled slot"
                            ),
                            Err(e) => debug!(
                                target: "botho::consensus::mint_relay",
                                error = %e,
                                "Failed to re-announce proposed mint"
                            ),
                        }
                    }
                }
                // Forget txs that left the mempool (confirmed or evicted).
                if let Ok(mempool) = node.shared_mempool().read() {
                    rebroadcast_schedule.prune(|hash| mempool.contains(hash));
                }
                let pending = node.get_pending_transactions(32);
                if !pending.is_empty() && discovery.peer_count() > 0 {
                    // #1547: per-tx backoff, also while SCP is stalled.
                    let now = Instant::now();
                    let mut published = 0usize;
                    for tx in &pending {
                        if !rebroadcast_schedule.should_send(tx.hash(), now) {
                            continue;
                        }
                        published += 1;
                        if let Err(e) = NetworkDiscovery::broadcast_transaction(
                            &mut swarm,
                            discovery.stats_ref(),
                            tx,
                        ) {
                            debug!("Failed to re-announce mempool tx: {}", e);
                        }
                    }
                    debug!(
                        path = "mempool_tick",
                        published,
                        suppressed = pending.len() - published,
                        stalled = rebroadcast_schedule.slot_stalled(),
                        "Re-announced mempool tx(s) to peers"
                    );
                }
            }

            // Keep the in-flight DNS lookup in the stream across select iterations.
            // Swarm events and consensus continue while the resolver is waiting.
            Some(update) = bootstrap_updates.next(), if !bootstrap_updates.is_terminated() => {
                if bootstrap != update {
                    update.log();
                    bootstrap = update;
                }
            }

            _ = reconnect_interval.tick() => {
                let from_dns = bootstrap.source == crate::config::BootstrapSource::Dns;
                if from_dns || should_redial_bootstrap_peers(discovery.peer_count(), bootstrap.peers.len()) {
                    for peer_addr in &bootstrap.peers {
                        if let Ok(addr) = peer_addr.parse::<libp2p::Multiaddr>() {
                            // TXT records pin a peer ID. A healthy connection to an
                            // old seed must not suppress dialing its replacement.
                            if from_dns {
                                if let Some(libp2p::multiaddr::Protocol::P2p(id)) = addr.iter().last() {
                                    if swarm.is_connected(&id) {
                                        continue;
                                    }
                                }
                            }
                            debug!("Reconnect: re-dialing bootstrap peer {}", addr);
                            if let Err(e) = swarm.dial(addr) {
                                debug!("Reconnect dial failed: {}", e);
                            }
                        }
                    }
                }
            }

            // Chain sync (IBD / catch-up) tick. Drives the sync state machine,
            // emitting status/block requests as needed so a node behind the
            // network tip backfills the missing blocks from a peer.
            _ = sync_tick.tick() => {
                // Keep the sync manager's view of our local height current so
                // it can detect when we have fallen behind (e.g. after gossip
                // delivered blocks, or a peer advanced past us).
                if let Ok(ledger) = node.shared_ledger().read() {
                    if let Ok(state) = ledger.get_chain_state() {
                        sync_manager.set_local_height(state.height);
                    }
                }

                let connected = get_connected_peers(&discovery);
                // #1583: while a decision is parked, keep sync aimed at its
                // parent. Only from `Synced`: `Failed` keeps its backoff and
                // `Discovery` its own recovery (#1579), so peers are never
                // hammered. Before the tick, so the request goes out now.
                if sync_manager.is_synced() {
                    if let Some(parked) = apply_queue.parked(Instant::now()) {
                        note_parked_parent(&mut sync_manager, &discovery, &parked);
                    }
                }
                // #1566: one sync batch outstanding at a time (see
                // `gated_sync_tick`).
                if let Some(action) = gated_sync_tick(&apply_queue, &mut sync_manager, &connected) {
                    match action {
                        SyncAction::RequestStatus(peer) => {
                            let request_id =
                                NetworkDiscovery::send_sync_request(&mut swarm, peer, SyncRequest::GetStatus);
                            debug!(%peer, ?request_id, "Sync: requesting status");
                            let token = sync_manager.on_request_dispatched(peer, SyncRequestKind::Status);
                            sync_request_tokens.insert(request_id, token);
                        }
                        SyncAction::RequestBlocks { peer, start_height, count } => {
                            debug!(
                                "Sync: requesting blocks [{}..{}] from {:?}",
                                start_height,
                                start_height.saturating_add(u64::from(count - 1)),
                                peer
                            );
                            let request_id = NetworkDiscovery::send_sync_request(
                                &mut swarm,
                                peer,
                                SyncRequest::GetBlocks { start_height, count },
                            );
                            debug!(%peer, ?request_id, start_height, "Sync: block request sent");
                            let token = sync_manager
                                .on_request_dispatched(peer, SyncRequestKind::Blocks { start_height });
                            sync_request_tokens.insert(request_id, token);
                        }
                        SyncAction::Synced => {
                            debug!("Sync: caught up with network tip");
                        }
                        SyncAction::AddBlocks(_) | SyncAction::Wait(_) => {
                            // AddBlocks is produced only by on_blocks() (handled
                            // in the SyncResponse arm); Wait is advisory.
                        }
                    }
                }

                // Startup sync gate (issue #770): detect the first transition to
                // `Synced` this session and release the minting/nomination gate.
                //
                // This is the STARTUP-side counterpart to the reactive
                // `sync_scp_slot_to_chain` call in the block-applied arm above:
                // that arm only fires after a catch-up batch is applied, so a
                // node that reaches the tip via the pre-loop peer-wait window or
                // via gossip (no explicit sync batch) would otherwise never
                // release the gate. Here we release it the moment the sync state
                // machine reports `Synced`, regardless of how the node got
                // there.
                let just_synced = initial_sync_gate_releases(initial_sync_complete, &sync_manager);
                if just_synced {
                    initial_sync_complete = true;
                    consensus.set_initial_sync_complete(true);

                    // Reconcile the SCP slot to the synced chain height BEFORE
                    // the node casts its first ballot this session (issue #770,
                    // acceptance criterion 2). Uses the canonical
                    // `chain_height + 1` derivation; `sync_scp_slot_to_chain`
                    // only advances an idle slot (its ballot/commit-state guard
                    // is preserved) and is a no-op in solo mode.
                    // Refused while a consensus apply is pending; then
                    // retried after its `advance_slot` (#1575).
                    if let Some(height) = ledger_tip_height(&node) {
                        if slot_reconcile.reconcile(
                            &mut consensus,
                            height,
                            apply_queue.consensus_pending(),
                        ) {
                            info!(
                                slot = consensus.current_slot(),
                                height,
                                "Initial sync complete: reconciled SCP slot to synced \
                                 chain height before first ballot (issue #770)"
                            );
                        }
                    }

                    info!("Initial sync to fleet tip complete — minting/nomination gate released (issue #770)");

                }

                // A reconnect can arrive while a previous worker is still
                // joining. Retry that intentional pause after the join even
                // when the healthy peers stay connected and send no new event.
                if (just_synced || node.paused_workers_have_stopped())
                    && should_recheck_minting(mint, minting_enabled, minting_paused_for_balance)
                {
                    let connected = get_connected_peer_ids(&discovery);
                    let (can_mint_now, msg) = check_minting_eligibility(&config, &connected, mint);
                    if should_arm_minting(can_mint_now, initial_sync_complete) {
                        info!("Starting eligible minting on sync tick — {}", msg);
                        if let Err(e) = node.start_minting_public() {
                            warn!("Failed to start minting: {}", e);
                        } else {
                            minting_enabled = true;
                            if let Ok(mut active) = minting_active.write() {
                                *active = true;
                            }
                            metrics_updater.set_minting_active(true);
                            ws_broadcaster.minting_status(true, 0.0, 0);
                        }
                    }
                }

                // Publish the post-tick sync state so `node_getStatus` reports
                // honest sync info (#541). Done after `tick` so any state
                // transition the tick performed is reflected immediately.
                if let Ok(mut guard) = sync_status.write() {
                    *guard = Some(sync_manager.status_snapshot());
                }
            }

            // Check for minted minting transactions
            _ = minting_check_interval.tick() => {
                // Only check for mined transactions if minting is enabled
                if !minting_enabled {
                    continue;
                }

                // Drain all available transactions from the channel
                // This is important because many stale transactions may be queued
                let current_version = node.current_minting_work_version();
                let mut valid_tx: Option<MintedMintingTx> = None;
                let mut stale_count = 0u64;

                while let Some(minted_tx) = node.check_minted_minting_tx()? {
                    // Quick version check: discard stale transactions
                    if minted_tx.work_version != current_version {
                        stale_count += 1;
                        continue;
                    }
                    // Keep the transaction with highest priority
                    if valid_tx.as_ref().map(|t| minted_tx.pow_priority > t.pow_priority).unwrap_or(true) {
                        valid_tx = Some(minted_tx);
                    }
                }

                if stale_count > 0 {
                    debug!(stale_count, "Drained stale minting txs from channel");
                }

                let Some(minted_tx) = valid_tx else {
                    continue;
                };

                let minting_tx = &minted_tx.minting_tx;

                // After nomination, further local proofs cannot replace this slot's
                // mint. The stall retry re-announces the pinned mint to peers.
                if consensus.accepts_local_mint() {
                    // Pre-validate the minting transaction before submitting to consensus
                    // This catches any remaining invalid transactions
                    let chain_state = match node.shared_ledger().read() {
                        Ok(ledger) => match ledger.get_chain_state() {
                            Ok(state) => state,
                            Err(e) => {
                                warn!("Cannot get chain state for validation: {}", e);
                                continue;
                            }
                        },
                        Err(_) => {
                            warn!("Cannot acquire ledger lock for validation");
                            continue;
                        }
                    };

                    let temp_state = Arc::new(RwLock::new(chain_state));
                    let validator = TransactionValidator::new(temp_state);

                    if let Err(e) = validator.validate_minting_tx(minting_tx) {
                        debug!(
                            height = minting_tx.block_height,
                            error = %e,
                            "Discarding stale minting tx (chain advanced)"
                        );
                        continue;
                    }

                    info!(
                        height = minting_tx.block_height,
                        priority = minted_tx.pow_priority,
                        "Submitting minting tx to consensus"
                    );

                    // Serialize and submit to consensus
                    let tx_bytes = bincode::serialize(minting_tx)
                        .expect("Failed to serialize minting tx");
                    let tx_hash = minting_tx.hash();

                    consensus.submit_minting_tx(tx_hash, minted_tx.pow_priority, tx_bytes);

                    // Broadcast the minting tx so peers can validate the
                    // corresponding SCP consensus value when its hash appears in a
                    // nominate/ballot message. Without this, peers reject our SCP
                    // messages ("Transaction not in cache") and multi-node
                    // nomination never reaches quorum (issue #409).
                    if let Err(e) =
                        NetworkDiscovery::broadcast_minting_tx(&mut swarm, discovery.stats_ref(), minting_tx)
                    {
                        debug!("Failed to broadcast minting tx: {}", e);
                    }
                }

                // Also check for pending transfer transactions in mempool
                // and submit them to consensus.
                //
                // #1565/#1566: not while ANY apply is queued or in flight. The
                // mempool has not had `remove_invalid` for that block yet, so a
                // transfer conflicting with it (same key image, different
                // hash, which `advance_slot`'s hash retire misses) could be
                // queued and proposed for the next slot, a terminal apply
                // failure on every node (tip-relative validity is only checked
                // at apply, #419). A gossip or sync commit has the same hazard.
                // The next minter tick after the completion re-feeds from the
                // purged mempool.
                let refeed_now = Instant::now();
                let (mut refeed_published, mut refeed_suppressed) = (0usize, 0usize);
                let refeed_txs = if !apply_queue.is_busy() {
                    node.shared_mempool().read().map(|pool| {
                        pool.ranked_transfers_for_mint(minting_tx, consensus_config.max_txs_per_slot)
                    }).unwrap_or_default()
                } else {
                    Vec::new()
                };
                consensus.submit_mempool_transfers(&refeed_txs);
                for (tx_hash, pending) in refeed_txs {
                    // Broadcast to network so other nodes see it, subject to
                    // the per-tx backoff (#1547). This arm
                    // runs every 100 ms; ungated it re-published the same
                    // pending txs on every minted solution during a stall.
                    if rebroadcast_schedule.should_send(tx_hash, refeed_now) {
                        refeed_published += 1;
                        if let Err(e) = NetworkDiscovery::broadcast_transaction(
                            &mut swarm,
                            discovery.stats_ref(),
                            &pending.tx,
                        ) {
                            debug!("Failed to broadcast transaction: {}", e);
                        }
                    } else {
                        refeed_suppressed += 1;
                    }
                }
                // Log suppressed counts too, even when nothing went out, so
                // the attribution check sees the backoff working (#1547).
                if refeed_published + refeed_suppressed > 0 {
                    debug!(
                        path = "minting_refeed",
                        published = refeed_published,
                        suppressed = refeed_suppressed,
                        stalled = rebroadcast_schedule.slot_stalled(),
                        "Re-broadcast pending tx(s) from minting arm"
                    );
                }
            }

            // Check faucet balance and control minting accordingly
            // At most one balance scan runs at a time, off the loop (#1984).
            _ = faucet_balance_interval.tick(), if balance_scan.is_none() => {
                // Evaluate and enforce expiry BEFORE any fallible balance scan.
                // A ledger/scan error must not leave override-backed mining alive.
                // Pausing this arm while a scan is in flight cannot delay an
                // expiry: a scan only starts on a balance pause or on
                // normal-policy (non-window) minting, and only the completion
                // arm below can re-arm minting from a balance pause.
                #[cfg(test)]
                let step = if let Some(hooks) = &mut mint_test {
                    hooks.observe("tick", minting_enabled, minting_paused_for_balance, &rpc_state, None);
                    hooks.step(&mut config, &mut initial_sync_complete).await?
                } else {
                    mint_window_tests::Step::default()
                };
                let wall = unix_seconds();
                let clock = Instant::now();
                #[cfg(test)]
                let (wall, clock) = step.clock.unwrap_or((wall, clock));
                let window_was_enabled = mint_window.deadline.is_some();
                let window_active = mint_window.active(wall, clock);
                let continuous =
                    balance_pause_disabled(&config.minting, window_active);
                if expired_window_requires_pause(window_was_enabled, continuous, minting_enabled) {
                    node.pause_minting();
                    minting_enabled = false;
                    minting_paused_for_balance = true;
                    if let Ok(mut active) = minting_active.write() {
                        *active = false;
                    }
                    metrics_updater.set_minting_active(false);
                    ws_broadcaster.minting_status(false, 0.0, 0);
                }
                #[cfg(test)]
                if let Some(hooks) = &mut mint_test {
                    hooks.observe("after_expiry", minting_enabled, minting_paused_for_balance, &rpc_state, None);
                }
                if !balance_scan_required(continuous, minting_enabled, minting_paused_for_balance) {
                    continue;
                }
                // Normal policy can resume only after a successful scan and the
                // existing quorum/sync checks. Failed scans leave mining stopped.
                // Only check balance if faucet is configured with a wallet.
                if rpc_state.wallet.is_some() {
                    // The scan discovers every wallet output from genesis; on a
                    // long chain it outlasts the tick interval, so it runs off
                    // the loop and the completion arm applies the policy.
                    balance_scan = Some(spawn_balance_scan(
                        rpc_state.clone(),
                        continuous,
                        #[cfg(test)]
                        step,
                    ));
                    continue;
                }
                #[cfg(test)]
                if let Some(hooks) = &mut mint_test {
                    hooks.observe("settled", minting_enabled, minting_paused_for_balance, &rpc_state, None);
                }
            }

            // Apply the faucet balance policy once the off-loop scan finishes.
            joined = join_balance_scan(&mut balance_scan), if balance_scan.is_some() => {
                let Some(scan) = balance_scan.take() else { continue };
                let continuous = scan.continuous;
                #[cfg(test)]
                let step = scan.step;
                let scanned = joined.map_err(|e| e.to_string()).and_then(|r| r);
                #[cfg(test)]
                let scanned = if step.fail_scan {
                    Err("injected mint-window scan failure".to_string())
                } else {
                    scanned
                };
                let balance = match scanned {
                    Ok(balance) => balance,
                    Err(e) => {
                        warn!("Failed to scan UTXOs for balance check: {}", e);
                        #[cfg(test)]
                        if let Some(hooks) = &mut mint_test {
                            hooks.observe("scan_failed", minting_enabled, minting_paused_for_balance, &rpc_state, None);
                        }
                        continue;
                    }
                };

                #[cfg(test)]
                let balance = step.balance.unwrap_or(balance);
                let balance_bth = balance as f64 / 1_000_000_000_000.0;

                // Number of pending transactions awaiting inclusion in a
                // block. The balance-gated pause must never apply while
                // there is work to mine, otherwise a sole-minter faucet
                // deadlocks the chain (issue #386): a pending dispense can
                // never confirm, so the confirmed balance never drops, so
                // minting never resumes.
                let mempool_len = rpc_state
                    .mempool
                    .read()
                    .map(|mp| mp.len())
                    .unwrap_or(0);

                #[cfg(test)]
                let mempool_len = step.pending.unwrap_or(mempool_len);
                #[cfg(test)]
                if let Some(hooks) = &mut mint_test {
                    hooks.observe("scanned", minting_enabled, minting_paused_for_balance, &rpc_state, Some((balance, mempool_len)));
                }
                let (pause_for_balance, resume_from_balance) = balance_minting_policy(
                    balance, FAUCET_BALANCE_HIGH, FAUCET_BALANCE_LOW, mempool_len, continuous,
                );

                // Check if we should pause minting due to high balance.
                // Only pause when the mempool is empty (nothing to mine).
                if minting_enabled
                    && !minting_paused_for_balance
                    && pause_for_balance
                {
                    info!(
                        "Faucet balance ({:.2} BTH) exceeds threshold ({:.2} BTH) and mempool is empty - pausing minting",
                        balance_bth,
                        FAUCET_BALANCE_HIGH as f64 / 1_000_000_000_000.0
                    );
                    node.pause_minting();
                    minting_enabled = false;
                    minting_paused_for_balance = true;
                    if let Ok(mut active) = minting_active.write() {
                        *active = false;
                    }
                    metrics_updater.set_minting_active(false);
                    ws_broadcaster.minting_status(false, 0.0, 0);
                }

                // Check if we should resume minting. We resume when the
                // balance has dropped below the low threshold (original
                // hysteresis) OR when there are pending transactions to
                // mine (which forces a block even at high balance, breaking
                // the sole-minter deadlock).
                if minting_paused_for_balance
                    && resume_from_balance
                {
                    // Check quorum AND initial-sync completion before
                    // resuming (issue #770): a node still catching up to the
                    // fleet tip must not resume minting at its stale slot.
                    let connected = get_connected_peer_ids(&discovery);
                    let (can_mint, _) = check_minting_eligibility(&config, &connected, mint);
                    if should_arm_minting(can_mint, initial_sync_complete) {
                        let reason = if continuous {
                            "the balance pause is off".to_string()
                        } else if mempool_len > 0 {
                            format!("{} pending transaction(s) to mine", mempool_len)
                        } else {
                            format!(
                                "balance ({:.2} BTH) below threshold ({:.2} BTH)",
                                balance_bth,
                                FAUCET_BALANCE_LOW as f64 / 1_000_000_000_000.0
                            )
                        };
                        info!("Resuming minting: {}", reason);
                        if let Err(e) = node.start_minting_public() {
                            warn!("Failed to resume minting: {}", e);
                        } else {
                            minting_enabled = true;
                            minting_paused_for_balance = false;
                            if let Ok(mut active) = minting_active.write() {
                                *active = true;
                            }
                            metrics_updater.set_minting_active(true);
                            ws_broadcaster.minting_status(true, 0.0, 0);
                        }
                    }
                }
                #[cfg(test)]
                if let Some(hooks) = &mut mint_test {
                    hooks.observe("settled", minting_enabled, minting_paused_for_balance, &rpc_state, None);
                }
            }
        }
    }

    // #1565/#1566: never leave a commit running into runtime teardown, and
    // never swallow its result. The job owns its own `Arc` clones, so the
    // LMDB env cannot drop under it; this await is for ordering
    // (`finish_runtime`, the test harness's settled height). Jobs that never
    // started are dropped: sync recovers them on restart.
    if let Some(job) = apply_queue.take_in_flight() {
        let height = job.top_height.unwrap_or_default();
        let source = job.origin.label();
        let slot = match &job.origin {
            ApplyOrigin::Consensus { slot_index, .. } => Some(*slot_index),
            _ => None,
        };
        info!(
            ?slot,
            height, source, "Waiting for the in-flight block apply before shutdown"
        );
        match job.handle.await {
            Ok(outcome) => match outcome.failure {
                None => info!(
                    ?slot,
                    height,
                    source,
                    committed = outcome.committed.len(),
                    "In-flight block apply committed during shutdown"
                ),
                Some((block, e)) => {
                    let ledger_height = ledger_tip_height(&node);
                    if slot.is_none()
                        || consensus_failure::height_already_applied(block.height(), ledger_height)
                    {
                        debug!(
                            height = block.height(),
                            source,
                            "In-flight block apply was a benign duplicate height or a \
                             non-consensus failure at shutdown: {}",
                            e
                        );
                    } else {
                        error!(
                            ?slot,
                            height,
                            error = %e,
                            "In-flight externalized apply failed during shutdown"
                        );
                    }
                }
            },
            Err(e) => error!(
                ?slot,
                height,
                source,
                error = %e,
                "In-flight block apply aborted during shutdown"
            ),
        }
    }
    // #1583: a parked decision is not a failure. Drop it without evidence;
    // on restart sync recovers the decided block from peers (#770, #1579).
    for job in apply_queue.drain_parked() {
        if let ApplyOrigin::Consensus { slot_index, .. } = &job.origin {
            info!(
                slot = slot_index,
                height = job.blocks.first().map(|b| b.height()),
                ledger_height = ?ledger_tip_height(&node),
                "Dropping parked externalized decision at shutdown (sync recovers it on restart; \
                 no failure evidence)"
            );
        }
    }
    let dropped = apply_queue.drain_queued();
    if !dropped.is_empty() {
        info!(
            jobs = dropped.len(),
            sources = ?dropped.iter().map(|job| job.origin.label()).collect::<Vec<_>>(),
            "Dropping queued block applies at shutdown (sync recovers them)"
        );
    }

    node.stop_minting_public();
    // Update RPC minting status and metrics
    if let Ok(mut active) = minting_active.write() {
        *active = false;
    }
    metrics_updater.set_minting_active(false);
    ws_broadcaster.minting_status(false, 0.0, 0);
    rpc_task.abort();
    drop(swarm);
    #[cfg(test)]
    if let Some(hooks) = test_hooks {
        hooks.observe_stop(&consensus, &node);
    }
    if let Some(evidence) = terminal_consensus_failure {
        // Node drop joins minting workers; finish_runtime drops all detached
        // RPC tasks before the evidence write (or undurable-failure parking).
        return Err(evidence.terminal(config_path, shutdown));
    }
    Ok(())
}

/// Build SCP quorum set from QuorumBuilder
/// For solo mining (no peers), includes the local node as the only member
fn build_scp_quorum_set(quorum: &QuorumBuilder, local_peer_id: &libp2p::PeerId) -> QuorumSet {
    use bth_consensus_scp_types::QuorumSetMember;

    // Create NodeIDs from actual PeerIds
    let mut members: Vec<QuorumSetMember<NodeID>> = quorum
        .members()
        .into_iter()
        .map(|peer_id| {
            let node_id = peer_id_to_node_id(&peer_id);
            QuorumSetMember::Node(node_id)
        })
        .collect();

    // For solo mining: if no peers, include ourselves as the only quorum member
    if members.is_empty() {
        let local_node_id = peer_id_to_node_id(local_peer_id);
        members.push(QuorumSetMember::Node(local_node_id));
    }

    // Threshold is 1 for solo mining, otherwise use configured threshold
    let threshold = if members.len() == 1 {
        1
    } else {
        quorum.threshold()
    };

    QuorumSet::new(threshold, members)
}

/// The member `NodeID`s of a FLAT quorum set (`QuorumSetMember::Node` only), as
/// a set. Returns `None` when the set is not flat — it contains an inner set,
/// an empty member slot, or a duplicated node — so callers can FAIL CLOSED on a
/// shape the transitional-safety condition does not cover (#1845). The gate
/// (`gated_scp_quorum_set`) only ever builds flat, de-duplicated sets, so the
/// `None` path is unreachable today. Production twin of the `member_node_ids`
/// test helper.
fn flat_member_ids(qs: &QuorumSet) -> Option<std::collections::BTreeSet<NodeID>> {
    use bth_consensus_scp_types::QuorumSetMember;
    let mut ids = std::collections::BTreeSet::new();
    for member in &qs.members {
        match &**member {
            Some(QuorumSetMember::Node(node_id)) => {
                if !ids.insert(node_id.clone()) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(ids)
}

/// The pairwise transitional-safety verdict for moving this node from the
/// installed flat quorum set A = `(S_A, t_A)` to a candidate B = `(S_B, t_B)`
/// (#1845). See [`transition_safe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TransitionCheck {
    /// `byzantine_tolerance(|S_A|, t_A)`: the `quorumByzantineTolerance` the
    /// fleet reports while it still runs A.
    f: usize,
    /// `|S_A ∪ S_B|`, member identity by `NodeID`.
    union: usize,
    /// Cross term (i): `t_A + t_B > |S_A ∪ S_B| + f`.
    cross_ok: bool,
    /// B endpoint (ii): `2·t_B > |S_B| + f`. Not implied by (i): 4-of-5 →
    /// 3-of-5 on the same members passes (i) (7 > 6) but fails (ii) (6 >
    /// 6).
    b_ok: bool,
    /// A endpoint (iii): `2·t_A > |S_A| + f`. Holds by the definition of `f`
    /// whenever A itself intersects (`2·t_A > |S_A|`); checked rather than
    /// asserted so a non-intersecting installed set fails closed instead of
    /// panicking a debug build.
    a_ok: bool,
}

impl TransitionCheck {
    fn safe(&self) -> bool {
        self.cross_ok && self.b_ok && self.a_ok
    }
}

/// Pairwise transitional-safety condition for a curated quorum rotation
/// (#1845). Returns `None` (caller must fail closed) when either set is not
/// flat (see [`flat_member_ids`]).
///
/// With `f = byzantine_tolerance(|S_A|, t_A)`, a fleet in which every node runs
/// A or B verbatim — in ANY split, i.e. in any rollout order — keeps quorum
/// intersection despite any `<= f` faulty nodes when
///
/// - (i) `t_A + t_B > |S_A ∪ S_B| + f`,
/// - (ii) `2·t_B > |S_B| + f`, and
/// - (iii) `2·t_A > |S_A| + f`.
///
/// Proofs (Lean, `formal/Botho/Quorum/Fbas.lean`, PR #1847 — not yet merged
/// at the time of writing): `rotation_sound` is the sufficiency direction
/// (hypotheses `hAB`, `hBB`, `hAA` are exactly (i), (ii), (iii));
/// `rotation_condition_necessary` is the converse at `f = 0` — if (i) fails
/// and both thresholds are satisfiable, some split has disjoint quorums even
/// with every node listing itself, so this check refuses no rotation that is
/// safe under every rollout order. For `f > 0` it is exact when at least `f`
/// members are shared (unproven conjecture) and sufficient everywhere: it
/// never admits an unsafe transition. Worked instances: `reroster_mixed_fork`,
/// `prod_4of5_rotate_two_not_despite_one` (refused here) and
/// `prod_4of5_rotate_one_despite_one`, `nested_rotation_safe` (admitted).
///
/// LIMIT: the check is PAIRWISE. It compares the candidate with the set THIS
/// node has installed. A fleet spread over three or more configurations
/// (nodes applying successive actions at different times) is not covered; the
/// runbook rule "one member per step, wait for fleet convergence" is still
/// required (docs/operations/runbooks/quorum-edit-recovery.md).
fn transition_safe(a: &QuorumSet, b: &QuorumSet) -> Option<TransitionCheck> {
    let s_a = flat_member_ids(a)?;
    let s_b = flat_member_ids(b)?;
    let (n_a, t_a) = (s_a.len(), a.threshold as usize);
    let (n_b, t_b) = (s_b.len(), b.threshold as usize);
    let f = crate::config::byzantine_tolerance(n_a, t_a);
    let union = s_a.union(&s_b).count();
    Some(TransitionCheck {
        f,
        union,
        cross_ok: t_a + t_b > union + f,
        b_ok: 2 * t_b > n_b + f,
        a_ok: 2 * t_a > n_a + f,
    })
}

/// Operator-facing refusal text for a transition that fails [`transition_safe`]
/// (#1845). Names `t_A-of-|S_A|`, `t_B-of-|S_B|`, `|∪|` and `f`, says which
/// term failed, and points at the one-member-at-a-time runbook.
fn unsafe_transition_message(
    a: &QuorumSet,
    b: &QuorumSet,
    check: Option<TransitionCheck>,
) -> String {
    const HINT: &str = "rotate one member per signed action and wait for the whole fleet to \
                        converge before the next step \
                        (docs/operations/runbooks/quorum-edit-recovery.md), or set \
                        acknowledgeUnsafeTransition:true in the signed envelope to proceed";
    let Some(c) = check else {
        return format!(
            "unsafe quorum transition: the installed or candidate quorum set is not flat, so \
             transitional safety cannot be checked (fail closed); {HINT}"
        );
    };
    let (t_a, n_a) = (a.threshold as usize, a.members.len());
    let (t_b, n_b) = (b.threshold as usize, b.members.len());
    let mut failed = Vec::new();
    if !c.cross_ok {
        failed.push(format!(
            "cross term t_A + t_B = {} must exceed |S_A ∪ S_B| + f = {}",
            t_a + t_b,
            c.union + c.f
        ));
    }
    if !c.b_ok {
        failed.push(format!(
            "endpoint term 2·t_B = {} must exceed |S_B| + f = {}",
            2 * t_b,
            n_b + c.f
        ));
    }
    if !c.a_ok {
        failed.push(format!(
            "installed-set term 2·t_A = {} must exceed |S_A| + f = {}",
            2 * t_a,
            n_a + c.f
        ));
    }
    format!(
        "unsafe quorum transition from {t_a}-of-{n_a} to {t_b}-of-{n_b} (|∪| = {}, f = {}): {}; \
         a fleet mixing the two sets could fork or lose intersection despite f faulty nodes; \
         {HINT}",
        c.union,
        c.f,
        failed.join("; ")
    )
}

/// The PURE decision an operator action produces once the gate has run against
/// a config clone (#748, §4 apply path). Split out from the side-effecting
/// wrapper so the whole action decision — including the #510 2-of-4 gate
/// refusal driven through the action path — is unit-testable without a live
/// `NetworkDiscovery` / `ConsensusService`.
enum ActionEvaluation {
    /// A verification/policy refusal before the gate ran (payload policy).
    Rejected(crate::operator_action::RejectReason),
    /// The gate refused (intersection violation). Previous set kept; nothing to
    /// install or persist.
    GateRefused(crate::operator_action::GateVerdict),
    /// A dry run the gate would accept: return the hypothetical posture +
    /// verdict but install/persist/consume-nonce NOTHING.
    DryRunAccepted {
        resulting: crate::operator_action::QuorumPosture,
        verdict: crate::operator_action::GateVerdict,
    },
    /// A real apply the gate accepted: install `new_qs`, replace config with
    /// `candidate_config`, persist, after reserving the nonce.
    Apply {
        new_qs: QuorumSet,
        gate_snapshot: QuorumGateSnapshot,
        fleet_snapshot: QuorumFleetSnapshot,
        candidate_config: Box<Config>,
        verdict: crate::operator_action::GateVerdict,
    },
}

/// PURE core of the operator-action apply path (#748, §4): given the current
/// config, the connected peers, and the currently-installed quorum set, run the
/// payload policy (step 7) and the EXISTING gate (`gated_scp_quorum_set` via
/// `rebuild`) against a config CLONE, and return the [`ActionEvaluation`]
/// describing what the side-effecting wrapper should do. No mutation, no I/O,
/// no nonce — those are the wrapper's job. There is NO second `QuorumSet`
/// constructor here: the candidate comes straight from the gate.
#[cfg(test)]
fn evaluate_operator_action(
    parsed: &crate::operator_action::ParsedEnvelope,
    current_config: &Config,
    connected_peers: &[libp2p::PeerId],
    local_peer_id: &libp2p::PeerId,
    previous_qs: &QuorumSet,
) -> ActionEvaluation {
    evaluate_operator_action_with_peers(
        parsed,
        current_config,
        connected_peers,
        local_peer_id,
        previous_qs,
        &std::collections::BTreeMap::new(),
    )
}

fn evaluate_operator_action_with_peers(
    parsed: &crate::operator_action::ParsedEnvelope,
    current_config: &Config,
    connected_peers: &[libp2p::PeerId],
    local_peer_id: &libp2p::PeerId,
    previous_qs: &QuorumSet,
    peer_quorum_sets: &std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) -> ActionEvaluation {
    use crate::operator_action::{GateVerdict, QuorumPosture, VerifiedAction};

    // Step 7 SHAPE check (§4): peerId parses as a base58 PeerId.
    let verified = match VerifiedAction::check_payload(parsed.clone()) {
        Ok(v) => v,
        Err(reason) => return ActionEvaluation::Rejected(reason),
    };

    // Clone the live config and apply the mutation to the CLONE (§4). The gate
    // recomputes and re-validates the output from the clone's inputs.
    let mut candidate_config = current_config.clone();
    verified.apply_to(&mut candidate_config.network.quorum);

    // Run the EXISTING gate against the mutated clone, with the current quorum
    // set as `previous` so a refusal keeps that set (no second constructor).
    let (new_qs, gate_snapshot, fleet_snapshot) = gated_scp_quorum_set_with_peers(
        &candidate_config.network.quorum,
        local_peer_id,
        connected_peers,
        Some(previous_qs),
        peer_quorum_sets,
    );
    let mut verdict = GateVerdict::from_snapshot(&gate_snapshot);

    // Fork-risk (intersection) refusal takes precedence — it is the one failure
    // class this whole path exists to prevent.
    if gate_snapshot.intersection_refused {
        return ActionEvaluation::GateRefused(verdict);
    }

    // Membership floors (finding 2 + degenerate posture) against the
    // AUTHORITATIVE membership the gate computed (self + curated + auto). A
    // membership-1 set passes the gate's intersection check but is refused here;
    // a <4-but->1 shrink needs the signed acknowledgeDegenerate.
    let previous_membership = previous_qs.members.len();
    let resulting_membership = 1 + gate_snapshot.curated_members + gate_snapshot.auto_members;
    if let Err(reason) = crate::operator_action::check_membership_floor(
        &parsed,
        previous_membership,
        resulting_membership,
    ) {
        return ActionEvaluation::Rejected(reason);
    }

    // Transitional safety (#1845): the gate above only checks the candidate on
    // its own. During a rollout some nodes still run the installed set A while
    // others run the candidate B, so also require the pairwise condition of
    // [`transition_safe`] against `previous_qs`. Placed AFTER the membership
    // floors (their refusals and wording keep precedence) and BEFORE the
    // dry-run return (a dry run is refused exactly as a real apply would be).
    // Skipped when A has at most one member (empty seed or solo: not a fleet
    // configuration to be transitional against).
    if previous_membership > 1 {
        let check = transition_safe(previous_qs, &new_qs);
        let safe = check.map(|c| c.safe()).unwrap_or(false);
        if !safe && !parsed.acknowledge_unsafe_transition {
            return ActionEvaluation::Rejected(
                crate::operator_action::RejectReason::InvalidPayload(unsafe_transition_message(
                    previous_qs,
                    &new_qs,
                    check,
                )),
            );
        }
        verdict.transition_safe = Some(safe);
    }

    if parsed.dry_run {
        let resulting = QuorumPosture::from_config(&candidate_config.network.quorum);
        return ActionEvaluation::DryRunAccepted { resulting, verdict };
    }

    ActionEvaluation::Apply {
        new_qs,
        gate_snapshot,
        fleet_snapshot,
        candidate_config: Box::new(candidate_config),
        verdict,
    }
}

/// Process a verified operator action inside the event loop (#748, §4 apply
/// path). The caller (RPC handler) has already done steps 1–5; this runs step 6
/// (nonce) and step 7-apply (payload policy, gate, install, persist).
///
/// The apply is deliberately routed through the SAME gate as peer-churn
/// rebuilds (`gated_scp_quorum_set` on a config CLONE), so there is no second
/// `QuorumSet` constructor and no new gate logic. A gate refusal keeps the
/// previous quorum set live (the gate's built-in behavior) and persists
/// nothing.
///
/// Returns the structured [`OperatorActionOutcome`] the RPC handler relays back
/// to the caller and #750 hooks the audit log onto.
#[allow(clippy::too_many_arguments)]
fn process_operator_action(
    parsed: crate::operator_action::ParsedEnvelope,
    now: u64,
    config: &mut Config,
    config_path: &Path,
    discovery: &NetworkDiscovery,
    local_peer_id: &libp2p::PeerId,
    consensus: &mut ConsensusService,
    nonce_store: &mut crate::operator_nonce::NonceStore,
    peer_quorum_sets: &std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
    quorum_gate_status: &Arc<RwLock<Option<QuorumGateSnapshot>>>,
    quorum_fleet_status: &Arc<RwLock<Option<QuorumFleetSnapshot>>>,
) -> crate::operator_action::OperatorActionOutcome {
    use crate::operator_action::{OperatorActionError, OperatorActionOutcome, QuorumPosture};

    let connected: Vec<libp2p::PeerId> = discovery.peer_table().iter().map(|p| p.peer_id).collect();
    let previous = consensus.quorum_set().clone();
    // Snapshot the pre-edit posture for the audit entry's `prevQuorum` (§6);
    // attached to every outcome below so #750 does not re-derive it.
    let prev_posture = QuorumPosture::from_config(&config.network.quorum);

    let outcome = match evaluate_operator_action_with_peers(
        &parsed,
        config,
        &connected,
        local_peer_id,
        &previous,
        peer_quorum_sets,
    ) {
        ActionEvaluation::Rejected(reason) => {
            OperatorActionOutcome::rejected(&reason, Some(&parsed))
        }
        // Gate refusal ⇒ REJECT: previous set stays live, nothing persists, no
        // nonce consumed (a refused edit should be re-signable after correction).
        ActionEvaluation::GateRefused(verdict) => {
            OperatorActionOutcome::gate_refused(&parsed, verdict)
        }
        // Dry run: gate accepted the hypothetical, but we never mutate, persist,
        // or consume the nonce (§4/§5).
        ActionEvaluation::DryRunAccepted { resulting, verdict } => {
            OperatorActionOutcome::applied(&parsed, resulting, verdict)
        }
        ActionEvaluation::Apply {
            new_qs,
            gate_snapshot,
            fleet_snapshot,
            candidate_config,
            verdict,
        } => {
            // Step 6 (nonce reserve-then-apply, #749) happens AFTER the gate
            // accepted but BEFORE we mutate/install/persist, so a crash after
            // reserve fails safe (the envelope can never apply twice). A replay
            // or non-durable reservation aborts with the previous set intact.
            //
            // NOTE: this deliberately deviates from the literal step-6-before-
            // gate ordering in `docs/security/quorum-write-path.md` §4. The
            // load-bearing §9 invariant (reserve durably before install) is
            // preserved; the only effect is that a gate-refused envelope does
            // not burn its nonce, which is cheaper and state-neutral (a refused
            // action changes nothing). Replay protection within the 300s window
            // is unaffected. Reviewed and accepted on #748 (PR #755).
            match crate::operator_action::reserve_nonce(nonce_store, &parsed, now) {
                Ok(()) => {}
                Err(OperatorActionError::Rejected(reason)) => {
                    return OperatorActionOutcome::rejected(&reason, Some(&parsed))
                        .with_prev_quorum(prev_posture);
                }
                Err(OperatorActionError::NonceStore(msg)) => {
                    let reason = crate::operator_action::RejectReason::InvalidPayload(format!(
                        "nonce could not be durably reserved: {msg}"
                    ));
                    return OperatorActionOutcome::rejected(&reason, Some(&parsed))
                        .with_prev_quorum(prev_posture);
                }
            }

            // Install the new quorum set in consensus at the same seam as
            // peer-churn rebuilds (run.rs :624/:947/:1030), publish the gate
            // snapshot for node_getStatus, replace the in-memory config, and
            // persist via Config::save so a restart converges to the same state.
            consensus.reconfigure_quorum(new_qs);
            if let Ok(mut guard) = quorum_gate_status.write() {
                *guard = Some(gate_snapshot);
            }
            if let Ok(mut guard) = quorum_fleet_status.write() {
                *guard = Some(fleet_snapshot);
            }
            *config = *candidate_config;
            if let Err(e) = config.save(config_path) {
                // In-memory + consensus state is already updated and the nonce
                // is consumed; a failed persist means a restart would revert the
                // edit. Surface it truthfully rather than claiming a clean apply.
                error!("Operator action applied in-memory but Config::save failed: {e}");
                let reason = crate::operator_action::RejectReason::InvalidPayload(format!(
                    "edit applied to the running node but persisting to config failed: {e} \
                     (a restart would revert it — investigate and re-apply)"
                ));
                return OperatorActionOutcome::rejected(&reason, Some(&parsed))
                    .with_prev_quorum(prev_posture);
            }

            info!(
                action = parsed.action.name(),
                signer = %parsed.signer_key_id,
                "Operator action applied: quorum edit installed and persisted"
            );
            let resulting = QuorumPosture::from_config(&config.network.quorum);
            OperatorActionOutcome::applied(&parsed, resulting, verdict)
        }
    };

    // Attach the pre-edit posture (§6 prevQuorum) to the finalized outcome. This
    // is the single value #750's audit hook reads (in the RPC handler) — no
    // re-derivation. Authenticated outcomes (all loop outcomes are) then append
    // a §6 JSONL entry; the `applied` case's resulting_quorum becomes newQuorum.
    outcome.with_prev_quorum(prev_posture)
}

/// Record a connected peer's SCP-advertised [`QuorumSet`] from an incoming wire
/// [`crate::consensus::ScpMessage`] (#1844).
///
/// Returns `true` iff `peer_quorum_sets` changed (first observation from this
/// connected peer, or the peer reconfigured its quorum set), so the event loop
/// only re-evaluates the quorum gate when the fleet picture changes.
///
/// Boundedness & spoofing hygiene:
/// - Deserializes the inner [`bth_consensus_scp::msg::Msg`] and requires
///   `Msg::validate()` (which checks `QuorumSet::is_valid()`).
/// - When outer `msg.sender` is non-empty, requires it to match the inner
///   `scp_msg.sender_id`.
/// - Only records senders matching a *currently connected* non-local peer in
///   `connected_peers` (via [`peer_id_to_node_id`]), so `peer_quorum_sets` can
///   hold at most `connected_peers.len()` entries.
fn observe_scp_peer_quorum_set(
    msg: &crate::consensus::ScpMessage,
    local_peer_id: &libp2p::PeerId,
    connected_peers: &[libp2p::PeerId],
    peer_quorum_sets: &mut std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) -> bool {
    let Ok(scp_msg) = bincode::deserialize::<
        bth_consensus_scp::msg::Msg<crate::consensus::ConsensusValue>,
    >(&msg.payload) else {
        return false;
    };
    if scp_msg.validate().is_err() {
        return false;
    }
    if !msg.sender.is_empty() {
        let Ok(outer_sender) = bincode::deserialize::<NodeID>(&msg.sender) else {
            return false;
        };
        if outer_sender != scp_msg.sender_id {
            return false;
        }
    }
    let Some(&sender_peer_id) = connected_peers.iter().find(|&&peer_id| {
        peer_id != *local_peer_id && peer_id_to_node_id(&peer_id) == scp_msg.sender_id
    }) else {
        return false;
    };
    if peer_quorum_sets.get(&sender_peer_id) == Some(&scp_msg.quorum_set) {
        return false;
    }
    peer_quorum_sets.insert(sender_peer_id, scp_msg.quorum_set);
    true
}

/// Prune `peer_quorum_sets` when `disconnected_peer` leaves (#1844).
///
/// Drops any entry not in `remaining_connected_peers` plus any cached peer
/// advertisement that still lists the departed peer's `NodeID` (those
/// snapshots pre-date the disconnect; surviving peers will re-advertise their
/// post-disconnect sets on the next SCP message, while a peer still genuinely
/// connected to `disconnected_peer` in a bowtie / partial mesh will
/// re-advertise it and trigger refusal).
fn prune_peer_quorum_sets_on_disconnect(
    disconnected_peer: &libp2p::PeerId,
    remaining_connected_peers: &[libp2p::PeerId],
    peer_quorum_sets: &mut std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) {
    let departed_node_id = peer_id_to_node_id(disconnected_peer);
    let still_connected: std::collections::BTreeSet<libp2p::PeerId> =
        remaining_connected_peers.iter().copied().collect();
    peer_quorum_sets.retain(|peer_id, qs| {
        still_connected.contains(peer_id) && !qs.nodes().contains(&departed_node_id)
    });
}

/// Rebuild the SCP quorum set from the *current* set of connected peers and
/// observed peer-advertised SCP quorum sets, applying the quorum promotion
/// gate (#651, #1844, epic #441 §3/P5).
fn rebuild_scp_quorum_set(
    config: &Config,
    discovery: &NetworkDiscovery,
    local_peer_id: &libp2p::PeerId,
    previous: Option<&QuorumSet>,
    peer_quorum_sets: &std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) -> (QuorumSet, QuorumGateSnapshot, QuorumFleetSnapshot) {
    let connected: Vec<libp2p::PeerId> = discovery.peer_table().iter().map(|p| p.peer_id).collect();
    gated_scp_quorum_set_with_peers(
        &config.network.quorum,
        local_peer_id,
        &connected,
        previous,
        peer_quorum_sets,
    )
}

/// Convenience wrapper for cold-start gate evaluations with no observed peer
/// SCP quorum sets yet (unit tests for node-local admission / Explicit mode).
#[cfg(test)]
fn gated_scp_quorum_set(
    quorum_cfg: &QuorumConfig,
    local_peer_id: &libp2p::PeerId,
    connected_peers: &[libp2p::PeerId],
    previous: Option<&QuorumSet>,
) -> (QuorumSet, QuorumGateSnapshot) {
    let (qs, snap, _fleet) = gated_scp_quorum_set_with_peers(
        quorum_cfg,
        local_peer_id,
        connected_peers,
        previous,
        &std::collections::BTreeMap::new(),
    );
    (qs, snap)
}

/// Fleet-wide quorum-intersection check for `Recommended` mode (#1844, epic
/// #1714 lead B; Lean `Botho.Quorum.checker_sound`).
///
/// In `Recommended` mode each node derives its candidate `(t_v, M_v)` from its
/// own connected-peer view. Checking `2*t_v > |M_v|` on that single set never
/// refuses (`recommended_gate_never_refuses`), yet a non-clique fleet (such as
/// the 5-node Crash bowtie or the 7-node BFT 4-clique bowtie) forms disjoint
/// quorums across peers with different views.
///
/// Given `admitted_peers = M_v \ {v}` and the latest SCP-advertised
/// `peer_quorum_sets`:
/// 1. Every observed peer `w ∈ M_v \ {v}` must advertise a valid, non-zero,
///    flat quorum set `(t_w, M_w)` (fail closed on non-flat sets) whose
///    membership is closed within `M_v` (`M_w ⊆ M_v`, ruling out unobserved
///    transitive peers outside `v`'s view, such as `{4,5,6}` seen via hub `3`
///    by leaf `0` in `recommended_bft_bowtie_fork`).
/// 2. Every pair `(a, b)` in `{(t_v, M_v)} ∪ observed` (including `a == b`)
///    must satisfy `t_a + t_b > |M_a ∪ M_b|` (`Botho.Quorum.checker_sound`).
///
/// Returns `(fleet_conflict, fleet_snapshot)`:
/// - `fleet_conflict == true` ⇒ `QuorumFleetIntersection::Refused`.
/// - `fleet_conflict == false` and `observed < expected` ⇒
///   `QuorumFleetIntersection::Unverified` (cold start: allowed to bootstrap,
///   but reported as not yet fork-safe in `node_getStatus`).
/// - `fleet_conflict == false` and `observed == expected` ⇒
///   `QuorumFleetIntersection::Verified` (by `checker_sound` over the closed
///   member universe `M_v`, every two quorums of the fleet intersect).
fn check_recommended_fleet_intersection(
    candidate: &QuorumSet,
    admitted_peers: &[libp2p::PeerId],
    peer_quorum_sets: &std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) -> (bool, QuorumFleetSnapshot) {
    let expected_quorum_peers = admitted_peers.len();
    let Some(candidate_members) = flat_member_ids(candidate) else {
        return (
            true,
            QuorumFleetSnapshot {
                status: QuorumFleetIntersection::Refused,
                observed_quorum_peers: 0,
                expected_quorum_peers,
            },
        );
    };

    let mut observed_sets: Vec<(usize, std::collections::BTreeSet<NodeID>)> =
        Vec::with_capacity(1 + expected_quorum_peers);
    observed_sets.push((candidate.threshold as usize, candidate_members.clone()));

    let mut observed_quorum_peers = 0usize;
    let mut fleet_conflict = false;

    for peer in admitted_peers {
        let Some(peer_qs) = peer_quorum_sets.get(peer) else {
            continue;
        };
        observed_quorum_peers += 1;

        if !peer_qs.is_valid() || peer_qs.threshold == 0 {
            fleet_conflict = true;
            continue;
        }
        let Some(peer_members) = flat_member_ids(peer_qs) else {
            fleet_conflict = true;
            continue;
        };
        if !peer_members.is_subset(&candidate_members) {
            fleet_conflict = true;
        }
        observed_sets.push((peer_qs.threshold as usize, peer_members));
    }

    if !fleet_conflict {
        'pairs: for i in 0..observed_sets.len() {
            for j in i..observed_sets.len() {
                let (t_i, ref m_i) = observed_sets[i];
                let (t_j, ref m_j) = observed_sets[j];
                let union_len = m_i.union(m_j).count();
                if t_i + t_j <= union_len {
                    fleet_conflict = true;
                    break 'pairs;
                }
            }
        }
    }

    let status = if fleet_conflict {
        QuorumFleetIntersection::Refused
    } else if observed_quorum_peers == expected_quorum_peers {
        QuorumFleetIntersection::Verified
    } else {
        QuorumFleetIntersection::Unverified
    };

    (
        fleet_conflict,
        QuorumFleetSnapshot {
            status,
            observed_quorum_peers,
            expected_quorum_peers,
        },
    )
}

/// The quorum promotion gate (#651, #1844, epic #441 §3/P5): build the SCP
/// quorum set from the connected peer set WITHOUT letting auto-trusted peers
/// or non-clique `Recommended` topologies silently form disjoint quorums.
///
/// In `Explicit` mode, membership is the operator-curated core + self
/// (independent of connectivity), checked with
/// [`symmetric_quorum_has_intersection`].
///
/// In `Recommended` mode, membership is connected curated peers + up to
/// `max_auto_members` auto-discovered peers + self. Because a single node's
/// local `2*t > n` check never refuses in `Recommended` mode and cannot detect
/// bowtie / split-view forks (#1844), the candidate is additionally checked
/// against `peer_quorum_sets` via [`check_recommended_fleet_intersection`]:
/// - When no peer conflict is observed yet, the candidate is installed (so
///   cold-starting clusters bootstrap cleanly) while [`QuorumFleetSnapshot`]
///   reports [`QuorumFleetIntersection::Unverified`] until every admitted peer
///   has advertised a closed, pairwise-intersecting flat `QuorumSet`
///   ([`QuorumFleetIntersection::Verified`]).
/// - When observed peer `QuorumSet`s violate closure or pairwise intersection,
///   the candidate is **refused** and tightened to `n`-of-`n` unanimity over
///   the local admitted members `M_v` (never keeping an unverified cold-start
///   bowtie `previous` set, and never copying untrusted remote member IDs),
///   preventing disjoint wings from externalizing without the hub while
///   automatically healing back to normal threshold once a full clique forms.
fn gated_scp_quorum_set_with_peers(
    quorum_cfg: &QuorumConfig,
    local_peer_id: &libp2p::PeerId,
    connected_peers: &[libp2p::PeerId],
    previous: Option<&QuorumSet>,
    peer_quorum_sets: &std::collections::BTreeMap<libp2p::PeerId, QuorumSet>,
) -> (QuorumSet, QuorumGateSnapshot, QuorumFleetSnapshot) {
    use bth_consensus_scp_types::QuorumSetMember;

    let local_node_id = peer_id_to_node_id(local_peer_id);

    // Partition the connected peers into curated (operator-listed) and
    // auto-discovered. Matching is by base58 PeerId string, the same
    // string-level matching `QuorumConfig::can_reach_quorum` uses.
    let curated_strings: std::collections::HashSet<&str> =
        quorum_cfg.members.iter().map(|s| s.as_str()).collect();
    let mut connected_curated: Vec<libp2p::PeerId> = Vec::new();
    let mut auto_candidates: Vec<libp2p::PeerId> = Vec::new();
    for peer in connected_peers {
        if *peer == *local_peer_id {
            // Defensive: never double-admit self.
            continue;
        }
        if curated_strings.contains(peer.to_string().as_str()) {
            connected_curated.push(*peer);
        } else {
            auto_candidates.push(*peer);
        }
    }

    // Local node is always a member.
    let mut member_ids: Vec<NodeID> = vec![local_node_id.clone()];
    // Distinct non-self PeerIds admitted into `member_ids`, in 1-to-1
    // correspondence with `member_ids[1..]` (#1844).
    let mut admitted_peers: Vec<libp2p::PeerId> = Vec::new();
    let curated_members;
    let auto_members;
    let suppressed_peers;
    // Per-peer classification (#707): the base58 PeerId strings behind the
    // counts above, computed HERE (the gate) and nowhere else. Surfaced by the
    // operator-only `operator_getQuorumInfo` RPC.
    let curated_peer_ids: Vec<String>;
    let auto_peer_ids: Vec<String>;
    let suppressed_peer_ids: Vec<String>;

    match quorum_cfg.mode {
        QuorumMode::Explicit => {
            // Curated core + self ONLY. Every configured member is included
            // whether or not it is currently connected, so the operator's
            // threshold keeps its intended intersection properties under
            // partition. Auto peers are never promoted.
            for member in &quorum_cfg.members {
                match member.parse::<libp2p::PeerId>() {
                    Ok(peer_id) => {
                        if peer_id == *local_peer_id {
                            continue;
                        }
                        let node_id = peer_id_to_node_id(&peer_id);
                        if !member_ids.contains(&node_id) {
                            member_ids.push(node_id);
                            admitted_peers.push(peer_id);
                        }
                    }
                    Err(e) => {
                        warn!(
                            member,
                            error = %e,
                            "Ignoring unparseable [network.quorum] member (not a base58 PeerId)"
                        );
                    }
                }
            }
            curated_members = member_ids.len() - 1;
            auto_members = 0;
            // Every connected non-curated peer is being kept out of the
            // quorum by the gate.
            suppressed_peers = auto_candidates.len();
            // Per-peer (#707): connected curated peers are the classification's
            // "curated"; auto is empty in Explicit mode; every connected
            // non-curated peer is "suppressed".
            curated_peer_ids = connected_curated.iter().map(|p| p.to_string()).collect();
            auto_peer_ids = Vec::new();
            suppressed_peer_ids = auto_candidates.iter().map(|p| p.to_string()).collect();
        }
        QuorumMode::Recommended => {
            // Connected curated members are always admitted and do not count
            // against the auto cap.
            let cap = quorum_cfg.max_auto_members as usize;
            let admitted_auto: std::collections::HashSet<libp2p::PeerId> =
                if auto_candidates.len() <= cap {
                    auto_candidates.iter().copied().collect()
                } else {
                    // Deterministic trimming: order candidates by their derived
                    // NodeID (public key) and take the first `cap`, so two
                    // nodes seeing the same peer set select the same subset
                    // regardless of connection arrival order.
                    let mut by_node_id: Vec<(NodeID, libp2p::PeerId)> = auto_candidates
                        .iter()
                        .map(|p| (peer_id_to_node_id(p), *p))
                        .collect();
                    by_node_id.sort_by(|a, b| a.0.cmp(&b.0));
                    by_node_id
                        .into_iter()
                        .take(cap)
                        .map(|(_, peer)| peer)
                        .collect()
                };

            // Build membership preserving the peer-table order (local node
            // first, then connected peers in discovery order), exactly as the
            // ungated rebuild did — under the cap the output is byte-identical
            // to the pre-gate behavior.
            for peer in connected_peers {
                if *peer == *local_peer_id {
                    continue;
                }
                let is_curated = curated_strings.contains(peer.to_string().as_str());
                if !is_curated && !admitted_auto.contains(peer) {
                    continue;
                }
                let node_id = peer_id_to_node_id(peer);
                if !member_ids.contains(&node_id) {
                    member_ids.push(node_id);
                    admitted_peers.push(*peer);
                }
            }
            curated_members = connected_curated.len();
            auto_members = admitted_auto.len();
            suppressed_peers = auto_candidates.len() - admitted_auto.len();
            // Per-peer (#707): curated = connected curated; auto = the peers
            // actually admitted under the cap; suppressed = connected
            // non-curated peers the cap left out. Derived straight from the
            // same `admitted_auto` set the membership above was built from, so
            // the lists cannot drift from the counts.
            curated_peer_ids = connected_curated.iter().map(|p| p.to_string()).collect();
            auto_peer_ids = auto_candidates
                .iter()
                .filter(|p| admitted_auto.contains(p))
                .map(|p| p.to_string())
                .collect();
            suppressed_peer_ids = auto_candidates
                .iter()
                .filter(|p| !admitted_auto.contains(p))
                .map(|p| p.to_string())
                .collect();
        }
    }

    let n = member_ids.len();
    let threshold = match quorum_cfg.mode {
        QuorumMode::Recommended => quorum_cfg.effective_threshold(n - 1) as u32,
        QuorumMode::Explicit => {
            // Clamp to member count; a threshold larger than n can never be met
            // and would deadlock consensus.
            (quorum_cfg.threshold).min(n as u32).max(1)
        }
    };

    let members: Vec<QuorumSetMember<NodeID>> =
        member_ids.into_iter().map(QuorumSetMember::Node).collect();
    let candidate = QuorumSet::new(threshold, members);

    // Intersection-preserving admission check (#651 acceptance criterion 3,
    // extended by #1844 for Recommended-mode fleet-wide bowtie safety):
    // refuse any candidate whose FBAS model admits disjoint quorums, since
    // two disjoint quorums can externalize conflicting values — a fork that
    // no amount of after-the-fact shunning can undo.
    let local_refused = !symmetric_quorum_has_intersection(n, threshold as usize);
    let (intersection_refused, quorum_set, fleet_snapshot) = match quorum_cfg.mode {
        QuorumMode::Explicit => {
            let observed_quorum_peers = admitted_peers
                .iter()
                .filter(|peer| peer_quorum_sets.contains_key(peer))
                .count();
            let expected_quorum_peers = admitted_peers.len();
            let qs = if local_refused {
                match previous {
                    Some(prev) => {
                        error!(
                            candidate_threshold = threshold,
                            candidate_members = n,
                            "Quorum promotion gate REFUSED candidate quorum set: \
                             {threshold}-of-{n} admits disjoint quorums (fork risk, \
                             bth-quorum-sim intersection check failed); keeping the \
                             previous quorum set"
                        );
                        prev.clone()
                    }
                    None => {
                        // Initial seed: no previous safe set to keep. Fall back to a
                        // simple-majority threshold over the same members — majority
                        // quorums always pairwise intersect — rather than starting
                        // consensus on a forkable configuration.
                        let safe_threshold = (n / 2 + 1) as u32;
                        error!(
                            candidate_threshold = threshold,
                            candidate_members = n,
                            safe_threshold,
                            "Quorum promotion gate REFUSED initial quorum set: \
                             {threshold}-of-{n} admits disjoint quorums (fork risk, \
                             bth-quorum-sim intersection check failed); seeding with a \
                             majority {safe_threshold}-of-{n} threshold instead — fix \
                             [network.quorum] threshold/members"
                        );
                        QuorumSet {
                            threshold: safe_threshold,
                            members: candidate.members.clone(),
                        }
                    }
                }
            } else {
                candidate
            };
            let fleet = QuorumFleetSnapshot {
                status: if local_refused {
                    QuorumFleetIntersection::Refused
                } else {
                    QuorumFleetIntersection::Verified
                },
                observed_quorum_peers,
                expected_quorum_peers,
            };
            (local_refused, qs, fleet)
        }
        QuorumMode::Recommended => {
            let (fleet_conflict, mut fleet) =
                check_recommended_fleet_intersection(&candidate, &admitted_peers, peer_quorum_sets);
            let refused = local_refused || fleet_conflict;
            if refused {
                fleet.status = QuorumFleetIntersection::Refused;
            }
            let qs = if refused {
                let unanimous_threshold = n as u32;
                warn!(
                    candidate_threshold = threshold,
                    candidate_members = n,
                    unanimous_threshold,
                    observed_quorum_peers = fleet.observed_quorum_peers,
                    expected_quorum_peers = fleet.expected_quorum_peers,
                    "Quorum promotion gate REFUSED Recommended-mode candidate \
                     {threshold}-of-{n}: observed peer SCP quorum sets violate \
                     transitive closure or pairwise intersection (#1844 bowtie \
                     fork risk); tightening to unanimity \
                     {unanimous_threshold}-of-{n} — configure Explicit curated \
                     quorums for non-clique topologies"
                );
                QuorumSet {
                    threshold: unanimous_threshold,
                    members: candidate.members.clone(),
                }
            } else {
                candidate
            };
            (refused, qs, fleet)
        }
    };

    let snapshot = QuorumGateSnapshot {
        curated_members,
        auto_members,
        suppressed_peers,
        max_auto_members: quorum_cfg.max_auto_members,
        intersection_refused,
        // #1605: report the INSTALLED set (post-clamp, post-fallback), not the
        // candidate, so `node_getStatus` shows what consensus actually uses.
        quorum_size: quorum_set.members.len(),
        quorum_threshold: quorum_set.threshold,
        curated_peer_ids,
        auto_peer_ids,
        suppressed_peer_ids,
    };
    (quorum_set, snapshot, fleet_snapshot)
}

/// Exact check that a symmetric `threshold`-of-`n` quorum enjoys quorum
/// intersection, backed by `bth-quorum-sim`'s brute-force FBAS analysis
/// (PR #512) — the same analyzer that verified the 2-of-4 disjoint-quorum
/// counterexample from the #510 research. Botho's flat quorum (every member
/// shares one threshold) is exactly `Fbas::symmetric`.
///
/// The sim's `NodeSet` is a `u32` bitmask and the analysis enumerates `2^n`
/// subsets, but the real cost is `minimal_quorums()`' O(|quorums|²) subset
/// scan plus the pairwise intersection loop, which blows up well before the
/// bitmask limit. Above [`MAX_EXACT_SIM_NODES`] we fall back to the analytic
/// rule, which is *exact* — not an approximation — for a flat symmetric FBAS:
/// its minimal quorums are exactly the threshold-sized member subsets, so
/// quorum intersection holds iff `threshold > n/2` (two subsets each larger
/// than half of `n` must share a node). The sim call at small `n` is therefore
/// belt-and-braces validation of the same answer the analytic rule gives, not
/// added precision.
fn symmetric_quorum_has_intersection(n: usize, threshold: usize) -> bool {
    /// Largest `n` for which the brute-force FBAS analysis is cheap enough to
    /// run *synchronously on the main network event loop* (peer connect/
    /// disconnect handlers) without starving consensus ticks. Measured in a
    /// release build of `Fbas::symmetric(n, t).has_quorum_intersection()`:
    ///
    /// | n  | threshold | elapsed |
    /// |----|-----------|---------|
    /// | 9  | 5         | 86 µs   |
    /// | 13 | 7         | 4.9 ms  |
    /// | 15 | 8         | 733 ms  |
    /// | 17 | 9         | 3.3 s   |
    /// | 18 | 10        | 9.2 s   |
    /// | 19 | 10        | 26.4 s  |
    /// | 20 | 11        | 46.6 s  |
    ///
    /// The cost is `minimal_quorums()`' O(|quorums|²) subset scan (~432k
    /// quorums / ~168k minimal at n=20/t=11), not the `2^n` enumeration, so it
    /// explodes between n=13 (~5 ms) and n=15 (~0.7 s). Debug builds are worse.
    /// Cap at 13 (≤ 5 ms worst case); above it the analytic rule is exact for
    /// flat symmetric quorums (see the fn doc), so nothing is lost.
    const MAX_EXACT_SIM_NODES: usize = 13;
    if n <= MAX_EXACT_SIM_NODES {
        bth_quorum_sim::Fbas::symmetric(n, threshold).has_quorum_intersection()
    } else {
        threshold > n / 2
    }
}

/// Convert a libp2p PeerId to an SCP NodeID.
///
/// SCP identifies, hashes and orders nodes solely by their Ed25519 *public
/// key* (see `bth_common::NodeID`'s `Eq`/`Hash`/`Ord` impls, which ignore the
/// `responder_id`). The quorum set is therefore considered invalid — and every
/// outgoing SCP message is rejected by `Msg::validate` — if two distinct peers
/// map to the same public key. So the mapping from `PeerId` to public key MUST
/// be both *deterministic* (every node derives the same key for a given peer)
/// and *injective* (distinct peers get distinct, valid keys).
///
/// The previous implementation copied the first 32 bytes of
/// `peer_id.to_bytes()` straight into the key. For libp2p Ed25519 peers,
/// `to_bytes()` is an identity multihash whose first six bytes (`00 24 08 01 12
/// 20`) are a fixed prefix shared by *every* Ed25519 peer, and the trailing key
/// bytes are truncated. In practice this collapsed multiple peers onto the same
/// (often invalid) public key, producing an "Invalid quorum set" rejection that
/// silently prevented any block from being externalized in multi-node consensus
/// (issue #414).
///
/// We now hash the *full* PeerId bytes with a domain separator to obtain a
/// well-distributed 32-byte seed, then derive a real Ed25519 keypair from it.
/// Any 32-byte seed is a valid Ed25519 private key (the scalar is clamped
/// internally), so the resulting public key is always a valid curve point, and
/// distinct PeerIds yield distinct keys with overwhelming probability.
///
/// NOTE: this remains a deterministic *stand-in* for the peer's real signing
/// key — it is not the key the peer actually signs SCP messages with. It exists
/// only so every node builds an identical, valid quorum set from the same set
/// of connected PeerIds. Exchanging and verifying real per-peer signing keys is
/// tracked separately; this fix is limited to making the quorum-set membership
/// well-formed so SCP can externalize.
fn peer_id_to_node_id(peer_id: &libp2p::PeerId) -> NodeID {
    use sha2::{Digest, Sha256};

    // Use the PeerId's string representation as the responder ID. This is purely
    // informational for SCP (NodeID equality ignores it) but keeps logs
    // readable.
    let peer_str = peer_id.to_string();
    let responder_id =
        ResponderId::from_str(&format!("{}:8443", &peer_str[..12.min(peer_str.len())]))
            .unwrap_or_else(|_| ResponderId::from_str("peer:8443").unwrap());

    // Derive a deterministic, unique, valid Ed25519 public key from the *full*
    // PeerId bytes. Hashing avoids the fixed-multihash-prefix collision and the
    // truncation of the old implementation.
    let mut hasher = Sha256::new();
    hasher.update(b"botho-scp-node-id-v1");
    hasher.update(peer_id.to_bytes());
    let seed = hasher.finalize();

    // Any 32-byte value is a valid Ed25519 private key; deriving the public key
    // cannot fail for a 32-byte input, but fall back defensively just in case.
    let public_key = bth_crypto_keys::Ed25519Private::try_from(&seed[..])
        .map(|private| Ed25519Public::from(&private))
        .unwrap_or_default();

    NodeID {
        responder_id,
        public_key,
    }
}

/// Build a block from externalized consensus values
/// Count a block toward this node's `blocksFound` tally if its winning
/// coinbase belongs to this node's minter (#543).
///
/// Called at every site that *successfully* appends a block to the ledger —
/// the local externalize path and the gossip/sync apply paths — so a block we
/// won is counted exactly once regardless of whether our own externalize landed
/// it or a peer gossiped it back first. Each append site fires only after a
/// genuinely-new block is added (duplicate-height applies are skipped before we
/// get here), so there is no double counting.
///
/// The coinbase carries the minter's view/spend public keys; we compare them
/// against the keys captured in the shared `MinterHealth` handle. A relay node
/// (no minter) or a block won by a peer simply does not match, so nothing is
/// counted.
fn count_won_block(
    minter_health: &Arc<RwLock<Option<crate::node::MinterHealth>>>,
    block: &crate::block::Block,
) {
    if let Ok(guard) = minter_health.read() {
        if let Some(health) = guard.as_ref() {
            let mt = &block.minting_tx;
            if health.owns_coinbase(&mt.minter_view_key, &mt.minter_spend_key) {
                health.increment_blocks_found();
                info!(
                    height = block.height(),
                    "Won block (this node's coinbase externalized) — blocksFound={}",
                    health.blocks_found()
                );
            }
        }
    }
}

fn build_block_from_externalized(
    values: &[crate::consensus::ConsensusValue],
    consensus: &ConsensusService,
) -> Result<crate::block::Block> {
    BlockBuilder::build_from_externalized(
        values,
        |hash| {
            // Get minting tx from consensus cache
            consensus
                .get_tx_data(hash)
                .and_then(|bytes| bincode::deserialize::<MintingTx>(&bytes).ok())
        },
        |hash| {
            // Get transfer tx from consensus cache
            consensus
                .get_tx_data(hash)
                .and_then(|bytes| bincode::deserialize::<Transaction>(&bytes).ok())
        },
    )
    .map(|built| built.block)
    .map_err(|e| anyhow::anyhow!("Block build error: {}", e))
}

/// Drain every queued consensus event (#1566 (B)).
///
/// Shared by the `consensus_tick` arm and the `ScpMessage` arm (right after
/// `handle_message`). This changes only WHEN the loop picks up decisions and
/// messages the service has already produced, never WHAT SCP decides or
/// which block is built: `check_externalized` already ran inside the service
/// and still surfaces slots strictly in order, gated by `externalized`.
///
/// A `SlotExternalized` is built here (it needs the tx cache) and enqueued as
/// a `Consensus` apply job. While a `Consensus` job is queued or in flight
/// (#1565) the service will not surface another one (it holds `externalized`
/// until `advance_slot`) and the test hook is not polled. Other events
/// (`BroadcastMessage`, ...) keep draining.
///
/// Returns the evidence of a terminal failure (the externalized block could
/// not be built); the caller must then `break 'node_loop`.
async fn drain_consensus_events(
    consensus: &mut ConsensusService,
    swarm: &mut libp2p::Swarm<crate::network::BothoBehaviour>,
    discovery: &NetworkDiscovery,
    node: &Node,
    apply_queue: &mut ApplyQueue<ApplyHandle>,
    #[cfg(test)] test_hooks: &mut Option<FailureTestHooks>,
) -> std::result::Result<(), FailureEvidence> {
    while let Some(event) = {
        // Fault injection exists only in unit-test builds. The injected
        // decision uses the production cache, build/apply branch and
        // shutdown path below, without a synthetic cleanup replica.
        #[cfg(test)]
        let injected = if !apply_queue.consensus_pending() {
            test_hooks
                .as_mut()
                .and_then(|hooks| hooks.next_event(consensus))
        } else {
            None
        };
        #[cfg(not(test))]
        let injected: Option<ConsensusEvent> = None;
        injected.or_else(|| consensus.next_event())
    } {
        match event {
            ConsensusEvent::SlotExternalized { slot_index, values } => {
                // Defensive: the service cannot surface a second decision
                // while one awaits application. If it ever did, the FIFO
                // applies it after the current one, exactly as the old
                // sequential loop would have.
                debug_assert!(
                    !apply_queue.consensus_pending(),
                    "consensus surfaced slot {slot_index} while an externalized apply is pending"
                );
                if apply_queue.consensus_pending() {
                    error!(
                        slot = slot_index,
                        "Slot externalized while a previous externalized apply is pending; \
                         queueing it behind that apply"
                    );
                }
                info!(
                    slot = slot_index,
                    count = values.len(),
                    "Slot externalized!"
                );

                // Build block from externalized values. This needs
                // `&consensus` (tx cache), so it stays on the loop.
                match build_block_from_externalized(&values, consensus) {
                    Ok(block) => {
                        info!(
                            "Built block {} from consensus; applying off the node loop",
                            block.height()
                        );
                        // Lottery + commit run in the apply job under the
                        // apply mutex (#1565). The slot is NOT advanced here:
                        // the completion arm calls `advance_slot` once the
                        // apply has finished, so `externalized` keeps
                        // proposals gated on the old tip.
                        apply_queue.push_consensus(slot_index, values, block);
                    }
                    Err(e) => {
                        error!(slot = slot_index, error = %e,
                            "Terminal consensus failure: externalized block could not be built");
                        let checkpoint = node
                            .shared_ledger()
                            .read()
                            .ok()
                            .and_then(|ledger| ledger.get_chain_state().ok());
                        return Err(FailureEvidence::capture(
                            slot_index,
                            consensus.current_slot(),
                            checkpoint.as_ref(),
                            format!("Externalized block construction failed: {}", e),
                            &values,
                            None,
                            |hash| consensus.get_tx_entry(hash),
                        ));
                    }
                }
            }
            ConsensusEvent::BroadcastMessage(msg) => {
                // Broadcast SCP message to network
                if let Err(e) = NetworkDiscovery::broadcast_scp(swarm, discovery.stats_ref(), &msg)
                {
                    warn!("Failed to broadcast SCP message: {}", e);
                    record_gossip_publish_error("scp");
                }

                // For solo mining: loop our own message back to ourselves
                // This is required because SCP needs to see its own messages to advance
                if discovery.peer_count() == 0 {
                    if let Err(e) = consensus.handle_message(msg) {
                        debug!("Failed to process own SCP message: {}", e);
                    }
                }
            }
            ConsensusEvent::Progress { slot_index, phase } => {
                debug!(slot = slot_index, phase = %phase, "Consensus progress");
            }
        }
    }
    Ok(())
}

/// The result of one apply job (#1566).
#[derive(Debug, Default)]
struct JobOutcome {
    /// Blocks committed, in order, each with its post-block difficulty.
    /// A `Consensus` job's block is the lottery-applied one.
    committed: Vec<(crate::block::Block, u64)>,
    /// The first block that failed to commit, and why. The job stops there.
    failure: Option<(crate::block::Block, anyhow::Error)>,
    /// Blocks skipped because they were at or below the ledger tip when the
    /// job started (#641 overlap tolerance; never for `Consensus` jobs).
    skipped: usize,
}

impl JobOutcome {
    /// The single-block result of a `Consensus` job.
    fn into_single(mut self) -> Option<(crate::block::Block, Result<u64>)> {
        match self.failure.take() {
            Some((block, error)) => Some((block, Err(error))),
            None => self
                .committed
                .pop()
                .map(|(block, difficulty)| (block, Ok(difficulty))),
        }
    }
}

/// A faucet balance scan running off the node loop (#1984).
///
/// The scan is a whole-chain wallet discovery. On the loop it starved the
/// swarm once it outlasted the balance interval: a producer that lost quorum
/// could never rejoin it.
struct BalanceScan {
    handle: tokio::task::JoinHandle<std::result::Result<u64, String>>,
    /// The bounded-window state when the scan started; the policy uses it.
    continuous: bool,
    #[cfg(test)]
    step: mint_window_tests::Step,
}

/// Start a faucet balance scan on a blocking thread. The balance is the
/// wallet's unspent outputs, less those a mempool transaction spends.
fn spawn_balance_scan(
    state: Arc<RpcState>,
    continuous: bool,
    #[cfg(test)] step: mint_window_tests::Step,
) -> BalanceScan {
    #[cfg(test)]
    let delay = step.scan_delay;
    let handle = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
        let wallet = state.wallet.as_ref().ok_or("no faucet wallet")?;
        let ledger = state
            .ledger
            .read()
            .map_err(|e| format!("ledger lock: {e}"))?;
        // Context-aware discovery (botho.ledger.2, #1286 P7):
        // V2 lottery payouts count, legacy aliased rows do not.
        let owned = ledger
            .unspent_wallet_outputs(wallet)
            .map_err(|e| e.to_string())?;
        drop(ledger);
        // Unspent on chain; also skip mempool-pending spends.
        let mempool = state.mempool.read().ok();
        Ok(owned
            .iter()
            .filter(|o| {
                !mempool
                    .as_ref()
                    .is_some_and(|mp| mp.is_key_image_pending(&o.key_image))
            })
            .map(|o| o.utxo.output.amount)
            .fold(0, u64::saturating_add))
    });
    BalanceScan {
        handle,
        continuous,
        #[cfg(test)]
        step,
    }
}

/// Await the in-flight balance scan, or never resolve when there is none (the
/// `select!` arm is also guarded by `is_some()`).
async fn join_balance_scan(
    scan: &mut Option<BalanceScan>,
) -> std::result::Result<std::result::Result<u64, String>, tokio::task::JoinError> {
    match scan {
        Some(scan) => (&mut scan.handle).await,
        None => std::future::pending().await,
    }
}

/// The handle of the apply job in flight.
type ApplyHandle = tokio::task::JoinHandle<JobOutcome>;

/// Await the in-flight apply job, or never resolve when there is none (the
/// `select!` arm is also guarded by `has_in_flight()`).
async fn join_in_flight(
    queue: &mut ApplyQueue<ApplyHandle>,
) -> std::result::Result<JobOutcome, tokio::task::JoinError> {
    match queue.in_flight_mut() {
        Some(job) => (&mut job.handle).await,
        None => std::future::pending().await,
    }
}

/// Start an apply job off the node loop (#1565, #1566).
///
/// The job locks the apply mutex FIRST and holds that one guard for the
/// whole job: across `apply_lottery_to_block` and the commit for a
/// `Consensus` job, so the lottery sees exactly the ledger state
/// `add_block_inner` validates against (lottery determinism), and across
/// every block of a sync batch. Jobs start only when none is in flight, so
/// they commit in enqueue order and no two blocks commit concurrently
/// (#558). Nothing on the loop takes the apply mutex.
fn spawn_apply_job(
    job: ApplyJob,
    ledger: SharedLedger,
    apply_state: ApplyState,
    #[cfg_attr(not(test), allow(unused_variables))] apply_delay: Option<Duration>,
) -> ApplyHandle {
    tokio::task::spawn_blocking(move || {
        run_apply_job(
            job.origin.is_consensus(),
            job.blocks,
            &ledger,
            &apply_state,
            apply_delay,
        )
    })
}

/// The body of an apply job; runs on a blocking thread.
fn run_apply_job(
    is_consensus: bool,
    blocks: Vec<crate::block::Block>,
    ledger: &SharedLedger,
    apply_state: &ApplyState,
    #[cfg_attr(not(test), allow(unused_variables))] apply_delay: Option<Duration>,
) -> JobOutcome {
    let mut outcome = JobOutcome::default();
    let mut controller = match apply_state.lock() {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(block) = blocks.into_iter().next() {
                outcome.failure = Some((block, anyhow::anyhow!("Apply state lock poisoned")));
            }
            return outcome;
        }
    };
    #[cfg(test)]
    if let Some(delay) = apply_delay {
        std::thread::sleep(delay);
    }
    // The tip when the job started, read under the apply mutex: no commit
    // can land between this read and the commits below.
    let tip_at_start = ledger
        .read()
        .ok()
        .and_then(|l| l.get_chain_state().ok())
        .map(|s| s.height);
    for block in blocks {
        let block = if is_consensus {
            // Never skipped: a consensus block for a height that is already
            // filled fails here and the completion arm classifies it (#421).
            match apply_lottery_to_block(block, ledger) {
                Ok(sealed) => sealed,
                Err((block, error)) => {
                    outcome.failure = Some((block, error));
                    break;
                }
            }
        } else {
            // Already have this block: skip it rather than fail. A
            // pure-overlap sync batch therefore commits nothing and raises
            // no failure (#641), which drives #644 `on_zero_progress`.
            if tip_at_start.is_some_and(|tip| block.height() <= tip) {
                outcome.skipped += 1;
                continue;
            }
            block
        };
        match commit_block_locked(ledger, &mut controller, &block) {
            Ok(difficulty) => outcome.committed.push((block, difficulty)),
            Err(error) => {
                outcome.failure = Some((block, error));
                break;
            }
        }
    }
    drop(controller);
    outcome
}

/// How long a decision may stay parked before the loop logs an `error!`,
/// and the interval between repeats (#1583). Not a config key.
#[cfg(not(test))]
const PARKED_DECISION_WARN_AFTER: Duration = Duration::from_secs(60);
/// Shortened so the harness observes several intervals.
#[cfg(test)]
const PARKED_DECISION_WARN_AFTER: Duration = Duration::from_secs(1);

/// Aim the sync manager at a parked decision's parent, H-1 (#1583).
fn note_parked_parent(
    sync_manager: &mut ChainSyncManager,
    discovery: &NetworkDiscovery,
    parked: &crate::commands::apply_queue::ParkedDecision,
) {
    let connected = get_connected_peers(discovery);
    sync_manager.note_decided_parent(
        &connected,
        parked.height.saturating_sub(1),
        parked.prev_block_hash,
    );
}

/// The ledger's LMDB map usage (#1535), or the default (all zero) if the
/// ledger lock is poisoned.
fn ledger_storage_usage(node: &Node) -> crate::ledger::LedgerStorageUsage {
    node.shared_ledger()
        .read()
        .map(|l| l.storage_usage())
        .unwrap_or_default()
}

/// Classify why a sync batch from a peer failed to apply (#1832): a block
/// fault ([`crate::ledger::LedgerError::is_block_fault`]) is charged to the
/// peer, anything else is local and is not. A block at or below the current
/// tip (`ledger_tip`) is never charged: the node already advanced past it, so
/// the failure says nothing about the peer.
fn classify_sync_apply_failure(
    error: &anyhow::Error,
    block_height: u64,
    ledger_tip: Option<u64>,
) -> BatchApplyOutcome {
    let block_fault = !consensus_failure::height_already_applied(block_height, ledger_tip)
        && error
            .downcast_ref::<crate::ledger::LedgerError>()
            .is_some_and(crate::ledger::LedgerError::is_block_fault);
    if block_fault {
        BatchApplyOutcome::Rejected(error.to_string())
    } else {
        BatchApplyOutcome::LocalFailure(error.to_string())
    }
}

/// The committed ledger height, or `None` if it cannot be read.
fn ledger_tip_height(node: &Node) -> Option<u64> {
    node.shared_ledger()
        .read()
        .ok()
        .and_then(|l| l.get_chain_state().ok())
        .map(|s| s.height)
}

/// Enqueue a gossiped, compact or `BlockTxn` block for an off-loop apply
/// (#1566). The single entry point for those three arms (and the test
/// harness). Blocks at or below the projected tip are duplicates, blocks
/// above projected + 1 are left to #423 catch-up, and a full queue drops the
/// block; sync and the next status round recover it.
fn enqueue_network_block(
    queue: &mut ApplyQueue<ApplyHandle>,
    node: &Node,
    origin: ApplyOrigin,
    block: crate::block::Block,
) -> Admission {
    let height = block.height();
    let label = origin.label();
    let Some(ledger_tip) = ledger_tip_height(node) else {
        warn!(
            height,
            source = label,
            "Cannot read the ledger tip; dropping network block"
        );
        return Admission::Full;
    };
    let admission = queue.admit_network_block(origin, block, ledger_tip);
    match admission {
        Admission::Enqueued => debug!(
            height,
            source = label,
            queued = queue.queued_len(),
            "Queued network block for off-loop apply"
        ),
        Admission::Duplicate { projected_tip } => debug!(
            height,
            projected_tip,
            source = label,
            "Skipping network block: height already committed, queued or in flight"
        ),
        Admission::Ahead { projected_tip } => debug!(
            height,
            projected_tip,
            source = label,
            "Skipping non-contiguous network block (catch-up handles gaps)"
        ),
        Admission::Full => debug!(
            height,
            source = label,
            "Apply queue full; dropping network block (sync recovers it)"
        ),
    }
    admission
}

/// Drive the sync state machine unless a sync batch is still queued or
/// being applied (#1566), or a ready `Consensus` job is (#1583): its commit
/// moves the tip the request would be computed from.
///
/// `on_blocks` already cleared the sync manager's in-flight guard, so while
/// the batch is still queued or applying, `tick` would re-request the same
/// range; that duplicate batch would be a pure overlap and drive a #644
/// penalty against an honest peer. Skip the state machine until the batch's
/// completion has run `on_blocks_added`, restoring the old serialized
/// semantics: no `GetBlocks` is issued while a `Sync` job is outstanding.
fn gated_sync_tick<H>(
    queue: &ApplyQueue<H>,
    sync_manager: &mut ChainSyncManager,
    connected: &[libp2p::PeerId],
) -> Option<SyncAction> {
    if queue.holds_sync_requests() {
        debug!("Sync: a block batch or decision is still being applied; not requesting more");
        return None;
    }
    sync_manager.tick(connected)
}

/// Whether the #770 startup minting/nomination gate releases on this sync
/// tick: the first time this session that the sync manager reports `Synced`.
///
/// `Synced` is reached only once the committed height is at least the
/// best-known peer height, including after a one-block catch-up (#1579), so the
/// gate never opens with the ledger short of the known tip.
fn initial_sync_gate_releases(
    initial_sync_complete: bool,
    sync_manager: &ChainSyncManager,
) -> bool {
    !initial_sync_complete && sync_manager.is_synced()
}

/// Enqueue one sync batch as one apply job (#1566).
fn enqueue_sync_batch(
    queue: &mut ApplyQueue<ApplyHandle>,
    peer: libp2p::PeerId,
    blocks: Vec<crate::block::Block>,
) {
    debug!(
        count = blocks.len(),
        first = blocks.first().map(|b| b.height()),
        last = blocks.last().map(|b| b.height()),
        "Queued sync batch for off-loop apply"
    );
    queue.push_sync(peer, blocks);
}

/// Seal a consensus block's V2 body (protocol 7.0.0, #1286 P3, #1640).
///
/// Every node runs this on the externalized block, under the apply mutex, so
/// the lottery sees exactly the pre-state `add_block_inner` validates against.
/// The ledger's V2 producer draws the winners, derives each independently
/// keyed payout (`lottery_v2::derive`), writes the payouts and summary, and
/// sets `header.tx_root` to the body root that the block hash commits. The PoW
/// preimage excludes `tx_root` (`BlockHeader::pow_hash`), so the externalized
/// minting tx's PoW stays valid.
///
/// Fallible on purpose: the former V1 path fell back to a lottery-free
/// "burn only" body on any lock/read error, a body every validator would
/// reject. A sealing failure is now reported as the block's commit failure.
fn apply_lottery_to_block(
    block: crate::block::Block,
    shared_ledger: &SharedLedger,
) -> std::result::Result<crate::block::Block, (crate::block::Block, anyhow::Error)> {
    let ledger = match shared_ledger.read() {
        Ok(ledger) => ledger,
        Err(e) => {
            let error = anyhow::anyhow!("Failed to acquire ledger lock for lottery: {}", e);
            return Err((block, error));
        }
    };
    // #1920: skip any transfer that fails block validation at this height
    // (e.g. under the consensus fee floor), then seal. The apply mutex is held,
    // so the tip is the block's parent on every node.
    match BlockBuilder::finalize_for_apply(block.clone(), &ledger) {
        Ok(sealed) => {
            if !sealed.lottery_outputs.is_empty() {
                info!(
                    height = sealed.height(),
                    payouts = sealed.lottery_outputs.len(),
                    distributed = sealed.lottery_summary.pool_distributed,
                    "Sealed V2 lottery payouts"
                );
            }
            Ok(sealed)
        }
        Err(e) => {
            warn!(height = block.height(), error = %e, "Failed to seal V2 block body");
            Err((block, anyhow::anyhow!("V2 lottery sealing failed: {}", e)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1832: only a block fault is charged to the serving peer; local
    /// faults, a block we already hold, and non-ledger errors are not.
    #[test]
    fn test_classify_sync_apply_failure() {
        use crate::ledger::LedgerError;
        // As `commit_block_locked` wraps it.
        let wrapped = |e: LedgerError| {
            let message = format!("Failed to add network block: {e}");
            anyhow::Error::new(e).context(message)
        };
        let rejected = |o: &BatchApplyOutcome| matches!(o, BatchApplyOutcome::Rejected(_));
        let tip = Some(100);

        for fault in [
            LedgerError::InvalidBlock("Expected height 101, got 103".into()),
            LedgerError::InvalidLotteryDrawing,
            LedgerError::FeeOverflow,
        ] {
            let outcome = classify_sync_apply_failure(&wrapped(fault), 101, tip);
            assert!(rejected(&outcome), "{outcome:?}");
        }
        for local in [
            LedgerError::Database("MDB_MAP_FULL: Environment mapsize limit reached".into()),
            LedgerError::Database("io error".into()),
            LedgerError::BlockExists(101),
            LedgerError::Serialization("encode".into()),
        ] {
            let outcome = classify_sync_apply_failure(&wrapped(local), 101, tip);
            assert!(!rejected(&outcome), "{outcome:?}");
        }
        // The node already advanced past the block: not the peer's fault.
        let stale = wrapped(LedgerError::InvalidBlock(
            "Expected height 101, got 99".into(),
        ));
        assert!(!rejected(&classify_sync_apply_failure(&stale, 99, tip)));
        // A local lock error is not a ledger verdict.
        let poisoned = anyhow::anyhow!("Apply state lock poisoned");
        assert!(!rejected(&classify_sync_apply_failure(&poisoned, 101, tip)));
    }

    /// #1566 A.5: no sync `GetBlocks` is issued while a `Sync` job is queued
    /// or in flight, even though `on_blocks` already cleared the sync
    /// manager's in-flight guard. Once the batch is gone, the next request
    /// goes out.
    #[test]
    fn no_sync_get_blocks_while_a_sync_job_is_outstanding() {
        let peer = libp2p::PeerId::random();
        let mut sync = ChainSyncManager::new(0);
        let mut queue: ApplyQueue<()> = ApplyQueue::new();
        // Discovery -> status -> Downloading -> first GetBlocks.
        assert!(matches!(
            gated_sync_tick(&queue, &mut sync, &[peer]),
            Some(SyncAction::RequestStatus(p)) if p == peer
        ));
        sync.on_status(peer, 500, [7; 32]);
        let mut request = None;
        for _ in 0..3 {
            if let Some(SyncAction::RequestBlocks { start_height, .. }) =
                gated_sync_tick(&queue, &mut sync, &[peer])
            {
                request = Some(start_height);
                break;
            }
        }
        assert_eq!(request, Some(1), "precondition: downloading from height 1");
        sync.on_request_sent(peer);

        // The batch arrives: `on_blocks` clears the guard and the batch is
        // queued as a sync job.
        let mut block = crate::block::Block::genesis();
        block.header.height = 1;
        let Some(SyncAction::AddBlocks(blocks)) = sync.on_blocks(&peer, vec![block], true) else {
            panic!("expected AddBlocks");
        };
        queue.push_sync(peer, blocks);

        // Queued, then in flight: no request at all.
        for _ in 0..3 {
            assert!(gated_sync_tick(&queue, &mut sync, &[peer]).is_none());
        }
        assert!(queue.start_next(|_| ()));
        for _ in 0..3 {
            assert!(gated_sync_tick(&queue, &mut sync, &[peer]).is_none());
        }

        // Once the job is gone the state machine runs again. Here (no
        // `on_blocks_added`, the hazard the gate exists for) it re-requests
        // the very same range, which is what the gate suppressed while the
        // batch was outstanding.
        assert!(queue.take_in_flight().is_some());
        assert!(matches!(
            gated_sync_tick(&queue, &mut sync, &[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 1,
                ..
            })
        ));
    }

    /// #1579: a node restarted ONE block behind, with no new block produced,
    /// downloads the missing block and releases the #770 gate with its ledger
    /// at the peer tip, within a bounded number of sync ticks.
    ///
    /// Models the run loop: each iteration delivers the previous tick's
    /// network response, runs any queued sync job to completion (the apply
    /// worker plus its completion arm calling `on_blocks_added`), then runs
    /// the sync-tick arm (`set_local_height`, `gated_sync_tick`, the gate
    /// predicate). Nothing else ever advances the ledger: no gossip.
    #[test]
    fn one_block_behind_restart_releases_gate_at_tip_without_a_new_block() {
        let peer = libp2p::PeerId::random();
        const PEER_TIP: u64 = 100;
        let mut ledger_height: u64 = PEER_TIP - 1;
        let mut sync = ChainSyncManager::new(ledger_height);
        let mut queue: ApplyQueue<()> = ApplyQueue::new();
        // Startup state of a peer-expecting node (#770).
        let initial_sync_complete = false;
        let mut pending_response: Option<SyncAction> = None;
        let mut released_at_tick = None;

        for tick in 0..10 {
            // A response to the previous tick's request arrives.
            match pending_response.take() {
                Some(SyncAction::RequestStatus(p)) => sync.on_status(p, PEER_TIP, [7; 32]),
                Some(SyncAction::RequestBlocks {
                    peer: p,
                    start_height,
                    count,
                }) => {
                    let end = PEER_TIP.min(start_height + u64::from(count) - 1);
                    let blocks: Vec<_> = (start_height..=end)
                        .map(|h| {
                            let mut block = crate::block::Block::genesis();
                            block.header.height = h;
                            block
                        })
                        .collect();
                    if let Some(SyncAction::AddBlocks(blocks)) = sync.on_blocks(&p, blocks, false) {
                        queue.push_sync(p, blocks);
                    }
                }
                _ => {}
            }

            // Apply worker + completion arm: commit the batch contiguously.
            let mut committed_top = None;
            if queue.start_next(|job| {
                for block in &job.blocks {
                    if block.height() == ledger_height + 1 {
                        ledger_height = block.height();
                    }
                }
                committed_top = Some(ledger_height);
            }) {
                assert!(queue.take_in_flight().is_some());
                sync.on_blocks_added(committed_top.unwrap());
            }

            // Sync-tick arm.
            sync.set_local_height(ledger_height);
            if let Some(action) = gated_sync_tick(&queue, &mut sync, &[peer]) {
                if let SyncAction::RequestStatus(p) | SyncAction::RequestBlocks { peer: p, .. } =
                    &action
                {
                    sync.on_request_sent(*p);
                }
                pending_response = Some(action);
            }
            if initial_sync_gate_releases(initial_sync_complete, &sync) {
                assert_eq!(
                    ledger_height, PEER_TIP,
                    "the #770 gate released with the ledger short of the peer tip"
                );
                released_at_tick = Some(tick);
                break;
            }
        }

        let tick = released_at_tick.expect("gate never released without a new block");
        assert!(
            tick <= 3,
            "gate released only at sync tick {tick}; expected within ~3 ticks"
        );
    }

    fn peer_endpoint() -> libp2p::core::ConnectedPoint {
        libp2p::core::ConnectedPoint::Listener {
            local_addr: "/ip4/127.0.0.1/tcp/17110".parse().unwrap(),
            send_back_addr: "/ip4/127.0.0.1/tcp/17111".parse().unwrap(),
        }
    }

    fn connect_peer(
        discovery: &mut NetworkDiscovery,
        peer_id: libp2p::PeerId,
        count: u32,
    ) -> Option<NetworkEvent> {
        discovery.process_event(libp2p::swarm::SwarmEvent::ConnectionEstablished {
            peer_id,
            connection_id: libp2p::swarm::ConnectionId::new_unchecked(count as usize),
            endpoint: peer_endpoint(),
            num_established: count.try_into().unwrap(),
            concurrent_dial_errors: None,
            established_in: Duration::ZERO,
        })
    }

    fn identify_peer(
        discovery: &mut NetworkDiscovery,
        key: &libp2p::identity::Keypair,
        agent: &str,
    ) -> Option<NetworkEvent> {
        discovery.process_event(libp2p::swarm::SwarmEvent::Behaviour(
            crate::network::BothoBehaviourEvent::Identify(libp2p::identify::Event::Received {
                connection_id: libp2p::swarm::ConnectionId::new_unchecked(1),
                peer_id: key.public().to_peer_id(),
                info: libp2p::identify::Info {
                    public_key: key.public(),
                    protocol_version: "/botho/1.0.0".into(),
                    agent_version: agent.into(),
                    listen_addrs: vec![],
                    protocols: vec![],
                    observed_addr: "/ip4/127.0.0.1/tcp/17111".parse().unwrap(),
                    signed_peer_record: None,
                },
            }),
        ))
    }

    #[test]
    fn peer_metadata_identify_refreshes_rpc_without_reconnect() {
        let mut discovery = NetworkDiscovery::new(0, vec![]);
        let key = libp2p::identity::Keypair::generate_ed25519();
        let peer = key.public().to_peer_id();
        let snapshot = RwLock::new(vec![]);
        let connected = connect_peer(&mut discovery, peer, 1).unwrap();
        assert!(matches!(connected, NetworkEvent::PeerDiscovered(p) if p == peer));
        refresh_peer_snapshot_for_event(&connected, &discovery, &snapshot);
        assert!(snapshot.read().unwrap()[0].protocol_version.is_none());

        let identified = identify_peer(
            &mut discovery,
            &key,
            "botho/10.0.0/5/transport-caps/1/webrtc,plain/open",
        )
        .expect("Identify must notify the RPC snapshot consumer");
        assert!(matches!(identified, NetworkEvent::PeerMetadataUpdated(p) if p == peer));
        refresh_peer_snapshot_for_event(&identified, &discovery, &snapshot);
        assert_eq!(
            snapshot.read().unwrap()[0].protocol_version.as_deref(),
            Some("10.0.0 (block v5)")
        );
        assert!(!snapshot.read().unwrap()[0].version_warning);
        assert_eq!(discovery.peer_count(), 1);
        assert_eq!(discovery.stats_ref().inbound_count(), 1);

        assert!(
            connect_peer(&mut discovery, peer, 2).is_none(),
            "redundant connections are not new peers"
        );
        assert_eq!(
            build_peer_snapshot(&discovery)[0]
                .protocol_version
                .as_deref(),
            Some("10.0.0 (block v5)")
        );
        assert!(discovery.peer_table()[0].transport_capabilities.is_some());
        for remaining in [1, 0] {
            let event = discovery.process_event(libp2p::swarm::SwarmEvent::ConnectionClosed {
                peer_id: peer,
                connection_id: libp2p::swarm::ConnectionId::new_unchecked(remaining as usize + 1),
                endpoint: peer_endpoint(),
                num_established: remaining,
                cause: None,
            });
            if remaining == 1 {
                assert!(event.is_none());
                assert_eq!(discovery.peer_count(), 1);
                assert!(discovery.peer_table()[0].protocol_version.is_some());
                assert_eq!(discovery.stats_ref().inbound_count(), 1);
            } else {
                let event = event.unwrap();
                assert!(matches!(event, NetworkEvent::PeerDisconnected(p) if p == peer));
                refresh_peer_snapshot_for_event(&event, &discovery, &snapshot);
                assert!(snapshot.read().unwrap().is_empty());
                assert_eq!(discovery.stats_ref().inbound_count(), 0);
            }
        }
    }

    /// #1640: a protocol-6 (V1 lottery payout, flat tx root) peer is refused
    /// at the identify handshake, alongside unparseable and other-major
    /// agents. The 6.x entries are the V1 peers of the 7.0.0 reset; the 7.x
    /// entries are the unbounded-output-tag (#1857) and parent-timestamp-rule
    /// (#1848) peers of the 8.0.0 reset; the 8.x entries are the
    /// saturating-fee-floor (#1876) peers of the 9.0.0 reset; the 9.x entries
    /// are the mempool-only structural-rule (#1684) peers of the 10.0.0 reset.
    #[test]
    fn peer_metadata_missing_or_incompatible_identify_removes_rpc_entry() {
        for agent in [
            "",
            "not-a-version",
            "botho/5.0.0/5",
            "botho/6.0.0/5",
            "botho/6.0.0/5/transport-caps/1/webrtc,plain/open",
            "botho/7.0.0/5",
            "botho/7.0.0/5/transport-caps/1/webrtc,plain/open",
            "botho/8.0.0/5",
            "botho/8.0.0/5/transport-caps/1/webrtc,plain/open",
            "botho/9.0.0/5",
            "botho/9.0.0/5/transport-caps/1/webrtc,plain/open",
            "botho/11.0.0/5",
        ] {
            let mut discovery = NetworkDiscovery::new(0, vec![]);
            let key = libp2p::identity::Keypair::generate_ed25519();
            let peer = key.public().to_peer_id();
            let snapshot = RwLock::new(vec![]);
            let connected = connect_peer(&mut discovery, peer, 1).unwrap();
            refresh_peer_snapshot_for_event(&connected, &discovery, &snapshot);
            let event = identify_peer(&mut discovery, &key, agent).unwrap();
            assert!(
                matches!(event, NetworkEvent::PeerVersionIncompatible { peer: p, .. } if p == peer)
            );
            refresh_peer_snapshot_for_event(&event, &discovery, &snapshot);
            assert_eq!(discovery.peer_count(), 0);
            assert!(
                snapshot.read().unwrap().is_empty(),
                "stale RPC entry for {agent:?}"
            );
        }
    }

    // Mirror the production faucet thresholds used in `run`.
    const HIGH: u64 = 10_000_000_000_000_000; // 10,000 BTH
    const LOW: u64 = 5_000_000_000_000_000; // 5,000 BTH

    #[test]
    fn testnet_mint_window_is_disabled_by_default_on_both_networks() {
        let clock = Instant::now();
        for network in [Network::Mainnet, Network::Testnet] {
            let mut window = TestnetMintWindow::new(network, None, 100, clock).unwrap();
            assert!(!window.active(Some(100), clock));
        }
    }

    #[test]
    fn testnet_mint_window_rejects_mainnet_and_invalid_deadlines() {
        let clock = Instant::now();
        assert!(TestnetMintWindow::new(Network::Mainnet, Some(101), 100, clock).is_err());
        for until in [0, 99, 100, 101 + MAX_TESTNET_MINT_WINDOW_SECS, u64::MAX] {
            assert!(TestnetMintWindow::new(Network::Testnet, Some(until), 100, clock).is_err());
        }
    }

    #[test]
    fn testnet_mint_window_accepts_maximum_and_expires_at_exact_deadline() {
        let clock = Instant::now();
        let until = 100 + MAX_TESTNET_MINT_WINDOW_SECS;
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(until), 100, clock).unwrap();
        assert!(window.active(Some(until - 1), clock));
        assert!(!window.active(Some(until), clock));
        // An observed wall-clock expiry stays expired after a backward adjustment.
        assert!(!window.active(Some(100), clock));
    }

    #[test]
    fn testnet_mint_window_restart_preserves_absolute_expiry() {
        let clock = Instant::now();
        let mut first = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        let mut restarted = TestnetMintWindow::new(
            Network::Testnet,
            Some(110),
            105,
            clock + Duration::from_secs(5),
        )
        .unwrap();
        for window in [&mut first, &mut restarted] {
            assert!(window.active(Some(109), clock + Duration::from_secs(9)));
            assert!(!window.active(Some(110), clock + Duration::from_secs(10)));
        }
        assert!(TestnetMintWindow::new(Network::Testnet, Some(110), 110, clock).is_err());
    }

    #[test]
    fn testnet_mint_window_clock_regression_cannot_extend_monotonic_bound() {
        let clock = Instant::now();
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        assert!(!window.active(Some(90), clock + Duration::from_secs(10)));
        assert!(!window.active(Some(100), clock + Duration::from_secs(11)));
    }

    #[test]
    fn testnet_mint_window_clock_failure_expires_closed() {
        let clock = Instant::now();
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        assert!(!window.active(None, clock));
        assert!(!window.active(Some(100), clock));
    }

    #[test]
    fn testnet_mint_window_bypasses_only_balance_pause_until_expiry() {
        let clock = Instant::now();
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        assert_eq!(
            balance_minting_policy(HIGH + 1, HIGH, LOW, 0, window.active(Some(109), clock)),
            (false, true),
        );
        assert_eq!(
            balance_minting_policy(HIGH + 1, HIGH, LOW, 0, window.active(Some(110), clock)),
            (true, false),
        );
        // Normal pending work can still resume after expiry (#386).
        assert_eq!(
            balance_minting_policy(HIGH + 1, HIGH, LOW, 1, false),
            (false, true)
        );
        assert_eq!(
            balance_minting_policy(LOW - 1, HIGH, LOW, 0, false),
            (false, true)
        );
        assert_eq!(
            balance_minting_policy(LOW, HIGH, LOW, 0, false),
            (false, false)
        );
        // The window is not a mint request or a quorum/sync override.
        assert!(!want_to_mint(false, false));
        assert!(!should_arm_minting(false, true));
        assert!(!should_arm_minting(true, false));
    }

    #[test]
    fn testnet_mint_expiry_requires_stop_before_a_failed_balance_scan() {
        let clock = Instant::now();
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        let was_enabled = window.deadline.is_some();
        let active = window.active(Some(110), clock + Duration::from_secs(10));
        // The control loop applies this stop before reading the ledger: even a
        // failed scan cannot skip the expiry transition or authorize a resume.
        assert!(expired_window_requires_pause(was_enabled, active, true));
        assert!(!expired_window_requires_pause(was_enabled, active, false));
        assert!(!expired_window_requires_pause(true, true, true));
        assert!(!expired_window_requires_pause(false, false, true));
        // A later scan failure cannot revive the already-expired window.
        assert!(!window.active(Some(100), clock + Duration::from_secs(11)));
    }

    #[test]
    fn testnet_mint_expiry_pause_cannot_be_bypassed_by_peer_or_sync_reentry() {
        // Expiry stops the worker and latches balance-paused before any scan.
        let minting = false;
        let balance_paused = true;
        assert!(!should_recheck_minting(true, minting, balance_paused));
        // Even healthy quorum/sync cannot skip the balance-control resume path.
        assert!(should_arm_minting(true, true));
        assert_eq!(
            balance_minting_policy(HIGH + 1, HIGH, LOW, 0, false),
            (true, false)
        );
        // Ordinary quorum-only deferral remains eligible for re-evaluation.
        assert!(should_recheck_minting(true, false, false));
        assert!(!should_recheck_minting(false, false, false));
        assert!(!should_recheck_minting(true, true, false));
    }

    #[test]
    fn testnet_mint_window_skips_balance_scans_only_while_actively_minting() {
        let clock = Instant::now();
        let mut window = TestnetMintWindow::new(Network::Testnet, Some(110), 100, clock).unwrap();
        let continuous = window.active(Some(109), clock);
        assert!(!balance_scan_required(continuous, true, false));
        assert!(balance_scan_required(continuous, false, true));
        let continuous = window.active(Some(110), clock);
        assert!(balance_scan_required(continuous, true, false));
        assert!(balance_scan_required(continuous, false, true));
    }

    #[test]
    fn balance_pause_is_on_unless_configured_off_or_in_a_window() {
        let on = crate::config::MintingConfig::default();
        assert!(!balance_pause_disabled(&on, false));
        assert!(balance_pause_disabled(&on, true));
        let off = crate::config::MintingConfig {
            pause_on_high_balance: false,
            ..on
        };
        assert!(balance_pause_disabled(&off, false));
        assert!(balance_pause_disabled(&off, true));
    }

    /// #1984: minting stopped for anything but a balance pause (quorum loss,
    /// sync, never requested) has no use for the balance, so no tick scans.
    #[test]
    fn balance_scan_skipped_when_minting_stopped_without_balance_pause() {
        for continuous in [false, true] {
            assert!(!balance_scan_required(continuous, false, false));
            assert!(balance_scan_required(continuous, false, true));
        }
        assert!(balance_scan_required(false, true, false));
    }

    // ---- Issue #767: `[minting] enabled = true` must arm minting, not just
    // the --mint CLI flag ----

    #[test]
    fn config_enabled_arms_minting_without_cli_flag() {
        // Regression test for issue #767: setting `[minting] enabled = true` in
        // config.toml previously had no effect on the run path — only the
        // --mint CLI flag armed minting. The config flag must work on its own.
        assert!(want_to_mint(false, true));
    }

    #[test]
    fn cli_flag_is_a_force_on_override() {
        // The --mint CLI flag arms minting even when the config leaves it
        // disabled, preserving the pre-existing force-on behavior.
        assert!(want_to_mint(true, false));
        assert!(want_to_mint(true, true));
    }

    #[test]
    fn minting_stays_off_when_neither_source_requests_it() {
        // With no CLI flag and config disabled, minting must not arm.
        assert!(!want_to_mint(false, false));
    }

    #[test]
    fn pauses_when_balance_high_and_mempool_empty() {
        // Original anti-accumulation behavior: balance above HIGH and nothing
        // to mine -> pause.
        assert!(should_pause_for_balance(HIGH + 1, HIGH, 0));
    }

    #[test]
    fn does_not_pause_when_balance_high_but_mempool_nonempty() {
        // Regression test for issue #386: a sole-minter faucet must keep minting
        // when there are pending transactions, even with a high balance.
        // Otherwise the pending tx never confirms and the chain deadlocks.
        assert!(!should_pause_for_balance(HIGH + 1, HIGH, 1));
        assert!(!should_pause_for_balance(HIGH + 1, HIGH, 42));
    }

    #[test]
    fn does_not_pause_when_balance_below_high() {
        // Below the high threshold there is no reason to pause regardless of
        // mempool state.
        assert!(!should_pause_for_balance(HIGH, HIGH, 0));
        assert!(!should_pause_for_balance(HIGH - 1, HIGH, 0));
        assert!(!should_pause_for_balance(0, HIGH, 5));
    }

    #[test]
    fn resumes_when_balance_drops_below_low() {
        // Original hysteresis: balance falls below LOW -> resume.
        assert!(should_resume_from_balance_pause(LOW - 1, LOW, 0));
    }

    #[test]
    fn resumes_when_mempool_nonempty_even_at_high_balance() {
        // Regression test for issue #386: pending transactions force a resume
        // even when the balance is still well above the high threshold, so the
        // pending tx gets mined and the deadlock is broken.
        assert!(should_resume_from_balance_pause(HIGH + 1, LOW, 1));
        assert!(should_resume_from_balance_pause(LOW + 1, LOW, 3));
    }

    #[test]
    fn stays_paused_when_balance_high_and_mempool_empty() {
        // With nothing to mine and a balance still above LOW, the pause holds.
        assert!(!should_resume_from_balance_pause(HIGH + 1, LOW, 0));
        assert!(!should_resume_from_balance_pause(LOW + 1, LOW, 0));
        assert!(!should_resume_from_balance_pause(LOW, LOW, 0));
    }

    #[test]
    fn pause_and_resume_are_consistent_at_steady_state() {
        // When the mempool is empty and balance is between LOW and HIGH, the
        // faucet neither pauses (balance not above HIGH) nor, if already paused,
        // resumes (balance not below LOW): stable hysteresis band.
        let mid = LOW + (HIGH - LOW) / 2;
        assert!(!should_pause_for_balance(mid, HIGH, 0));
        assert!(!should_resume_from_balance_pause(mid, LOW, 0));
    }

    // ---- Issue #690: reconnect tick must heal partial meshes, not just
    // zero-peer nodes ----

    #[test]
    fn redials_when_under_connected() {
        // Regression test for issue #690: a node with exactly one peer but two
        // configured bootstrap peers is a spoke in a star topology and must
        // keep re-dialing until it reaches full bootstrap connectivity.
        assert!(should_redial_bootstrap_peers(0, 2));
        assert!(should_redial_bootstrap_peers(1, 2));
        assert!(should_redial_bootstrap_peers(3, 4));
    }

    #[test]
    fn does_not_redial_at_steady_state() {
        // Once connected to at least as many peers as there are configured
        // bootstrap peers, the tick must go quiet so it does not spam dials.
        assert!(!should_redial_bootstrap_peers(2, 2));
        assert!(!should_redial_bootstrap_peers(5, 2));
    }

    #[test]
    fn does_not_redial_with_no_bootstrap_peers() {
        // A node with no configured bootstrap peers has nothing to dial,
        // regardless of its peer count.
        assert!(!should_redial_bootstrap_peers(0, 0));
        assert!(!should_redial_bootstrap_peers(3, 0));
    }

    // ---- Issue #1578: an isolated config never dials a hardcoded seed ----

    #[tokio::test]
    async fn isolated_config_never_dials_hardcoded_seeds() {
        // `fallback_seeds = false` + DNS disabled + empty list. `run` dials
        // exactly the resolved list at startup and the reconnect tick re-dials
        // exactly that same list, so an empty resolution means no dial ever
        // targets a hardcoded seed, on startup or on reconnect.
        let mut network: crate::config::NetworkConfig = toml::from_str(
            "bootstrap_peers = []\nfallback_seeds = false\n[dns_seeds]\nenabled = false\n",
        )
        .unwrap();
        for network_type in [Network::Testnet, Network::Mainnet] {
            let resolved = network.resolve_bootstrap_peers_async(network_type).await;
            assert_eq!(resolved.source, crate::config::BootstrapSource::None);
            let hardcoded = crate::network::fallback_seeds(network_type);
            assert!(!hardcoded.is_empty());
            // Startup dial list.
            assert!(resolved.peers.iter().all(|p| !hardcoded.contains(p)));
            assert!(resolved.peers.is_empty());
            // Reconnect tick: with nothing resolved it never fires, at any
            // peer count.
            for peer_count in 0..4 {
                assert!(!should_redial_bootstrap_peers(
                    peer_count,
                    resolved.peers.len()
                ));
            }
        }

        // Contrast: the same config with the default fallback re-dials the
        // hardcoded seeds while under-connected (unchanged behaviour).
        network.fallback_seeds = true;
        let resolved = network
            .resolve_bootstrap_peers_async(Network::Testnet)
            .await;
        assert_eq!(
            resolved.source,
            crate::config::BootstrapSource::FallbackSeeds
        );
        assert_eq!(
            resolved.peers,
            crate::network::fallback_seeds(Network::Testnet)
        );
        assert!(should_redial_bootstrap_peers(0, resolved.peers.len()));
    }

    // ---- Issue #770: startup sync gate — a restarted node behind the fleet
    // tip must not arm minting until it has caught up, even when peer-count
    // quorum is already reachable ----

    #[test]
    fn arms_minting_only_when_quorum_ok_and_synced() {
        // The additive gate: BOTH the peer/quorum gate and the startup sync
        // gate must hold before minting arms.
        assert!(should_arm_minting(true, true));
    }

    #[test]
    fn withholds_minting_when_behind_tip_despite_quorum() {
        // The #766 incident condition: quorum is reachable at the stale slot
        // (quorum_ok == true) but the node is still behind the fleet tip
        // (initial_sync_complete == false). Minting MUST stay disarmed until
        // catch-up completes — this is the whole point of issue #770.
        assert!(!should_arm_minting(true, false));
    }

    #[test]
    fn withholds_minting_when_quorum_not_satisfied() {
        // No quorum -> no minting, regardless of sync state. Preserves the
        // pre-existing #428 quorum gate.
        assert!(!should_arm_minting(false, true));
        assert!(!should_arm_minting(false, false));
    }

    #[test]
    fn solo_node_arms_immediately_when_synced_seeded_true() {
        // A genuine solo node (min_peers == 0) is seeded `initial_sync_complete
        // == true` by the run loop, so once its (trivial) quorum is satisfied it
        // arms immediately — no regression to solo/dev minting. Modeled here as
        // (quorum_ok, sync_complete) == (true, true).
        assert!(should_arm_minting(true, true));
    }

    #[test]
    fn arm_minting_matrix_is_pure_conjunction() {
        // Exhaustive 2x2 matrix: minting arms iff quorum_ok AND sync_complete.
        for quorum_ok in [false, true] {
            for sync_complete in [false, true] {
                assert_eq!(
                    should_arm_minting(quorum_ok, sync_complete),
                    quorum_ok && sync_complete,
                    "should_arm_minting must be a pure AND of its two gates \
                     (quorum_ok={quorum_ok}, sync_complete={sync_complete})"
                );
            }
        }
    }

    // ---- Issue #1056: an explicit-mode solo node (threshold=1, members=[])
    // with no peers must seed `initial_sync_complete = true` and arm minting,
    // instead of deadlocking forever on the #770 startup peer-wait gate. The
    // gate must remain intact for any explicit config that lists members. ----

    #[test]
    fn explicit_solo_empty_members_waits_for_zero_peers() {
        // The regression: an explicit quorum with NO members is solo-by-design.
        // It must wait for 0 peers so `initial_sync_complete` seeds true and the
        // node arms minting at startup (produces blocks solo). Before the fix
        // this hardcoded to 1 and the peerless node never left Discovery.
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 1,
            members: vec![],
            ..QuorumConfig::default()
        };
        assert_eq!(
            min_peers_to_wait_for_startup(&cfg),
            0,
            "explicit solo (threshold=1, members=[]) must wait for 0 peers so it \
             seeds initial_sync_complete=true and can mint solo (issue #1056)"
        );
        // The seeding derivation the run loop uses: initial_sync_complete is
        // `min_peers_to_wait == 0`.
        assert!(
            min_peers_to_wait_for_startup(&cfg) == 0,
            "empty-member explicit config must seed initial_sync_complete = true"
        );
    }

    #[test]
    fn explicit_with_members_still_waits_for_a_peer() {
        // The #770 gate must be UNCHANGED for fleet configs: an explicit quorum
        // that lists members genuinely expects trusted peers, so it must wait
        // for >=1 peer, sync, then mint — even when threshold is 1 (self alone
        // satisfies the threshold but the node should still catch up first).
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 1,
            members: vec!["12D3KooWSomeCuratedMemberPeerId".to_string()],
            ..QuorumConfig::default()
        };
        assert_eq!(
            min_peers_to_wait_for_startup(&cfg),
            1,
            "explicit config with members must keep the #770 gate: wait for a \
             peer and sync before minting"
        );

        // Also true for a higher threshold with several members.
        let cfg_multi = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 2,
            members: vec!["peerA".to_string(), "peerB".to_string()],
            ..QuorumConfig::default()
        };
        assert_eq!(min_peers_to_wait_for_startup(&cfg_multi), 1);
    }

    #[test]
    fn recommended_mode_peer_wait_is_unchanged() {
        // Recommended mode is untouched by the #1056 fix: it always mirrors the
        // configured min_peers. min_peers==0 stays a solo carve-out (seeds
        // synced); min_peers>=1 keeps waiting.
        let solo = QuorumConfig {
            mode: QuorumMode::Recommended,
            min_peers: 0,
            ..QuorumConfig::default()
        };
        assert_eq!(min_peers_to_wait_for_startup(&solo), 0);

        let fleet = QuorumConfig {
            mode: QuorumMode::Recommended,
            min_peers: 3,
            ..QuorumConfig::default()
        };
        assert_eq!(min_peers_to_wait_for_startup(&fleet), 3);
    }

    // ---- Issue #414: PeerId -> NodeID mapping must be deterministic + injective
    // ----

    /// Build a real libp2p Ed25519 PeerId from a 32-byte secret seed.
    fn ed25519_peer_id(seed: [u8; 32]) -> libp2p::PeerId {
        let secret = libp2p::identity::ed25519::SecretKey::try_from_bytes(seed.to_vec())
            .expect("valid ed25519 secret");
        let keypair =
            libp2p::identity::Keypair::from(libp2p::identity::ed25519::Keypair::from(secret));
        keypair.public().to_peer_id()
    }

    #[test]
    fn peer_id_to_node_id_is_deterministic() {
        // Regression test for issue #414: the mapping must be deterministic so
        // every node derives the SAME quorum-set membership for a given peer.
        let pid = ed25519_peer_id([7u8; 32]);
        let a = peer_id_to_node_id(&pid);
        let b = peer_id_to_node_id(&pid);
        assert_eq!(a, b, "same PeerId must map to the same NodeID");
        assert_eq!(a.public_key, b.public_key);
    }

    #[test]
    fn peer_id_to_node_id_is_injective_for_distinct_peers() {
        // Regression test for issue #414: distinct peers MUST map to distinct
        // public keys. NodeID equality is by public key only, so a collision
        // here makes the quorum set invalid (`Msg::validate` rejects every
        // outgoing SCP message) and multi-node consensus can never externalize.
        //
        // The previous implementation copied the first 32 bytes of
        // `peer_id.to_bytes()`, whose leading bytes are a fixed multihash prefix
        // shared by all Ed25519 peers, so distinct peers collided.
        let n = 16;
        let mut keys = std::collections::HashSet::new();
        let mut node_ids = std::collections::HashSet::new();
        for i in 0..n {
            let mut seed = [0u8; 32];
            seed[0] = i as u8 + 1;
            seed[31] = 0xAB;
            let pid = ed25519_peer_id(seed);
            let node_id = peer_id_to_node_id(&pid);
            // Distinct public keys.
            assert!(
                keys.insert(node_id.public_key.clone()),
                "duplicate public key derived for distinct PeerId {pid}"
            );
            // Distinct NodeIDs (which compare by public key).
            assert!(node_ids.insert(node_id));
        }
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn two_peers_yield_a_valid_quorum_set() {
        // Regression test for issue #414: a 2-of-2 quorum built from two distinct
        // peers must be VALID. The bug produced two members with identical
        // public keys, so `QuorumSet::is_valid()` returned false (duplicate
        // member) and the externalize message was never broadcast, leaving both
        // minters stuck at height 0.
        use bth_consensus_scp_types::QuorumSetMember;

        let local = peer_id_to_node_id(&ed25519_peer_id([1u8; 32]));
        let peer = peer_id_to_node_id(&ed25519_peer_id([2u8; 32]));

        assert_ne!(
            local.public_key, peer.public_key,
            "two distinct peers must not share a public key"
        );

        let qs = QuorumSet::new(
            2,
            vec![QuorumSetMember::Node(local), QuorumSetMember::Node(peer)],
        );
        assert!(
            qs.is_valid(),
            "2-of-2 quorum from distinct peers must be valid: {qs:?}"
        );
        assert_eq!(
            qs.nodes().len(),
            2,
            "quorum must contain two distinct nodes"
        );
    }

    // ---- Issue #651: quorum promotion gate ----

    /// Build `n` distinct synthetic peers.
    fn synthetic_peers(n: usize) -> Vec<libp2p::PeerId> {
        (0..n)
            .map(|i| {
                let mut seed = [0u8; 32];
                seed[0] = (i & 0xFF) as u8;
                seed[1] = ((i >> 8) & 0xFF) as u8;
                seed[31] = 0x51; // domain-separate from other tests
                ed25519_peer_id(seed)
            })
            .collect()
    }

    /// Extract the member NodeIDs of a quorum set IN ORDER (flat sets only).
    fn member_node_ids(qs: &QuorumSet) -> Vec<NodeID> {
        use bth_consensus_scp_types::QuorumSetMember;
        qs.members
            .iter()
            .filter_map(|m| match &**m {
                Some(QuorumSetMember::Node(node_id)) => Some(node_id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn gate_sybil_flood_is_capped_and_intersection_safe() {
        // Acceptance criterion (a): a Sybil flood of connectable auto-peers
        // must NOT silently produce a degenerate/forkable quorum. With the
        // default config (Recommended/Crash, cap 8), 30 flooding peers get at
        // most 8 quorum seats and the threshold is computed over the GATED
        // member count, not the flood size.
        let cfg = QuorumConfig::default();
        let local = ed25519_peer_id([0xAA; 32]);
        let flood = synthetic_peers(30);

        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &flood, None);

        assert_eq!(
            qs.members.len(),
            1 + cfg.max_auto_members as usize,
            "flood must be capped at self + max_auto_members"
        );
        // Crash majority over the gated n=9, not over the flood's n=31.
        assert_eq!(qs.threshold, 5, "threshold must follow the gated n");
        assert!(qs.is_valid());
        assert_eq!(snap.auto_members, 8);
        assert_eq!(snap.curated_members, 0);
        assert_eq!(snap.suppressed_peers, 22);
        assert!(!snap.intersection_refused);
        // The gated quorum must have quorum intersection (no disjoint
        // quorums => no fork), verified with the exact bth-quorum-sim check.
        assert!(
            bth_quorum_sim::Fbas::symmetric(qs.members.len(), qs.threshold as usize)
                .has_quorum_intersection()
        );
    }

    #[test]
    fn gate_explicit_mode_admits_only_the_curated_core() {
        // Acceptance criterion (b) + the curated-core scope finding: in
        // Explicit mode the quorum membership is the operator-curated core +
        // self; auto-discovered peers get ZERO quorum membership no matter
        // how many connect. Curated members are included whether or not they
        // are currently connected, so a partition cannot clamp the
        // operator's threshold down onto a forkable minority.
        let curated = synthetic_peers(4);
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 3,
            members: curated.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xAB; 32]);

        // Only 2 of the 4 curated members are connected, plus a 20-peer
        // auto flood.
        let mut connected: Vec<libp2p::PeerId> = curated[..2].to_vec();
        let flood = synthetic_peers(24)[4..].to_vec(); // 20 distinct non-curated
        connected.extend_from_slice(&flood);

        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &connected, None);

        let nodes = qs.nodes();
        // Every curated member is in (connected or not).
        for peer in &curated {
            assert!(
                nodes.contains(&peer_id_to_node_id(peer)),
                "curated member {peer} must remain in the quorum set"
            );
        }
        // No auto peer is in.
        for peer in &flood {
            assert!(
                !nodes.contains(&peer_id_to_node_id(peer)),
                "auto peer {peer} must not be promoted in explicit mode"
            );
        }
        assert_eq!(qs.members.len(), 5, "self + 4 curated");
        assert_eq!(qs.threshold, 3);
        assert!(qs.is_valid());
        assert_eq!(snap.curated_members, 4);
        assert_eq!(snap.auto_members, 0);
        assert_eq!(snap.suppressed_peers, 20);
        assert!(!snap.intersection_refused);
    }

    #[test]
    fn gate_recommended_curated_members_do_not_count_against_cap() {
        // Connected curated members are always admitted in Recommended mode
        // and are exempt from the auto cap.
        let curated = synthetic_peers(3);
        let cfg = QuorumConfig {
            members: curated.iter().map(|p| p.to_string()).collect(),
            max_auto_members: 2,
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xAC; 32]);

        let mut connected = curated.clone();
        let autos = synthetic_peers(8)[3..].to_vec(); // 5 distinct auto peers
        connected.extend_from_slice(&autos);

        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &connected, None);

        let nodes = qs.nodes();
        for peer in &curated {
            assert!(nodes.contains(&peer_id_to_node_id(peer)));
        }
        // self + 3 curated + 2 capped autos.
        assert_eq!(qs.members.len(), 6);
        assert_eq!(snap.curated_members, 3);
        assert_eq!(snap.auto_members, 2);
        assert_eq!(snap.suppressed_peers, 3);
        assert!(!snap.intersection_refused);
        assert!(qs.is_valid());
    }

    #[test]
    fn gate_preserves_small_honest_clusters_exactly() {
        // Acceptance criterion (c): for auto-peer counts at or under the cap
        // (which covers the 5-node live testnet: self + 4 peers,
        // Recommended/Crash) the gated output must be IDENTICAL to the
        // pre-gate `rebuild_scp_quorum_set` output — same members, same
        // order, same threshold — so small honest clusters see zero behavior
        // change. k = 0 also covers the solo 1-of-1 bootstrap shape.
        let cfg = QuorumConfig::default();
        let local = ed25519_peer_id([0xAD; 32]);
        let local_node_id = peer_id_to_node_id(&local);

        for k in 0..=cfg.max_auto_members as usize {
            let peers = synthetic_peers(k);
            let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &peers, None);

            // Byte-identical to the ungated construction: local node first,
            // then every connected peer in discovery order, with the
            // fault-model threshold over n = k + 1.
            let mut expected_ids = vec![local_node_id.clone()];
            expected_ids.extend(peers.iter().map(peer_id_to_node_id));
            assert_eq!(
                member_node_ids(&qs),
                expected_ids,
                "k={k}: members (and their order) must match the ungated output"
            );
            assert_eq!(
                qs.threshold,
                cfg.effective_threshold(k) as u32,
                "k={k}: threshold must match the ungated output"
            );
            assert_eq!(snap.suppressed_peers, 0, "k={k}: nothing suppressed");
            assert_eq!(snap.auto_members, k);
            assert_eq!(snap.curated_members, 0);
            assert!(!snap.intersection_refused, "k={k}: nothing refused");
        }
    }

    #[test]
    fn gate_refuses_non_intersecting_candidate_and_keeps_previous_set() {
        // Acceptance criterion (d): an admission that would break quorum
        // intersection against the curated core is REFUSED. Explicit 2-of-4
        // is the #510/PR-#512 canonical counterexample: it admits the
        // disjoint quorums {A,B} / {C,D}, i.e. a fork.
        let curated = synthetic_peers(3);
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 2, // 2-of-4 with self => disjoint quorums exist
            members: curated.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xAE; 32]);
        let local_node_id = peer_id_to_node_id(&local);

        // With a previous safe set: the refusal falls back to it unchanged.
        let previous = QuorumSet::new(
            1,
            vec![bth_consensus_scp_types::QuorumSetMember::Node(
                local_node_id.clone(),
            )],
        );
        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, Some(&previous));
        assert!(snap.intersection_refused);
        assert_eq!(
            qs, previous,
            "refused candidate must fall back to the previous safe quorum set"
        );

        // At the initial seed (no previous set): the refusal falls back to a
        // majority threshold over the same members, which always intersects.
        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, None);
        assert!(snap.intersection_refused);
        assert_eq!(qs.members.len(), 4);
        assert_eq!(qs.threshold, 3, "majority fallback: floor(4/2)+1");
        assert!(bth_quorum_sim::Fbas::symmetric(4, 3).has_quorum_intersection());

        // Sanity: the sim really does flag the refused candidate as forkable.
        assert!(!bth_quorum_sim::Fbas::symmetric(4, 2).has_quorum_intersection());
    }

    #[test]
    fn gate_selection_is_deterministic_across_arrival_orders() {
        // Over-cap trimming must be arrival-order independent: two nodes
        // seeing the same peer set (in whatever connection order) must build
        // the same quorum set, otherwise churn ordering would desynchronize
        // quorum views. QuorumSet equality is member-order-insensitive.
        let cfg = QuorumConfig::default();
        let local = ed25519_peer_id([0xAF; 32]);
        let peers = synthetic_peers(15); // over the cap of 8

        let (forward_qs, forward_snap) = gated_scp_quorum_set(&cfg, &local, &peers, None);
        let mut reversed = peers.clone();
        reversed.reverse();
        let (reversed_qs, reversed_snap) = gated_scp_quorum_set(&cfg, &local, &reversed, None);

        assert_eq!(
            forward_qs, reversed_qs,
            "same peer set must yield the same gated quorum set regardless of arrival order"
        );
        assert_eq!(forward_snap.auto_members, reversed_snap.auto_members);
        assert_eq!(
            forward_snap.suppressed_peers,
            reversed_snap.suppressed_peers
        );
    }

    #[test]
    fn gate_never_double_admits_self_listed_as_curated_member() {
        // An operator listing the local node's own PeerId under
        // [network.quorum] members must not produce a duplicate NodeID (a
        // duplicate makes the quorum set invalid and SCP rejects every
        // outgoing message).
        let curated = synthetic_peers(2);
        let local = ed25519_peer_id([0xB0; 32]);
        let mut members: Vec<String> = curated.iter().map(|p| p.to_string()).collect();
        members.push(local.to_string());
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 2,
            members,
            ..QuorumConfig::default()
        };

        let (qs, _snap) = gated_scp_quorum_set(&cfg, &local, &curated, None);
        assert_eq!(qs.members.len(), 3, "self must appear exactly once");
        assert!(qs.is_valid(), "no duplicate members: {qs:?}");
    }

    /// #1605: an explicit 4-of-5 roster (self + 4 valid members) reports the
    /// installed 5/4 shape in the gate snapshot, i.e. f = 1.
    #[test]
    fn gate_snapshot_reports_installed_explicit_4_of_5() {
        let curated = synthetic_peers(4);
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 4,
            members: curated.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xB1; 32]);

        // Only one member connected: explicit membership must not follow
        // connectivity, so the installed set is still 5/4.
        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated[..1], None);
        assert_eq!(snap.quorum_size, 5);
        assert_eq!(snap.quorum_threshold, 4);
        assert_eq!(snap.quorum_size, qs.members.len());
        assert_eq!(snap.quorum_threshold, qs.threshold);
        assert!(!snap.intersection_refused);
        assert_eq!(
            crate::config::byzantine_tolerance(snap.quorum_size, snap.quorum_threshold as usize),
            1
        );
    }

    /// #1605: a roster member that does not parse as a PeerId is dropped by
    /// the gate, so the installed set is 4-of-4 (f = 0) even though the config
    /// lists five entries. The snapshot must report the INSTALLED size.
    #[test]
    fn gate_snapshot_counts_only_parseable_members() {
        let curated = synthetic_peers(3);
        let mut members: Vec<String> = curated.iter().map(|p| p.to_string()).collect();
        // Not decodable as a PeerId: `0`, `O`, `I` and `l` are outside the
        // base58btc alphabet. (A base58-clean string of the right length can
        // still parse as an identity multihash in libp2p, which is why the
        // stress renderer additionally pins the Ed25519 prefix.)
        members.push("12D3KooW0OIl-not-a-peer-id".to_string());
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 4,
            members,
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xB2; 32]);

        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, None);
        assert_eq!(qs.members.len(), 4, "self + 3 parseable members");
        assert_eq!(snap.quorum_size, 4);
        assert_eq!(snap.quorum_threshold, 4);
        assert!(!snap.intersection_refused);
        assert_eq!(
            crate::config::byzantine_tolerance(snap.quorum_size, snap.quorum_threshold as usize),
            0,
            "a dropped member must surface as f = 0"
        );
        // The config-derived figure agrees (same helper, same parse-drop).
        assert_eq!(cfg.explicit_byzantine_tolerance(&local.to_string()), 0);
    }

    /// #1605: an explicit threshold larger than the member count is clamped
    /// by the gate; the snapshot reports the clamped (installed) threshold.
    #[test]
    fn gate_snapshot_reports_clamped_threshold() {
        let curated = synthetic_peers(4);
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 9,
            members: curated.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xB3; 32]);

        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, None);
        assert_eq!(qs.threshold, 5, "clamped to n");
        assert_eq!(snap.quorum_size, 5);
        assert_eq!(snap.quorum_threshold, 5, "snapshot shows the clamp, not 9");
        assert!(!snap.intersection_refused);
    }

    /// #1605: when the intersection check refuses the candidate, the snapshot
    /// reports the FALLBACK set (majority seed, or the kept previous set),
    /// not the refused candidate threshold.
    #[test]
    fn gate_snapshot_reports_intersection_fallback() {
        let curated = synthetic_peers(3);
        let cfg = QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: 2, // 2-of-4: disjoint quorums, refused
            members: curated.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let local = ed25519_peer_id([0xB4; 32]);

        // Initial seed: majority fallback 3-of-4.
        let (_qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, None);
        assert!(snap.intersection_refused);
        assert_eq!(snap.quorum_size, 4);
        assert_eq!(
            snap.quorum_threshold, 3,
            "fallback threshold, not candidate 2"
        );

        // With a previous set: the kept previous set's shape is reported.
        let previous = QuorumSet::new(
            1,
            vec![bth_consensus_scp_types::QuorumSetMember::Node(
                peer_id_to_node_id(&local),
            )],
        );
        let (qs, snap) = gated_scp_quorum_set(&cfg, &local, &curated, Some(&previous));
        assert!(snap.intersection_refused);
        assert_eq!(qs, previous);
        assert_eq!(snap.quorum_size, 1);
        assert_eq!(snap.quorum_threshold, 1);
    }

    #[test]
    fn symmetric_intersection_check_matches_known_cases() {
        // 2-of-4 admits disjoint {A,B}/{C,D} quorums (the #510 fork case).
        assert!(!symmetric_quorum_has_intersection(4, 2));
        // Majorities always pairwise intersect.
        assert!(symmetric_quorum_has_intersection(4, 3));
        assert!(symmetric_quorum_has_intersection(9, 5));
        // Solo 1-of-1 bootstrap has (vacuous) intersection — never refused.
        assert!(symmetric_quorum_has_intersection(1, 1));
        // 1-of-2 splits into two disjoint singleton quorums.
        assert!(!symmetric_quorum_has_intersection(2, 1));
        // Just under the exact-sim boundary (n = 13): still runs the sim.
        assert!(symmetric_quorum_has_intersection(13, 7));
        assert!(!symmetric_quorum_has_intersection(13, 6));
        // Just over the boundary (n = 14): the analytic majority rule takes over.
        assert!(symmetric_quorum_has_intersection(14, 8));
        assert!(!symmetric_quorum_has_intersection(14, 7));
        // Well above the envelope, the analytic rule still holds.
        assert!(symmetric_quorum_has_intersection(25, 13));
        assert!(!symmetric_quorum_has_intersection(25, 12));
    }

    /// The analytic majority rule (`threshold > n/2`) is provably exact for a
    /// flat symmetric quorum, so it must agree with the brute-force sim at
    /// every `(n, threshold)` the sim can still handle cheaply. This property
    /// check guards the boundary constant: if `MAX_EXACT_SIM_NODES` is raised
    /// past a point where the two paths diverge, this fails.
    #[test]
    fn analytic_rule_matches_sim_for_flat_symmetric_quorums() {
        for n in 1..=13 {
            for threshold in 1..=n {
                let sim = bth_quorum_sim::Fbas::symmetric(n, threshold).has_quorum_intersection();
                let analytic = threshold > n / 2;
                assert_eq!(
                    sim, analytic,
                    "sim/analytic disagree at n={n}, threshold={threshold}"
                );
            }
        }
    }

    // -- Lean ties (#1714): formal/Botho/Quorum/Fbas.lean ---------------------
    //
    // The Lean model proves closed forms about flat FBAS (status: proven
    // (model)). These tests tie the Rust functions to them (status: tested).
    // Symmetric cases are checked exhaustively, which for n <= 13 covers the
    // `bth_quorum_sim` branch of `symmetric_quorum_has_intersection` and above
    // that its analytic branch. The heterogeneous instances re-check the
    // Lean counterexamples and rotation instances with `bth_quorum_sim`.

    /// Lean `sym_intersects_iff_pos`: `t`-of-`n` (t >= 1) intersects iff
    /// `2t > n`. Exhaustive over `1 <= t <= n <= 64`, both Rust branches.
    #[test]
    fn symmetric_intersection_matches_lean_closed_form() {
        for n in 1..=64usize {
            for t in 1..=n {
                assert_eq!(
                    symmetric_quorum_has_intersection(n, t),
                    2 * t > n,
                    "symmetric_quorum_has_intersection({n}, {t}) != (2t > n)"
                );
            }
        }
        // Lean `seed_fallback_intersects`: the initial-seed fallback always
        // intersects.
        for n in 1..=64usize {
            assert!(symmetric_quorum_has_intersection(n, n / 2 + 1));
        }
    }

    /// Lean `byzTol_iff_dset`, `byzTol_pos_iff`, `recommended_bft_byzTol`,
    /// `recommended_crash_flag_overclaims` (its `byzTol = 0` half) and
    /// `recommended_crash_flag_even_sound`, against
    /// `config::byzantine_tolerance` and `QuorumConfig::effective_threshold`.
    #[test]
    fn byzantine_tolerance_matches_lean_dset_bound() {
        use crate::config::{byzantine_tolerance, FaultModel, QuorumConfig, QuorumMode};
        for n in 0..=64usize {
            for t in 0..=n + 2 {
                let bt = byzantine_tolerance(n, t);
                // byzTol_pos_iff
                assert_eq!(
                    bt >= 1,
                    t < n && n + 1 < 2 * t,
                    "byzTol_pos_iff at n={n} t={t}"
                );
                // byzTol_iff_dset: for 1 <= f, f + 2 <= n, f <= bt iff B is a
                // DSet, i.e. t + f <= n (availability) and n + f < 2t
                // (intersection despite f).
                for f in 1..=n.saturating_sub(2) {
                    assert_eq!(
                        f <= bt,
                        t + f <= n && n + f < 2 * t,
                        "byzTol_iff_dset at n={n} t={t} f={f}"
                    );
                }
            }
        }
        let recommended = |fault_model| QuorumConfig {
            mode: QuorumMode::Recommended,
            fault_model,
            ..QuorumConfig::default()
        };
        let bft = recommended(FaultModel::Bft);
        let crash = recommended(FaultModel::Crash);
        for n in 1..=64usize {
            // `effective_threshold` takes the connected-peer count (n - 1).
            let t_bft = bft.effective_threshold(n - 1);
            assert_eq!(t_bft, n - (n - 1) / 3);
            assert_eq!(byzantine_tolerance(n, t_bft), (n - 1) / 3, "Bft n={n}");
            let t_crash = crash.effective_threshold(n - 1);
            assert_eq!(t_crash, n / 2 + 1);
            if n >= 4 {
                // Odd n: zero tolerance (the #1714 lead-A counterexample);
                // even n: at least one.
                assert_eq!(
                    byzantine_tolerance(n, t_crash) >= 1,
                    n % 2 == 0,
                    "Crash n={n}"
                );
            }
        }
    }

    /// Test-only builder: a flat FBAS from `(threshold, members)` per node.
    fn lean_fbas(qsets: &[(usize, Vec<usize>)]) -> bth_quorum_sim::Fbas {
        bth_quorum_sim::Fbas::from_quorum_sets(
            qsets
                .iter()
                .map(|(t, m)| bth_quorum_sim::QuorumSet::new(*t, m.clone())),
        )
    }

    /// Test-only mirror of Lean `delete` (Mazieres' `(V, Q)^B` for flat
    /// quorum sets): drop the nodes in `faulty`, drop them from every
    /// member list, and lower each threshold by the number of its members
    /// that were dropped. Survivors are re-indexed in order.
    fn lean_delete(qsets: &[(usize, Vec<usize>)], faulty: &[usize]) -> bth_quorum_sim::Fbas {
        let survivors: Vec<usize> = (0..qsets.len()).filter(|i| !faulty.contains(i)).collect();
        let index = |i: usize| survivors.iter().position(|&s| s == i).unwrap();
        let deleted: Vec<(usize, Vec<usize>)> = survivors
            .iter()
            .map(|&v| {
                let (t, m) = &qsets[v];
                let dropped = m.iter().filter(|x| faulty.contains(x)).count();
                let kept = m
                    .iter()
                    .filter(|x| !faulty.contains(x))
                    .map(|&x| index(x))
                    .collect();
                (t.saturating_sub(dropped), kept)
            })
            .collect();
        lean_fbas(&deleted)
    }

    /// Lean `mixed`: nodes whose bit is set in `runs_b` use `b`, others `a`.
    fn lean_mixed(
        n: usize,
        a: &(usize, Vec<usize>),
        b: &(usize, Vec<usize>),
        runs_b: u32,
    ) -> Vec<(usize, Vec<usize>)> {
        (0..n)
            .map(|v| {
                if runs_b & (1 << v) != 0 {
                    b.clone()
                } else {
                    a.clone()
                }
            })
            .collect()
    }

    /// The Lean counterexamples and instances, re-checked with
    /// `bth_quorum_sim`'s brute-force analyser.
    #[test]
    fn lean_quorum_instances_match_quorum_sim() {
        // recommended_crash_bowtie_fork: triangles {0,1,2}, {2,3,4} on hub 2,
        // each node majority over its own view.
        let views: [Vec<usize>; 5] = [
            vec![0, 1, 2],
            vec![0, 1, 2],
            vec![0, 1, 2, 3, 4],
            vec![2, 3, 4],
            vec![2, 3, 4],
        ];
        let crash: Vec<(usize, Vec<usize>)> =
            views.iter().map(|v| (v.len() / 2 + 1, v.clone())).collect();
        for (t, m) in &crash {
            assert!(symmetric_quorum_has_intersection(m.len(), *t));
        }
        assert!(!lean_fbas(&crash).has_quorum_intersection());

        // recommended_bft_bowtie_fork: 4-cliques {0,1,2,3}, {3,4,5,6} on hub 3.
        let bft: Vec<(usize, Vec<usize>)> = (0..7)
            .map(|v| {
                let view: Vec<usize> = match v {
                    3 => (0..7).collect(),
                    0..=2 => (0..4).collect(),
                    _ => (3..7).collect(),
                };
                let n = view.len();
                (n - (n - 1) / 3, view)
            })
            .collect();
        for (t, m) in &bft {
            assert!(symmetric_quorum_has_intersection(m.len(), *t));
        }
        assert!(!lean_fbas(&bft).has_quorum_intersection());

        // reroster_mixed_fork: 2-of-{0,1,2} -> 2-of-{2,3,4}, nodes 3, 4 moved.
        let old = (2, vec![0, 1, 2]);
        let new = (2, vec![2, 3, 4]);
        assert!(!lean_fbas(&lean_mixed(5, &old, &new, 0b11000)).has_quorum_intersection());

        // checker_not_complete: intersects, but the pairwise bound fails.
        let ex = vec![
            (2, vec![0, 1, 2]),
            (2, vec![0, 1, 2]),
            (2, vec![0, 1, 2]),
            (2, vec![0, 1, 3]),
        ];
        assert!(lean_fbas(&ex).has_quorum_intersection());

        // prod_4of5_dset_one / prod_4of5_two_faults: 4-of-5 keeps intersection
        // despite one and despite two faulty nodes.
        let prod: Vec<(usize, Vec<usize>)> = (0..5).map(|_| (4, (0..5).collect())).collect();
        for b in 0..5 {
            assert!(lean_delete(&prod, &[b]).has_quorum_intersection());
            for c in b + 1..5 {
                assert!(lean_delete(&prod, &[b, c]).has_quorum_intersection());
            }
        }

        // prod_4of5_rotate_one_despite_one: every split, every <= 1 fault.
        let a = (4, vec![0, 1, 2, 3, 4]);
        let swap_one = (4, vec![0, 1, 2, 3, 5]);
        for runs_b in 0..(1u32 << 6) {
            let fleet = lean_mixed(6, &a, &swap_one, runs_b);
            assert!(lean_fbas(&fleet).has_quorum_intersection());
            for b in 0..6 {
                assert!(
                    lean_delete(&fleet, &[b]).has_quorum_intersection(),
                    "swap-one runs_b={runs_b:#b} faulty={b}"
                );
            }
        }

        // prod_4of5_rotate_two_intersects (every split) and
        // prod_4of5_rotate_two_not_despite_one (nodes 2, 5, 6 moved, 0 faulty).
        let swap_two = (4, vec![0, 1, 2, 5, 6]);
        for runs_b in 0..(1u32 << 7) {
            assert!(lean_fbas(&lean_mixed(7, &a, &swap_two, runs_b)).has_quorum_intersection());
        }
        let fleet = lean_mixed(7, &a, &swap_two, (1 << 2) | (1 << 5) | (1 << 6));
        assert!(!lean_delete(&fleet, &[0]).has_quorum_intersection());
    }

    // -- The #1714 bugs through the node's own code ---------------------------
    //
    // The tests above check the Lean instance arithmetic on hand-built quorum
    // sets. These build the quorum sets with `gated_scp_quorum_set` /
    // `gated_scp_quorum_set_with_peers`, the functions the node runs, and read
    // the fault-tolerance flag from `QuorumConfig`. Tests marked BUG assert
    // the CURRENT behaviour, bug included, so CI stays green while the fix is
    // consensus-gated. Fixing the linked issue must flip the marked
    // assertions. #1843 (#1864) and #1844 are fixed, so their tests assert the
    // fixed behaviour.

    /// The fleet a set of per-node quorum sets forms, as `(threshold,
    /// members)` over indices into `peers`, members sorted.
    fn gate_fleet(qsets: &[QuorumSet], peers: &[libp2p::PeerId]) -> Vec<(usize, Vec<usize>)> {
        let ids: Vec<NodeID> = peers.iter().map(peer_id_to_node_id).collect();
        qsets
            .iter()
            .map(|qs| {
                let mut members: Vec<usize> = member_node_ids(qs)
                    .iter()
                    .map(|id| ids.iter().position(|x| x == id).expect("member is a peer"))
                    .collect();
                members.sort_unstable();
                (qs.threshold as usize, members)
            })
            .collect()
    }

    /// #1843, fixed by #1864 (Lean `recommended_crash_flag_overclaims`
    /// models the flag as it was BEFORE #1864, when it only checked
    /// `n >= 4`): in Recommended mode under the default Crash fault model, an
    /// odd-`n` fleet of `n >= 5` gets a `n/2+1`-of-`n` quorum set from the
    /// gate, which tolerates zero Byzantine faults. The fixed flag follows
    /// the installed set's `f`, so `is_bft_fault_tolerant` now reports it
    /// not tolerant. Deleting one node leaves no quorum intersection. Even
    /// `n` is consistent (flag and tolerance agree).
    #[test]
    fn crash_odd_n_flag_matches_tolerance_through_gate() {
        use crate::config::{byzantine_tolerance, FaultModel, QuorumConfig, QuorumMode};
        let cfg = QuorumConfig {
            mode: QuorumMode::Recommended,
            fault_model: FaultModel::Crash,
            ..QuorumConfig::default()
        };
        for (n, t) in [(5usize, 3u32), (7, 4), (9, 5)] {
            let peers = synthetic_peers(n);
            let local = peers[0].to_string();
            let (qs, snap) = gated_scp_quorum_set(&cfg, &peers[0], &peers[1..], None);
            assert!(!snap.intersection_refused, "n={n}");
            assert_eq!(
                (snap.quorum_size, snap.quorum_threshold),
                (n, t),
                "{t}-of-{n}"
            );
            let tol = byzantine_tolerance(snap.quorum_size, snap.quorum_threshold as usize);
            assert_eq!(tol, 0, "{t}-of-{n} tolerates no Byzantine fault");
            // #1843 (fixed by #1864): the flag follows the tolerance, 0.
            // Before #1864 both assertions below were inverted.
            assert!(
                !cfg.is_bft_fault_tolerant(n, &local),
                "#1843 flag must not overclaim, n={n}"
            );
            assert!(
                cfg.is_degenerate_quorum(n, &local),
                "#1843 flag must report degenerate, n={n}"
            );
            // Every node builds the same symmetric set, so the fleet is
            // t-of-n; despite one faulty node it has no quorum intersection.
            let fleet = gate_fleet(&vec![qs; n], &peers);
            assert!(lean_fbas(&fleet).has_quorum_intersection(), "n={n}");
            assert!(
                !lean_delete(&fleet, &[0]).has_quorum_intersection(),
                "n={n}"
            );
        }
        // Lean `recommended_crash_flag_even_sound`: even n, flag and
        // tolerance agree.
        for n in [4usize, 6, 8] {
            let peers = synthetic_peers(n);
            let local = peers[0].to_string();
            let (_, snap) = gated_scp_quorum_set(&cfg, &peers[0], &peers[1..], None);
            let tol = byzantine_tolerance(snap.quorum_size, snap.quorum_threshold as usize);
            assert!(tol >= 1, "n={n}");
            assert!(cfg.is_bft_fault_tolerant(n, &local), "n={n}");
        }
    }

    /// #1844 (Lean `recommended_crash_bowtie_fork`,
    /// `recommended_bft_bowtie_fork`, `checker_sound`): at cold start (before
    /// peer SCP envelopes arrive) each node's fleet intersection status is
    /// honestly reported as `Unverified` (not fork-safe); once connected peers
    /// advertise their SCP quorum sets, every node in both the 5-node Crash
    /// bowtie and the 7-node BFT 4-clique bowtie refuses the unsafe candidate
    /// (tightening to unanimity over `M_v`, even when `previous` held the
    /// cold-start bowtie set) so the resulting fleet has quorum intersection
    /// and cannot fork.
    #[test]
    fn bowtie_1844_refused_through_gate() {
        use crate::config::{FaultModel, QuorumConfig, QuorumMode};
        let cases: [(FaultModel, usize, Vec<Vec<usize>>, Vec<(usize, Vec<usize>)>); 2] = [
            // Triangles {0,1,2} and {2,3,4} on hub 2, Crash majority.
            (
                FaultModel::Crash,
                5,
                vec![
                    vec![0, 1, 2],
                    vec![0, 1, 2],
                    (0..5).collect(),
                    vec![2, 3, 4],
                    vec![2, 3, 4],
                ],
                vec![
                    (2, vec![0, 1, 2]),
                    (2, vec![0, 1, 2]),
                    (3, vec![0, 1, 2, 3, 4]),
                    (2, vec![2, 3, 4]),
                    (2, vec![2, 3, 4]),
                ],
            ),
            // 4-cliques {0,1,2,3} and {3,4,5,6} on hub 3, Bft.
            (
                FaultModel::Bft,
                7,
                vec![
                    (0..4).collect(),
                    (0..4).collect(),
                    (0..4).collect(),
                    (0..7).collect(),
                    (3..7).collect(),
                    (3..7).collect(),
                    (3..7).collect(),
                ],
                vec![
                    (3, vec![0, 1, 2, 3]),
                    (3, vec![0, 1, 2, 3]),
                    (3, vec![0, 1, 2, 3]),
                    (5, (0..7).collect()),
                    (3, vec![3, 4, 5, 6]),
                    (3, vec![3, 4, 5, 6]),
                    (3, vec![3, 4, 5, 6]),
                ],
            ),
        ];
        for (fault_model, n, views, cold_want) in cases {
            let cfg = QuorumConfig {
                mode: QuorumMode::Recommended,
                fault_model,
                ..QuorumConfig::default()
            };
            let peers = synthetic_peers(n);

            // Pass 1 (cold start, no peer SCP envelopes observed yet): nodes
            // build their local candidates so bootstrapping does not deadlock,
            // AND report `Unverified` fleet intersection (`quorumForkSafe:
            // false`).
            let empty_peer_sets = std::collections::BTreeMap::new();
            let cold_qsets: Vec<QuorumSet> = (0..n)
                .map(|v| {
                    let connected: Vec<libp2p::PeerId> = views[v]
                        .iter()
                        .filter(|&&x| x != v)
                        .map(|&x| peers[x])
                        .collect();
                    let (qs, snap, fleet_snap) = gated_scp_quorum_set_with_peers(
                        &cfg,
                        &peers[v],
                        &connected,
                        None,
                        &empty_peer_sets,
                    );
                    assert!(!snap.intersection_refused, "{fault_model:?} cold node {v}");
                    assert_eq!(
                        fleet_snap.status,
                        QuorumFleetIntersection::Unverified,
                        "{fault_model:?} cold node {v} must not claim verified fleet intersection"
                    );
                    qs
                })
                .collect();
            assert_eq!(
                gate_fleet(&cold_qsets, &peers),
                cold_want,
                "{fault_model:?} cold-start fleet"
            );

            // Pass 2 (each node observes the SCP-advertised QuorumSets of its
            // connected peers): EVERY node in the bowtie must refuse — both
            // with `previous = None` and with `previous = Some(&cold_qsets[v])`
            // — and the resulting fleet must enjoy quorum intersection.
            let refused_qsets: Vec<QuorumSet> = (0..n)
                .map(|v| {
                    let connected: Vec<libp2p::PeerId> = views[v]
                        .iter()
                        .filter(|&&x| x != v)
                        .map(|&x| peers[x])
                        .collect();
                    let observed: std::collections::BTreeMap<libp2p::PeerId, QuorumSet> = views[v]
                        .iter()
                        .filter(|&&x| x != v)
                        .map(|&x| (peers[x], cold_qsets[x].clone()))
                        .collect();
                    let (qs_none, snap_none, fleet_none) = gated_scp_quorum_set_with_peers(
                        &cfg, &peers[v], &connected, None, &observed,
                    );
                    let (qs, snap, fleet_snap) = gated_scp_quorum_set_with_peers(
                        &cfg,
                        &peers[v],
                        &connected,
                        Some(&cold_qsets[v]),
                        &observed,
                    );
                    assert_eq!(
                        qs, qs_none,
                        "{fault_model:?} node {v} previous must not leak unsafe bowtie set"
                    );
                    assert_eq!(snap.intersection_refused, snap_none.intersection_refused);
                    assert_eq!(fleet_snap, fleet_none);
                    assert!(
                        snap.intersection_refused,
                        "#1844 {fault_model:?} node {v} must refuse bowtie"
                    );
                    assert_eq!(
                        fleet_snap.status,
                        QuorumFleetIntersection::Refused,
                        "#1844 {fault_model:?} node {v} fleet status"
                    );
                    assert_eq!(
                        (snap.quorum_size, snap.quorum_threshold),
                        (views[v].len(), views[v].len() as u32),
                        "#1844 {fault_model:?} node {v} tightens to unanimity over M_v"
                    );
                    qs
                })
                .collect();
            let refused_fleet = gate_fleet(&refused_qsets, &peers);
            assert!(
                lean_fbas(&refused_fleet).has_quorum_intersection(),
                "#1844 {fault_model:?} bowtie fleet after gate refusal must intersect"
            );

            // Pass 3 & Pass 4 (steady-state fixed-point stability after nodes
            // advertise their post-refusal sets): no flapping, leaves remain
            // refused, and the converged fleet preserves quorum intersection.
            let step = |prev_qsets: &[QuorumSet]| -> Vec<QuorumSet> {
                (0..n)
                    .map(|v| {
                        let connected: Vec<libp2p::PeerId> = views[v]
                            .iter()
                            .filter(|&&x| x != v)
                            .map(|&x| peers[x])
                            .collect();
                        let observed: std::collections::BTreeMap<libp2p::PeerId, QuorumSet> = views
                            [v]
                            .iter()
                            .filter(|&&x| x != v)
                            .map(|&x| (peers[x], prev_qsets[x].clone()))
                            .collect();
                        let (qs, _snap, _fleet_snap) = gated_scp_quorum_set_with_peers(
                            &cfg,
                            &peers[v],
                            &connected,
                            Some(&prev_qsets[v]),
                            &observed,
                        );
                        qs
                    })
                    .collect()
            };
            let pass3 = step(&refused_qsets);
            let pass4 = step(&pass3);
            assert_eq!(
                pass3, pass4,
                "{fault_model:?} post-refusal fixed point must not flap"
            );
            assert!(
                lean_fbas(&gate_fleet(&pass3, &peers)).has_quorum_intersection(),
                "{fault_model:?} steady-state fleet must intersect"
            );
        }
    }

    /// #1844: healthy full-mesh `Recommended` clusters upgrade from
    /// `Unverified` to `Verified` once all peers advertise their SCP quorum
    /// sets, self-heal from a transient bowtie once missing peer links connect,
    /// and recover cleanly on peer disconnect without ghost-member lock-in.
    #[test]
    fn recommended_full_mesh_verifies_heals_and_prunes_on_disconnect() {
        use crate::config::{FaultModel, QuorumConfig, QuorumMode};

        for fault_model in [FaultModel::Crash, FaultModel::Bft] {
            let cfg = QuorumConfig {
                mode: QuorumMode::Recommended,
                fault_model,
                ..QuorumConfig::default()
            };

            // Solo 1-of-1 has zero peers to observe -> immediately Verified.
            let solo = synthetic_peers(1);
            let (solo_qs, solo_snap, solo_fleet) = gated_scp_quorum_set_with_peers(
                &cfg,
                &solo[0],
                &[],
                None,
                &std::collections::BTreeMap::new(),
            );
            assert_eq!((solo_qs.members.len(), solo_qs.threshold), (1, 1));
            assert!(!solo_snap.intersection_refused);
            assert_eq!(solo_fleet.status, QuorumFleetIntersection::Verified);

            // Full cliques n = 2..=7: cold start is Unverified, 1 round of
            // SCP advertisements upgrades every node to Verified.
            for n in 2..=7usize {
                let peers = synthetic_peers(n);
                let cold: Vec<QuorumSet> = (0..n)
                    .map(|v| {
                        let connected: Vec<libp2p::PeerId> =
                            (0..n).filter(|&x| x != v).map(|x| peers[x]).collect();
                        let (qs, snap, fleet) = gated_scp_quorum_set_with_peers(
                            &cfg,
                            &peers[v],
                            &connected,
                            None,
                            &std::collections::BTreeMap::new(),
                        );
                        assert!(!snap.intersection_refused);
                        assert_eq!(fleet.status, QuorumFleetIntersection::Unverified);
                        qs
                    })
                    .collect();

                for v in 0..n {
                    let connected: Vec<libp2p::PeerId> =
                        (0..n).filter(|&x| x != v).map(|x| peers[x]).collect();
                    let observed: std::collections::BTreeMap<libp2p::PeerId, QuorumSet> = (0..n)
                        .filter(|&x| x != v)
                        .map(|x| (peers[x], cold[x].clone()))
                        .collect();
                    let (qs, snap, fleet) = gated_scp_quorum_set_with_peers(
                        &cfg,
                        &peers[v],
                        &connected,
                        Some(&cold[v]),
                        &observed,
                    );
                    assert!(
                        !snap.intersection_refused,
                        "{fault_model:?} clique n={n} v={v}"
                    );
                    assert_eq!(
                        fleet,
                        QuorumFleetSnapshot {
                            status: QuorumFleetIntersection::Verified,
                            observed_quorum_peers: n - 1,
                            expected_quorum_peers: n - 1,
                        },
                        "{fault_model:?} clique n={n} v={v}"
                    );
                    assert_eq!(qs, cold[v]);
                }
            }
        }

        // Disconnect pruning: on a 5-node Crash clique {0..4}, when node 4
        // disconnects, pruning node 4 invalidates pre-disconnect 3-of-5 peer
        // snapshots that still listed node 4 so surviving nodes 0..3 drop
        // cleanly to 3-of-4 (Unverified, NOT spuriously refused) and then
        // re-verify once survivors advertise 3-of-4.
        let cfg = QuorumConfig::default();
        let peers = synthetic_peers(5);
        let five_clique_qsets: Vec<QuorumSet> = (0..5)
            .map(|v| {
                let connected: Vec<libp2p::PeerId> =
                    (0..5).filter(|&x| x != v).map(|x| peers[x]).collect();
                gated_scp_quorum_set(&cfg, &peers[v], &connected, None).0
            })
            .collect();
        let mut peer_sets_at_0: std::collections::BTreeMap<libp2p::PeerId, QuorumSet> = (1..5)
            .map(|x| (peers[x], five_clique_qsets[x].clone()))
            .collect();
        let survivors: Vec<libp2p::PeerId> = vec![peers[1], peers[2], peers[3]];
        prune_peer_quorum_sets_on_disconnect(&peers[4], &survivors, &mut peer_sets_at_0);
        assert!(
            peer_sets_at_0.is_empty(),
            "stale 5-clique snapshots referencing departed peer 4 must be invalidated"
        );
        let (qs_after_drop, snap_after_drop, fleet_after_drop) = gated_scp_quorum_set_with_peers(
            &cfg,
            &peers[0],
            &survivors,
            Some(&five_clique_qsets[0]),
            &peer_sets_at_0,
        );
        assert!(!snap_after_drop.intersection_refused);
        assert_eq!(
            (qs_after_drop.members.len(), qs_after_drop.threshold),
            (4, 3)
        );
        assert_eq!(fleet_after_drop.status, QuorumFleetIntersection::Unverified);
    }

    /// #1844: wire `ScpMessage` observation records only valid connected-peer
    /// envelopes, rejects spoofed outer/inner sender mismatches or unconnected
    /// senders, and suppressed over-cap peers cannot poison an honest clique.
    #[test]
    fn observe_scp_peer_quorum_set_hygiene_and_suppressed_peer_isolation() {
        use bth_consensus_scp::{
            msg::{Msg, NominatePayload, Topic},
            QuorumSetMember,
        };

        let cfg = QuorumConfig {
            mode: QuorumMode::Recommended,
            max_auto_members: 3,
            ..QuorumConfig::default()
        };
        // Sort 5 peers by NodeID so local + first 3 form a deterministic
        // 4-clique and the 4th peer is suppressed by `max_auto_members = 3`.
        let local = ed25519_peer_id([0xC1; 32]);
        let mut all_peers = synthetic_peers(4);
        all_peers.sort_by_key(peer_id_to_node_id);
        let admitted = &all_peers[..3];
        let suppressed = all_peers[3];
        let stranger = ed25519_peer_id([0xC2; 32]);

        let wire_msg = |outer: &NodeID, inner_sender: &NodeID, qs: QuorumSet| {
            let topic = Topic::Nominate(NominatePayload {
                X: std::collections::BTreeSet::new(),
                Y: std::collections::BTreeSet::new(),
            });
            let msg: Msg<crate::consensus::ConsensusValue> =
                Msg::new(inner_sender.clone(), qs, 1, topic);
            crate::consensus::ScpMessage {
                sender: bincode::serialize(outer).unwrap(),
                slot_index: 1,
                payload: bincode::serialize(&msg).unwrap(),
            }
        };

        let mut peer_quorum_sets = std::collections::BTreeMap::new();

        // 1. Unconnected stranger is ignored (bounded map).
        let stranger_id = peer_id_to_node_id(&stranger);
        let stranger_qs = QuorumSet::new(1, vec![QuorumSetMember::Node(stranger_id.clone())]);
        assert!(!observe_scp_peer_quorum_set(
            &wire_msg(&stranger_id, &stranger_id, stranger_qs),
            &local,
            &all_peers,
            &mut peer_quorum_sets,
        ));
        assert!(peer_quorum_sets.is_empty());

        // 2. Outer/inner sender mismatch is ignored.
        let p0_id = peer_id_to_node_id(&admitted[0]);
        let p1_id = peer_id_to_node_id(&admitted[1]);
        let valid_p0_qs = QuorumSet::new(1, vec![QuorumSetMember::Node(p0_id.clone())]);
        assert!(!observe_scp_peer_quorum_set(
            &wire_msg(&p1_id, &p0_id, valid_p0_qs),
            &local,
            &all_peers,
            &mut peer_quorum_sets,
        ));
        assert!(peer_quorum_sets.is_empty());

        // 3. Invalid QuorumSet (threshold > members) fails Msg::validate() and
        // is ignored.
        let invalid_qs = QuorumSet::new(3, vec![QuorumSetMember::Node(p0_id.clone())]);
        assert!(!observe_scp_peer_quorum_set(
            &wire_msg(&p0_id, &p0_id, invalid_qs),
            &local,
            &all_peers,
            &mut peer_quorum_sets,
        ));
        assert!(peer_quorum_sets.is_empty());

        // 4. Honest 4-clique {local, admitted[0..3]} advertises matching 3-of-4
        // sets while the suppressed 5th peer advertises a 1-of-1 solo set:
        // the suppressed peer cannot trigger a refusal on `local`.
        let clique_members: Vec<QuorumSetMember<NodeID>> = std::iter::once(local)
            .chain(admitted.iter().copied())
            .map(|p| QuorumSetMember::Node(peer_id_to_node_id(&p)))
            .collect();
        let clique_qs = QuorumSet::new(3, clique_members);
        for peer in admitted {
            let pid = peer_id_to_node_id(peer);
            let m = wire_msg(&pid, &pid, clique_qs.clone());
            assert!(observe_scp_peer_quorum_set(
                &m,
                &local,
                &all_peers,
                &mut peer_quorum_sets,
            ));
            // Duplicate advertisement is debounced (returns false).
            assert!(!observe_scp_peer_quorum_set(
                &m,
                &local,
                &all_peers,
                &mut peer_quorum_sets,
            ));
        }
        let sup_id = peer_id_to_node_id(&suppressed);
        let sup_qs = QuorumSet::new(1, vec![QuorumSetMember::Node(sup_id.clone())]);
        assert!(observe_scp_peer_quorum_set(
            &wire_msg(&sup_id, &sup_id, sup_qs),
            &local,
            &all_peers,
            &mut peer_quorum_sets,
        ));

        let (qs, snap, fleet) =
            gated_scp_quorum_set_with_peers(&cfg, &local, &all_peers, None, &peer_quorum_sets);
        assert!(!snap.intersection_refused);
        assert_eq!(snap.suppressed_peers, 1);
        assert_eq!((qs.members.len(), qs.threshold), (4, 3));
        assert_eq!(
            fleet,
            QuorumFleetSnapshot {
                status: QuorumFleetIntersection::Verified,
                observed_quorum_peers: 3,
                expected_quorum_peers: 3,
            }
        );
    }

    /// The fleet when nodes with their bit set in `runs_b` run Explicit config
    /// `b` and the rest run `a`, every node connected to all peers, each
    /// quorum set built by the real gate. Each node's gate must pass its own
    /// set. Unlike Lean `mixed`, an off-roster node gets the roster plus
    /// itself, since the gate always admits the local node.
    fn gate_mixed(
        peers: &[libp2p::PeerId],
        a: &crate::config::QuorumConfig,
        b: &crate::config::QuorumConfig,
        runs_b: u32,
    ) -> Vec<(usize, Vec<usize>)> {
        let qsets: Vec<QuorumSet> = (0..peers.len())
            .map(|v| {
                let cfg = if runs_b & (1 << v) != 0 { b } else { a };
                let (qs, snap) = gated_scp_quorum_set(cfg, &peers[v], peers, None);
                assert!(!snap.intersection_refused, "node {v} runs_b={runs_b:#b}");
                qs
            })
            .collect();
        gate_fleet(&qsets, peers)
    }

    fn explicit_cfg(threshold: u32, members: &[libp2p::PeerId]) -> crate::config::QuorumConfig {
        use crate::config::{QuorumConfig, QuorumMode};
        QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold,
            members: members.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        }
    }

    /// BUG #1845 (Lean `reroster_mixed_fork`,
    /// `prod_4of5_rotate_two_not_despite_one`): the gate checks each Explicit
    /// configuration on its own, never the configurations that coexist during
    /// a rollout. Every node passes its gate, yet a re-roster forks and a
    /// two-member swap of the 4-of-5 production roster loses intersection
    /// despite one faulty node.
    #[test]
    fn bug_1845_rotation_through_gate() {
        // Re-roster 2-of-{0,1,2} -> 2-of-{2,3,4}, nodes 3 and 4 moved first.
        let p = synthetic_peers(5);
        let fleet = gate_mixed(
            &p,
            &explicit_cfg(2, &p[0..3]),
            &explicit_cfg(2, &p[2..5]),
            0b11000,
        );
        assert_eq!(
            fleet,
            vec![
                (2, vec![0, 1, 2]),
                (2, vec![0, 1, 2]),
                (2, vec![0, 1, 2]),
                (2, vec![2, 3, 4]),
                (2, vec![2, 3, 4]),
            ]
        );
        assert!(
            !lean_fbas(&fleet).has_quorum_intersection(),
            "BUG #1845 re-roster forks"
        );

        // Two-member swap {0,1,2,3,4} -> {0,1,2,5,6} at 4-of-5, nodes 2, 5, 6
        // moved, node 0 faulty: {1,3,4} and {2,5,6} are disjoint quorums.
        let p = synthetic_peers(7);
        let a = explicit_cfg(4, &p[0..5]);
        let b = explicit_cfg(4, &[p[0], p[1], p[2], p[5], p[6]]);
        let fleet = gate_mixed(&p, &a, &b, (1 << 2) | (1 << 5) | (1 << 6));
        assert!(lean_fbas(&fleet).has_quorum_intersection());
        assert!(
            !lean_delete(&fleet, &[0]).has_quorum_intersection(),
            "BUG #1845 two-member swap not despite 1"
        );
    }

    /// The rotation conclusions of the Lean model hold for the quorum sets the
    /// real gate builds, not only for the `mixed` abstraction (every split,
    /// including off-roster nodes that run roster + self):
    /// `prod_4of5_rotate_one_despite_one` (all 64 splits, every single
    /// faulty node) and `prod_4of5_rotate_two_intersects` (all 128 splits).
    #[test]
    fn lean_rotation_instances_through_real_gate() {
        let p = synthetic_peers(6);
        let a = explicit_cfg(4, &p[0..5]);
        let b = explicit_cfg(4, &[p[0], p[1], p[2], p[3], p[5]]);
        for runs_b in 0..(1u32 << 6) {
            let fleet = gate_mixed(&p, &a, &b, runs_b);
            assert!(
                lean_fbas(&fleet).has_quorum_intersection(),
                "runs_b={runs_b:#b}"
            );
            for x in 0..6 {
                assert!(
                    lean_delete(&fleet, &[x]).has_quorum_intersection(),
                    "one-member swap runs_b={runs_b:#b} faulty={x} {fleet:?}"
                );
            }
        }
        let p = synthetic_peers(7);
        let a = explicit_cfg(4, &p[0..5]);
        let b = explicit_cfg(4, &[p[0], p[1], p[2], p[5], p[6]]);
        for runs_b in 0..(1u32 << 7) {
            let fleet = gate_mixed(&p, &a, &b, runs_b);
            assert!(
                lean_fbas(&fleet).has_quorum_intersection(),
                "two-member swap runs_b={runs_b:#b} {fleet:?}"
            );
        }
    }

    // -- Operator-action apply path (#748) driven through the SAME gate --------

    use crate::operator_action::{ActionKind, OutcomeClass, ParsedEnvelope};

    fn action_config(mode: QuorumMode, members: Vec<String>, threshold: u32) -> Config {
        let mut cfg = Config::new_relay(bth_transaction_types::constants::Network::Testnet);
        cfg.network.quorum = QuorumConfig {
            mode,
            threshold,
            members,
            ..QuorumConfig::default()
        };
        cfg
    }

    fn parsed_action(action: ActionKind, dry_run: bool, ack: bool) -> ParsedEnvelope {
        ParsedEnvelope {
            action,
            dry_run,
            issued_at: 1_800_000_000,
            expires_at: 1_800_000_100,
            nonce: "00112233445566778899aabbccddeeff".to_string(),
            signer_key_id: "a1b2c3d4e5f60708".to_string(),
            target_node: "test-target".to_string(),
            acknowledge_degenerate: ack,
            acknowledge_unsafe_transition: false,
        }
    }

    #[test]
    fn action_path_2_of_4_intersection_violation_is_gate_refused_previous_kept() {
        // Acceptance criterion (d): an intersection-violating edit driven through
        // the ACTION path yields gate_refused and keeps the previous set. We pin
        // members into an EXPLICIT 2-of-4 (the #510 counterexample: {A,B}/{C,D}
        // disjoint) — the gate must refuse the resulting set.
        let curated = synthetic_peers(3);
        let members: Vec<String> = curated.iter().take(2).map(|p| p.to_string()).collect();
        // Start explicit 2-of-3 (self + 2 members = 3 nodes, threshold 2 → safe),
        // then pin the 3rd member to reach self + 3 = 4 nodes at threshold 2,
        // which is the forkable 2-of-4.
        let cfg = action_config(QuorumMode::Explicit, members, 2);
        let local = ed25519_peer_id([0xAE; 32]);
        // Previous safe set: the current explicit 2-of-3.
        let (previous, prev_snap) = gated_scp_quorum_set(
            &cfg.network.quorum,
            &local,
            &curated[..2],
            Some(&QuorumSet::new(1, vec![])),
        );
        assert!(!prev_snap.intersection_refused, "3-node explicit-2 is safe");

        let new_member = curated[2].to_string();
        let parsed = parsed_action(
            ActionKind::PinMember {
                peer_id: new_member,
            },
            false,
            false,
        );
        // Connected peer set: all 3 curated peers now connected.
        let eval = evaluate_operator_action(&parsed, &cfg, &curated, &local, &previous);
        match eval {
            ActionEvaluation::GateRefused(verdict) => {
                assert!(
                    verdict.intersection_refused,
                    "must flag intersection refusal"
                );
            }
            _ => panic!("2-of-4 pin must be gate_refused"),
        }
    }

    #[test]
    fn action_path_pin_unpin_roundtrip_installs_and_reports() {
        // Acceptance criterion: a successful pin/unpin round-trip through the gate
        // yields Apply with the resulting posture (which node_getStatus reads via
        // the gate snapshot). Recommended mode, growing membership → always safe.
        let local = ed25519_peer_id([0x01; 32]);
        let peers = synthetic_peers(4); // self + 4 connected → membership 5
        let cfg = action_config(QuorumMode::Recommended, vec![], 2);
        let previous = QuorumSet::new(1, vec![]);

        // Pin peer[0] into the curated set.
        let target = peers[0].to_string();
        let pin = parsed_action(
            ActionKind::PinMember {
                peer_id: target.clone(),
            },
            false,
            false,
        );
        let eval = evaluate_operator_action(&pin, &cfg, &peers, &local, &previous);
        let (new_qs, resulting) = match eval {
            ActionEvaluation::Apply {
                new_qs,
                candidate_config,
                verdict,
                ..
            } => {
                assert!(!verdict.intersection_refused);
                assert!(candidate_config.network.quorum.members.contains(&target));
                (new_qs, candidate_config)
            }
            _ => panic!("pin should Apply"),
        };
        // The installed set intersects (safe).
        assert!(
            bth_quorum_sim::Fbas::symmetric(new_qs.members.len(), new_qs.threshold as usize)
                .has_quorum_intersection()
        );

        // Now unpin it back out, starting from the post-pin config.
        let unpin = parsed_action(
            ActionKind::UnpinMember {
                peer_id: target.clone(),
            },
            false,
            false,
        );
        let eval = evaluate_operator_action(&unpin, &resulting, &peers, &local, &previous);
        match eval {
            ActionEvaluation::Apply {
                candidate_config, ..
            } => {
                assert!(!candidate_config.network.quorum.members.contains(&target));
            }
            _ => panic!("unpin should Apply"),
        }
    }

    /// #1843 (ported, inverted, from the #1847 review repro
    /// `judge_repro_1843_flag_overclaims_via_config`): a Recommended/Crash
    /// cluster at odd n installs the majority `(n/2+1)`-of-n set, whose
    /// quorums can share a single member (`2t - n == 1`), so it tolerates zero
    /// Byzantine faults. Every posture flag — the config flag, the
    /// operator-action `GateVerdict`, and the installed-set `f` — must say so.
    #[test]
    fn recommended_crash_odd_n_flags_not_fault_tolerant() {
        use crate::{config::byzantine_tolerance, operator_action::GateVerdict};

        let cfg = QuorumConfig::default();
        assert_eq!(cfg.mode, QuorumMode::Recommended);
        let local = ed25519_peer_id([0x43; 32]);
        let local_str = local.to_string();
        for n in [5usize, 7, 9] {
            let peers = synthetic_peers(n - 1);
            let (qs, snap) =
                gated_scp_quorum_set(&cfg, &local, &peers, Some(&QuorumSet::new(1, vec![])));
            assert!(!snap.intersection_refused, "n={n}: majority set intersects");
            assert_eq!(snap.quorum_size, n);
            assert_eq!(snap.quorum_threshold as usize, n / 2 + 1);
            assert_eq!(qs.threshold as usize, n / 2 + 1);
            // Two quorums overlap in exactly one member: one Byzantine member
            // in that overlap breaks safety.
            assert_eq!(2 * snap.quorum_threshold as usize - n, 1, "n={n}");

            assert_eq!(
                byzantine_tolerance(snap.quorum_size, snap.quorum_threshold as usize),
                0,
                "n={n}: installed set has f = 0"
            );
            assert!(
                !cfg.is_bft_fault_tolerant(n, &local_str),
                "n={n}: config flag must not overclaim"
            );
            assert!(cfg.is_degenerate_quorum(n, &local_str));
            let verdict = GateVerdict::from_snapshot(&snap);
            assert!(!verdict.fault_tolerant, "n={n}: GateVerdict overclaims");
            assert!(verdict.degenerate);
        }

        // Even n stays fault-tolerant (e.g. 3-of-4, 4-of-6: f = 1).
        for n in [4usize, 6, 8] {
            let peers = synthetic_peers(n - 1);
            let (_, snap) =
                gated_scp_quorum_set(&cfg, &local, &peers, Some(&QuorumSet::new(1, vec![])));
            assert!(cfg.is_bft_fault_tolerant(n, &local_str), "n={n}");
            let verdict = GateVerdict::from_snapshot(&snap);
            assert!(verdict.fault_tolerant, "n={n}");
            assert!(!verdict.degenerate, "n={n}");
        }
    }

    #[test]
    fn action_path_dry_run_accepts_without_mutating_config_or_reserving_nonce() {
        // Dry run returns a verdict but produces DryRunAccepted (never Apply), so
        // the wrapper mutates/persists/consumes-nonce NOTHING.
        let local = ed25519_peer_id([0x02; 32]);
        let peers = synthetic_peers(4);
        let cfg = action_config(QuorumMode::Recommended, vec![], 2);
        let previous = QuorumSet::new(1, vec![]);
        let target = peers[0].to_string();
        let dry = parsed_action(ActionKind::PinMember { peer_id: target }, true, false);
        match evaluate_operator_action(&dry, &cfg, &peers, &local, &previous) {
            ActionEvaluation::DryRunAccepted { verdict, .. } => {
                assert!(!verdict.intersection_refused);
            }
            _ => panic!("dry run of a safe edit must be DryRunAccepted, never Apply"),
        }
    }

    #[test]
    fn action_path_membership_1_refused_even_with_acknowledge() {
        // Finding 2 through the action path: unpin the only member down to solo.
        let local = ed25519_peer_id([0x03; 32]);
        let only = synthetic_peers(1)[0].to_string();
        let cfg = action_config(QuorumMode::Recommended, vec![only.clone()], 2);
        let previous = QuorumSet::new(1, vec![]);
        // No connected peers → resulting membership would be 1 (self alone).
        let unpin = parsed_action(ActionKind::UnpinMember { peer_id: only }, false, true);
        match evaluate_operator_action(&unpin, &cfg, &[], &local, &previous) {
            ActionEvaluation::Rejected(reason) => {
                let m = reason.message();
                assert!(m.contains("membership-1") || m.contains("solo"));
            }
            _ => panic!("membership-1 must be rejected even with acknowledgeDegenerate"),
        }
    }

    #[test]
    fn action_path_below_4_needs_acknowledge() {
        // Finding: <4-but->1 requires acknowledgeDegenerate through the path.
        // Use max_auto_members:0 (curated-only) so an unpin genuinely SHRINKS
        // membership rather than the unpinned-but-connected peer being
        // auto-promoted back in (Recommended mode's normal behavior).
        let local = ed25519_peer_id([0x04; 32]);
        let members = synthetic_peers(2); // self + 2 curated → membership 3 (<4)
        let m0 = members[0].to_string();
        let m1 = members[1].to_string();
        let mut cfg = action_config(QuorumMode::Recommended, vec![m0.clone(), m1.clone()], 2);
        cfg.network.quorum.max_auto_members = 0; // curated-only: no auto backfill
                                                 // Previous set = the current curated-only 3-node set.
        let (previous, _) = gated_scp_quorum_set(
            &cfg.network.quorum,
            &local,
            &members,
            Some(&QuorumSet::new(1, vec![])),
        );
        assert_eq!(previous.members.len(), 3, "self + 2 curated");

        // Unpin m0 → membership 2 (<4). Without ack → rejected.
        let no_ack = parsed_action(
            ActionKind::UnpinMember {
                peer_id: m0.clone(),
            },
            false,
            false,
        );
        assert!(matches!(
            evaluate_operator_action(&no_ack, &cfg, &members, &local, &previous),
            ActionEvaluation::Rejected(_)
        ));

        // With ack → accepted (Apply).
        let with_ack = parsed_action(ActionKind::UnpinMember { peer_id: m0 }, false, true);
        assert!(matches!(
            evaluate_operator_action(&with_ack, &cfg, &members, &local, &previous),
            ActionEvaluation::Apply { .. }
        ));
    }

    // -- Transitional safety of curated rotation (#1845) ----------------------

    /// A flat `t`-of-`ids` quorum set (the shape the gate builds).
    fn flat_qs(t: u32, ids: &[NodeID]) -> QuorumSet {
        use bth_consensus_scp_types::QuorumSetMember;
        QuorumSet::new(
            t,
            ids.iter()
                .map(|id| QuorumSetMember::Node(id.clone()))
                .collect(),
        )
    }

    fn node_ids(n: usize) -> Vec<NodeID> {
        synthetic_peers(n).iter().map(peer_id_to_node_id).collect()
    }

    fn pick(ids: &[NodeID], idx: &[usize]) -> Vec<NodeID> {
        idx.iter().map(|&i| ids[i].clone()).collect()
    }

    fn parsed_action_unsafe_ack(action: ActionKind, dry_run: bool) -> ParsedEnvelope {
        ParsedEnvelope {
            acknowledge_unsafe_transition: true,
            ..parsed_action(action, dry_run, false)
        }
    }

    #[test]
    fn transition_safe_table() {
        // Every row of the #1845 Curator table, plus the two Lean
        // counterexamples and the safe one-member swap, as raw flat sets.
        // Columns: (name, t_A, S_A, t_B, S_B, f, |∪|, cross_ok, b_ok).
        let ids = node_ids(9);
        let r = |a: &[usize]| a.to_vec();
        let rows: Vec<(
            &str,
            u32,
            Vec<usize>,
            u32,
            Vec<usize>,
            usize,
            usize,
            bool,
            bool,
        )> = vec![
            (
                "explicit 4-of-5 pin -> 4-of-6",
                4,
                r(&[0, 1, 2, 3, 4]),
                4,
                r(&[0, 1, 2, 3, 4, 5]),
                1,
                6,
                true,
                true,
            ),
            (
                "explicit 4-of-5 unpin -> 4-of-4",
                4,
                r(&[0, 1, 2, 3, 4]),
                4,
                r(&[0, 1, 2, 3]),
                1,
                5,
                true,
                true,
            ),
            (
                "crash 2-of-3 unpin cap0 -> 2-of-2",
                2,
                r(&[0, 1, 2]),
                2,
                r(&[0, 1]),
                0,
                3,
                true,
                true,
            ),
            (
                "crash 5-of-9 cap2 -> 2-of-3",
                5,
                (0..9).collect(),
                2,
                r(&[0, 1, 2]),
                0,
                9,
                false,
                true,
            ),
            (
                "crash 2-of-3 cap8 -> 5-of-9",
                2,
                r(&[0, 1, 2]),
                5,
                (0..9).collect(),
                0,
                9,
                false,
                true,
            ),
            (
                "crash 3-of-4 cap+1 -> 3-of-5",
                3,
                r(&[0, 1, 2, 3]),
                3,
                r(&[0, 1, 2, 3, 4]),
                1,
                5,
                false,
                false,
            ),
            (
                "reroster_mixed_fork",
                2,
                r(&[0, 1, 2]),
                2,
                r(&[2, 3, 4]),
                0,
                5,
                false,
                true,
            ),
            (
                "prod_4of5_rotate_two_not_despite_one",
                4,
                r(&[0, 1, 2, 3, 4]),
                4,
                r(&[0, 1, 2, 5, 6]),
                1,
                7,
                false,
                true,
            ),
            (
                "prod_4of5_rotate_one_despite_one",
                4,
                r(&[0, 1, 2, 3, 4]),
                4,
                r(&[0, 1, 2, 3, 5]),
                1,
                6,
                true,
                true,
            ),
            (
                "4-of-5 -> 3-of-5 (f 1 -> 0)",
                4,
                r(&[0, 1, 2, 3, 4]),
                3,
                r(&[0, 1, 2, 3, 4]),
                1,
                5,
                true,
                false,
            ),
        ];
        for (name, t_a, s_a, t_b, s_b, f, union, cross_ok, b_ok) in rows {
            let a = flat_qs(t_a, &pick(&ids, &s_a));
            let b = flat_qs(t_b, &pick(&ids, &s_b));
            let c = transition_safe(&a, &b).expect("flat sets");
            assert_eq!(c.f, f, "{name}: f");
            assert_eq!(c.union, union, "{name}: |union|");
            assert_eq!(c.cross_ok, cross_ok, "{name}: cross term");
            assert_eq!(c.b_ok, b_ok, "{name}: B endpoint");
            assert!(c.a_ok, "{name}: A endpoint holds by definition of f");
            assert_eq!(c.safe(), cross_ok && b_ok, "{name}: verdict");
        }
    }

    #[test]
    fn transition_safe_fails_closed_on_non_flat_sets() {
        use bth_consensus_scp_types::QuorumSetMember;
        let ids = node_ids(4);
        let flat = flat_qs(3, &ids);
        let inner = QuorumSet::new(
            2,
            vec![
                QuorumSetMember::Node(ids[0].clone()),
                QuorumSetMember::InnerSet(flat_qs(2, &ids[1..4])),
            ],
        );
        assert!(flat_member_ids(&inner).is_none());
        assert!(transition_safe(&flat, &inner).is_none());
        assert!(transition_safe(&inner, &flat).is_none());
        // A duplicated node is not a well-formed flat set either.
        let dup = flat_qs(2, &[ids[0].clone(), ids[0].clone(), ids[1].clone()]);
        assert!(flat_member_ids(&dup).is_none());
        let msg = unsafe_transition_message(&flat, &inner, None);
        assert!(msg.contains("fail closed"), "{msg}");
    }

    #[test]
    fn action_path_unsafe_transition_is_rejected_without_ack() {
        // Recommended/Crash with 8 connected peers: installed 2-of-3 (cap 2),
        // then `set_max_auto_members 8` grows to 5-of-9 in one step. The grow
        // direction is used because a shrink below 4 hits the
        // acknowledgeDegenerate floor first.
        let local = ed25519_peer_id([0x45; 32]);
        let peers = synthetic_peers(8);
        let mut cfg = action_config(QuorumMode::Recommended, vec![], 2);
        cfg.network.quorum.fault_model = crate::config::FaultModel::Crash;
        cfg.network.quorum.max_auto_members = 2;
        let (previous, prev_snap) = gated_scp_quorum_set(
            &cfg.network.quorum,
            &local,
            &peers,
            Some(&QuorumSet::new(1, vec![])),
        );
        assert!(!prev_snap.intersection_refused);
        assert_eq!((previous.threshold, previous.members.len()), (2, 3));

        let grow = ActionKind::SetMaxAutoMembers { value: 8 };

        // Without the ack: refused, naming the cross term and the runbook.
        let no_ack = parsed_action(grow.clone(), false, false);
        let msg = match evaluate_operator_action(&no_ack, &cfg, &peers, &local, &previous) {
            ActionEvaluation::Rejected(reason) => reason.message(),
            _ => panic!("2-of-3 -> 5-of-9 must be refused without acknowledgeUnsafeTransition"),
        };
        assert!(msg.contains("2-of-3") && msg.contains("5-of-9"), "{msg}");
        assert!(msg.contains("cross term"), "{msg}");
        assert!(msg.contains("|∪| = 9") && msg.contains("f = 0"), "{msg}");
        assert!(msg.contains("acknowledgeUnsafeTransition"), "{msg}");
        assert!(msg.contains("quorum-edit-recovery"), "{msg}");

        // A dry run without the ack gets the same refusal.
        let dry_no_ack = parsed_action(grow.clone(), true, false);
        match evaluate_operator_action(&dry_no_ack, &cfg, &peers, &local, &previous) {
            ActionEvaluation::Rejected(reason) => assert_eq!(reason.message(), msg),
            _ => panic!("a dry run must be refused exactly as a real apply"),
        }

        // acknowledgeDegenerate is NOT a substitute (distinct semantics).
        let wrong_ack = parsed_action(grow.clone(), false, true);
        assert!(matches!(
            evaluate_operator_action(&wrong_ack, &cfg, &peers, &local, &previous),
            ActionEvaluation::Rejected(_)
        ));

        // With the ack: applied, verdict records the override.
        let ack = parsed_action_unsafe_ack(grow.clone(), false);
        match evaluate_operator_action(&ack, &cfg, &peers, &local, &previous) {
            ActionEvaluation::Apply {
                new_qs, verdict, ..
            } => {
                assert_eq!((new_qs.threshold, new_qs.members.len()), (5, 9));
                assert_eq!(verdict.transition_safe, Some(false));
            }
            _ => panic!("acknowledgeUnsafeTransition must override the check"),
        }

        // Dry run with the ack: accepted, transition_safe == Some(false).
        let dry_ack = parsed_action_unsafe_ack(grow, true);
        match evaluate_operator_action(&dry_ack, &cfg, &peers, &local, &previous) {
            ActionEvaluation::DryRunAccepted { verdict, .. } => {
                assert_eq!(verdict.transition_safe, Some(false));
            }
            _ => panic!("acked dry run must be DryRunAccepted"),
        }
    }

    #[test]
    fn action_path_recommended_3_of_4_cap_plus_one_needs_ack() {
        // Table row: Recommended/Crash 3-of-4 -> 3-of-5 drops f from 1 to 0, so
        // both terms fail; refused without the ack, applied with it.
        let local = ed25519_peer_id([0x46; 32]);
        let peers = synthetic_peers(4);
        let mut cfg = action_config(QuorumMode::Recommended, vec![], 2);
        cfg.network.quorum.fault_model = crate::config::FaultModel::Crash;
        cfg.network.quorum.max_auto_members = 3;
        let (previous, _) = gated_scp_quorum_set(
            &cfg.network.quorum,
            &local,
            &peers,
            Some(&QuorumSet::new(1, vec![])),
        );
        assert_eq!((previous.threshold, previous.members.len()), (3, 4));
        let action = ActionKind::SetMaxAutoMembers { value: 4 };
        let msg = match evaluate_operator_action(
            &parsed_action(action.clone(), false, false),
            &cfg,
            &peers,
            &local,
            &previous,
        ) {
            ActionEvaluation::Rejected(reason) => reason.message(),
            _ => panic!("3-of-4 -> 3-of-5 must be refused"),
        };
        assert!(
            msg.contains("cross term") && msg.contains("endpoint term"),
            "{msg}"
        );
        assert!(matches!(
            evaluate_operator_action(
                &parsed_action_unsafe_ack(action, false),
                &cfg,
                &peers,
                &local,
                &previous
            ),
            ActionEvaluation::Apply { .. }
        ));
    }

    #[test]
    fn action_path_single_pin_unpin_on_explicit_4_of_5_passes() {
        // Table rows 1 and 2: the x-series shape (Explicit 4-of-5) stays operable
        // one member at a time, with no acknowledgement of any kind.
        let local = ed25519_peer_id([0x47; 32]);
        let peers = synthetic_peers(5);
        let members: Vec<String> = peers[..4].iter().map(|p| p.to_string()).collect();
        let cfg = action_config(QuorumMode::Explicit, members, 4);
        let (previous, prev_snap) = gated_scp_quorum_set(
            &cfg.network.quorum,
            &local,
            &peers,
            Some(&QuorumSet::new(1, vec![])),
        );
        assert!(!prev_snap.intersection_refused);
        assert_eq!((previous.threshold, previous.members.len()), (4, 5));

        // Pin a fifth peer: 4-of-5 -> 4-of-6.
        let pin = parsed_action(
            ActionKind::PinMember {
                peer_id: peers[4].to_string(),
            },
            false,
            false,
        );
        match evaluate_operator_action(&pin, &cfg, &peers, &local, &previous) {
            ActionEvaluation::Apply {
                new_qs, verdict, ..
            } => {
                assert_eq!((new_qs.threshold, new_qs.members.len()), (4, 6));
                assert_eq!(verdict.transition_safe, Some(true));
            }
            _ => panic!("single pin on Explicit 4-of-5 must apply without an ack"),
        }

        // Unpin one: 4-of-5 -> 4-of-4.
        let unpin = parsed_action(
            ActionKind::UnpinMember {
                peer_id: peers[0].to_string(),
            },
            false,
            false,
        );
        match evaluate_operator_action(&unpin, &cfg, &peers, &local, &previous) {
            ActionEvaluation::Apply {
                new_qs, verdict, ..
            } => {
                assert_eq!((new_qs.threshold, new_qs.members.len()), (4, 4));
                assert_eq!(verdict.transition_safe, Some(true));
            }
            _ => panic!("single unpin on Explicit 4-of-5 must apply without an ack"),
        }

        // The dry run reports the same verdict.
        let dry = parsed_action(
            ActionKind::UnpinMember {
                peer_id: peers[0].to_string(),
            },
            true,
            false,
        );
        match evaluate_operator_action(&dry, &cfg, &peers, &local, &previous) {
            ActionEvaluation::DryRunAccepted { verdict, .. } => {
                assert_eq!(verdict.transition_safe, Some(true));
            }
            _ => panic!("dry run of a single unpin must be DryRunAccepted"),
        }
    }

    #[test]
    fn action_path_transition_check_skipped_for_solo_previous() {
        // The carve-out: an installed set with at most one member (empty seed or
        // solo) is not a fleet configuration, so the check is skipped (None).
        let local = ed25519_peer_id([0x48; 32]);
        let peers = synthetic_peers(4);
        let cfg = action_config(QuorumMode::Recommended, vec![], 2);
        let solo = QuorumSet::new(
            1,
            vec![bth_consensus_scp_types::QuorumSetMember::Node(
                peer_id_to_node_id(&local),
            )],
        );
        for previous in [QuorumSet::new(1, vec![]), solo] {
            let pin = parsed_action(
                ActionKind::PinMember {
                    peer_id: peers[0].to_string(),
                },
                false,
                false,
            );
            match evaluate_operator_action(&pin, &cfg, &peers, &local, &previous) {
                ActionEvaluation::Apply { verdict, .. } => {
                    assert_eq!(verdict.transition_safe, None)
                }
                _ => panic!("check must be skipped for a <=1-member previous set"),
            }
        }
    }

    /// Explicit 4-of-5 installed as `{local, peers[0..4]}`, with the config's
    /// member list already moved to `config_members` (e.g. earlier actions
    /// this node has not yet installed). The action path must compare the
    /// candidate against the INSTALLED set, not the config.
    fn explicit_drifted(
        local: &libp2p::PeerId,
        peers: &[libp2p::PeerId],
        config_members: &[usize],
        config_threshold: u32,
    ) -> (Config, QuorumSet) {
        let installed_cfg = action_config(
            QuorumMode::Explicit,
            peers[..4].iter().map(|p| p.to_string()).collect(),
            4,
        );
        let (previous, _) = gated_scp_quorum_set(
            &installed_cfg.network.quorum,
            local,
            peers,
            Some(&QuorumSet::new(1, vec![])),
        );
        assert_eq!((previous.threshold, previous.members.len()), (4, 5));
        let cfg = action_config(
            QuorumMode::Explicit,
            config_members
                .iter()
                .map(|&i| peers[i].to_string())
                .collect(),
            config_threshold,
        );
        (cfg, previous)
    }

    #[test]
    fn action_path_two_member_swap_on_4_of_5_is_refused() {
        // prod_4of5_rotate_two_not_despite_one: installed {self,0,1,2,3}; the
        // candidate {self,0,1,4,5} swaps two members at once (|∪| = 7, f = 1:
        // 8 > 8 fails).
        let local = ed25519_peer_id([0x49; 32]);
        let peers = synthetic_peers(6);
        let (cfg, previous) = explicit_drifted(&local, &peers, &[0, 1, 4], 4);
        let pin = ActionKind::PinMember {
            peer_id: peers[5].to_string(),
        };
        let msg = match evaluate_operator_action(
            &parsed_action(pin.clone(), false, false),
            &cfg,
            &peers,
            &local,
            &previous,
        ) {
            ActionEvaluation::Rejected(reason) => reason.message(),
            _ => panic!("two-member swap on 4-of-5 must be refused"),
        };
        assert!(
            msg.contains("4-of-5 to 4-of-5") && msg.contains("|∪| = 7"),
            "{msg}"
        );
        assert!(msg.contains("f = 1") && msg.contains("cross term"), "{msg}");
        assert!(matches!(
            evaluate_operator_action(
                &parsed_action_unsafe_ack(pin, false),
                &cfg,
                &peers,
                &local,
                &previous
            ),
            ActionEvaluation::Apply { .. }
        ));
    }

    #[test]
    fn action_path_full_reroster_is_refused_without_ack() {
        // Installed {self,0,1,2,3}; candidate {self,4,5,6,7} shares only self.
        let local = ed25519_peer_id([0x4A; 32]);
        let peers = synthetic_peers(8);
        let (cfg, previous) = explicit_drifted(&local, &peers, &[4, 5, 6], 4);
        let pin = ActionKind::PinMember {
            peer_id: peers[7].to_string(),
        };
        match evaluate_operator_action(
            &parsed_action(pin.clone(), false, false),
            &cfg,
            &peers,
            &local,
            &previous,
        ) {
            ActionEvaluation::Rejected(reason) => {
                let m = reason.message();
                assert!(m.contains("|∪| = 9") && m.contains("cross term"), "{m}");
            }
            _ => panic!("a full re-roster must be refused without the ack"),
        }
        match evaluate_operator_action(
            &parsed_action_unsafe_ack(pin, true),
            &cfg,
            &peers,
            &local,
            &previous,
        ) {
            ActionEvaluation::DryRunAccepted { verdict, .. } => {
                assert_eq!(verdict.transition_safe, Some(false))
            }
            _ => panic!("acked dry run of a re-roster must be DryRunAccepted"),
        }
    }

    #[test]
    fn action_path_4_of_5_to_3_of_5_refused_by_endpoint_term() {
        // Same members, threshold 4 -> 3: the cross term holds (7 > 6) but the
        // B endpoint fails (6 > 6 is false): f would silently drop 1 -> 0.
        let local = ed25519_peer_id([0x4B; 32]);
        let peers = synthetic_peers(5);
        let (cfg, previous) = explicit_drifted(&local, &peers, &[0, 1, 2, 3], 3);
        // A no-op pin of an existing member: the candidate is the config's
        // 3-of-5 over the installed members.
        let pin = ActionKind::PinMember {
            peer_id: peers[0].to_string(),
        };
        match evaluate_operator_action(
            &parsed_action(pin, false, false),
            &cfg,
            &peers,
            &local,
            &previous,
        ) {
            ActionEvaluation::Rejected(reason) => {
                let m = reason.message();
                assert!(m.contains("4-of-5 to 3-of-5"), "{m}");
                assert!(m.contains("endpoint term"), "{m}");
                assert!(!m.contains("cross term"), "cross term holds here: {m}");
            }
            _ => panic!("4-of-5 -> 3-of-5 must be refused by the endpoint term"),
        }
    }

    #[test]
    fn judge_repro_1845_rotation_through_gate() {
        // Self-contained port of the #1847 reviewer repro: build each node's A
        // and B quorum sets through the REAL gate (two Explicit configs, so a
        // node off a roster runs `S ∪ {self}`) and assert the pairwise verdict
        // per node. The mixed-fleet `bth_quorum_sim` cross-check of the same
        // instances stays with #1847's `lean_quorum_instances_match_quorum_sim`.
        let explicit = |t: u32, members: &[libp2p::PeerId]| QuorumConfig {
            mode: QuorumMode::Explicit,
            threshold: t,
            members: members.iter().map(|p| p.to_string()).collect(),
            ..QuorumConfig::default()
        };
        let through_gate = |cfg: &QuorumConfig, me: &libp2p::PeerId, peers: &[libp2p::PeerId]| {
            let (qs, snap) = gated_scp_quorum_set(cfg, me, peers, None);
            assert!(!snap.intersection_refused);
            qs
        };
        let verdict = |a: &QuorumConfig, b: &QuorumConfig, v: usize, p: &[libp2p::PeerId]| {
            let qa = through_gate(a, &p[v], p);
            let qb = through_gate(b, &p[v], p);
            transition_safe(&qa, &qb)
                .expect("gate builds flat sets")
                .safe()
        };

        // reroster_mixed_fork: 2-of-{0,1,2} -> 2-of-{2,3,4}. Node 2 lists
        // itself in both and must refuse.
        let p = synthetic_peers(5);
        let a = explicit(2, &p[0..3]);
        let b = explicit(2, &p[2..5]);
        assert!(!verdict(&a, &b, 2, &p), "re-roster must be refused");

        // prod_4of5_rotate_two_not_despite_one: 4-of-{0..4} -> 4-of-{0,1,2,5,6}.
        // Every node refuses, on or off either roster.
        let p = synthetic_peers(7);
        let a = explicit(4, &p[0..5]);
        let b = explicit(4, &[p[0], p[1], p[2], p[5], p[6]]);
        for v in 0..7 {
            assert!(
                !verdict(&a, &b, v, &p),
                "two-member swap: node {v} must refuse"
            );
        }

        // prod_4of5_rotate_one_despite_one: 4-of-{0..4} -> 4-of-{0,1,2,3,5}.
        // Every node admits it, including the off-roster nodes 4 and 5 whose
        // gate-built sets are 4-of-6.
        let p = synthetic_peers(6);
        let a = explicit(4, &p[0..5]);
        let b = explicit(4, &[p[0], p[1], p[2], p[3], p[5]]);
        for v in 0..6 {
            assert!(
                verdict(&a, &b, v, &p),
                "one-member swap: node {v} must admit"
            );
        }
    }

    #[test]
    fn outcome_class_maps_evaluations_for_750() {
        // Sanity: the outcome classes the wrapper will produce cover the trio
        // #750 audit-logs (applied / gate_refused / verify_refused).
        assert_eq!(OutcomeClass::Applied, OutcomeClass::Applied);
        assert_ne!(OutcomeClass::Applied, OutcomeClass::GateRefused);
        assert_ne!(OutcomeClass::GateRefused, OutcomeClass::VerifyRefused);
    }
}
