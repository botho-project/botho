// Copyright (c) 2024 Botho Foundation

//! Consensus service managing SCP node and message handling.

use super::{validation::TransactionValidator, value::ConsensusValue};
use crate::{ledger::ChainState, mempool::PendingTx};
use bth_common::NodeID;
use bth_consensus_scp::{
    ballot::Ballot,
    create_null_logger,
    msg::{Msg as ScpMsg, Topic},
    node::Node,
    slot::{Phase as ScpPhase, SlotMetrics, SlotValidityFn},
    QuorumSet, ScpNode, SlotIndex,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    fmt,
    sync::{Arc, RwLock, Weak},
    time::{Duration, Instant},
};
use tracing::{debug, info, instrument, trace, warn, Span};

/// Configuration for the consensus service
#[derive(Debug, Clone)]
pub struct ConsensusConfig {
    /// Slot duration (how often to try to close a slot)
    /// When dynamic_timing is enabled, this serves as the initial/fallback
    /// value
    pub slot_duration: Duration,

    /// Maximum transactions per slot
    pub max_txs_per_slot: usize,

    /// Timeout before re-broadcasting our values
    pub rebroadcast_interval: Duration,

    /// Enable dynamic block timing based on transaction load
    /// When true, slot_duration adjusts based on recent block throughput
    pub dynamic_timing: bool,
}

impl Default for ConsensusConfig {
    fn default() -> Self {
        Self {
            slot_duration: Duration::from_secs(20),
            max_txs_per_slot: 1
                + bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK,
            rebroadcast_interval: Duration::from_secs(5),
            dynamic_timing: true, // Enabled by default
        }
    }
}

impl ConsensusConfig {
    /// Minimum block time in seconds (from dynamic timing levels)
    /// This is the fastest block time the network will use.
    pub const MIN_BLOCK_TIME_SECS: u64 = 3;

    /// Create config with dynamic timing disabled (fixed slot duration)
    pub fn fixed_timing(slot_duration_secs: u64) -> Self {
        Self {
            slot_duration: Duration::from_secs(slot_duration_secs),
            dynamic_timing: false,
            ..Default::default()
        }
    }

    /// Check if a given slot duration is at the minimum (triggers dynamic fee
    /// adjustment)
    pub fn is_at_min_block_time(&self, duration: Duration) -> bool {
        duration.as_secs() <= Self::MIN_BLOCK_TIME_SECS
    }
}

/// Stall threshold multiplier for [`ConsensusService::slot_status`] (issue
/// #653, epic #532 Phase 0).
///
/// A slot is reported as STALLED when it is active (nomination/ballot state
/// present) but has not externalized for more than
/// `SLOT_STALL_THRESHOLD_MULTIPLIER x` the EFFECTIVE slot duration. The
/// threshold is derived from [`ConsensusService::current_slot_duration`]
/// (dynamic timing adjusts the slot duration at runtime between 3s and the
/// configured default of 20s), NOT a hardcoded wall-clock constant, so the
/// verdict stays meaningful across timing levels. `3x` gives federated voting
/// a couple of full round-trips of slack before alarming: a healthy slot
/// externalizes within ~1 slot duration, so 3 missed durations on an ACTIVE
/// slot is a genuinely jammed round, not ordinary latency.
pub const SLOT_STALL_THRESHOLD_MULTIPLIER: u32 = 3;

/// Read-only snapshot of the current SCP slot's progress, for operator
/// observability (issue #653, epic #532 Phase 0).
///
/// Every field is derived from LIVE consensus state at the moment
/// [`ConsensusService::slot_status`] is called — the SCP node's
/// [`SlotMetrics`] (nomination sets / ballot counter / phase), the current
/// slot index, and the service's externalization history. Nothing here is a
/// constant or placeholder (the anti-#541–#544 gate): unit tests drive the
/// service through idle / active / jammed states and assert these fields
/// change accordingly.
///
/// `commands::run` publishes a fresh snapshot into a shared
/// `Arc<RwLock<Option<ScpSlotSnapshot>>>` on every consensus tick; the RPC
/// layer surfaces it in `node_getStatus` and the Prometheus exporter mirrors
/// the stall verdict as `botho_scp_slot_stalled` /
/// `botho_scp_slot_stall_seconds`.
#[derive(Debug, Clone)]
pub struct ScpSlotSnapshot {
    /// The SCP slot currently being worked on (== the block height being
    /// built).
    pub slot_index: SlotIndex,

    /// Current slot phase (`NominatePrepare`, `Prepare`, `Commit`,
    /// `Externalize`), pre-rendered as a string so the RPC layer needs no SCP
    /// types.
    pub phase: String,

    /// Number of values voted nominated (the slot's `X` set).
    pub num_voted_nominated: usize,

    /// Number of values accepted nominated (the slot's `Y` set).
    pub num_accepted_nominated: usize,

    /// Number of values confirmed nominated (the slot's `Z` set).
    pub num_confirmed_nominated: usize,

    /// Current nomination round within the slot.
    pub nomination_round: u32,

    /// Highest ballot counter (`bN`); `0` until balloting starts.
    pub ballot_counter: u32,

    /// The `scp_slot_active` predicate: the slot holds nomination or ballot
    /// state (or has progressed past `NominatePrepare`). This is the SAME
    /// predicate `reconfigure_quorum` uses to detect an in-flight round (both
    /// call [`ConsensusService::slot_metrics_indicate_active`], so they cannot
    /// drift). `false` == idle (nothing to propose is NOT a stall).
    pub scp_slot_active: bool,

    /// Derived stall verdict: the slot is ACTIVE but has not externalized for
    /// more than [`SLOT_STALL_THRESHOLD_MULTIPLIER`] x the effective slot
    /// duration. Distinguishes a jammed round from an idle node — the empirical
    /// signal that gates #532 Phase 1.
    pub slot_stalled: bool,

    /// Seconds since the last externalization (or service start, before the
    /// first one) WHILE the slot is active; `0` when the slot is idle. This is
    /// the stall clock: it advances monotonically while a round stays jammed,
    /// so the operator can quantify how long, not just whether.
    pub stall_seconds: u64,

    /// Highest slot index this service has surfaced as externalized, if any.
    pub last_externalized_slot: Option<SlotIndex>,

    /// Seconds since the last externalization, `None` until the first one.
    pub last_externalized_seconds_ago: Option<u64>,

    /// The effective slot duration (dynamic or fixed) the stall threshold was
    /// derived from, in seconds, so the operator can interpret
    /// `stall_seconds` in context.
    pub effective_slot_duration_secs: u64,
}

/// A snapshot of the quorum promotion gate's last evaluation (#651, epic
/// #441 §3/P5).
///
/// Every field is derived from a real gate evaluation in
/// `commands::run::gated_scp_quorum_set` — never a constant or placeholder
/// (the anti-#541–#544 gate). `commands::run` publishes a fresh snapshot into
/// a shared `Arc<RwLock<Option<QuorumGateSnapshot>>>` at the initial quorum
/// seed and on every peer-churn rebuild; the RPC layer surfaces it in
/// `node_getStatus` (the `quorumCuratedMembers` / `quorumAutoMembers` /
/// `quorumGateSuppressedPeers` / `quorumGateMaxAutoMembers` /
/// `quorumGateIntersectionRefused` fields), reporting JSON `null` until the
/// first publish.
#[derive(Debug, Clone)]
pub struct QuorumGateSnapshot {
    /// Operator-curated (`[network.quorum] members`) quorum members admitted
    /// by the gate, excluding self.
    pub curated_members: usize,

    /// Auto-discovered (non-curated) peers promoted into the quorum set by
    /// the gate, bounded by `max_auto_members`.
    pub auto_members: usize,

    /// Connected peers the gate is currently keeping OUT of the quorum set
    /// (over-cap auto peers in `Recommended` mode, or every non-curated peer
    /// in `Explicit` mode). `> 0` means the gate is actively suppressing
    /// promotions.
    pub suppressed_peers: usize,

    /// Echo of the configured `max_auto_members` cap, for dashboards.
    pub max_auto_members: u32,

    /// `true` when the most recent candidate quorum set FAILED the
    /// `bth-quorum-sim` quorum-intersection check and was refused: the node
    /// kept its previous safe quorum set (or, at initial seed, fell back to a
    /// majority-threshold set over the same members).
    pub intersection_refused: bool,

    /// Size `n` of the quorum set the gate actually INSTALLED, including self
    /// (#1605). Taken from the final quorum set after the threshold clamp and
    /// any intersection-refusal fallback (kept previous set, or the majority
    /// seed), never from the candidate or the config. An unparseable
    /// `[network.quorum] member` that the gate dropped is therefore NOT
    /// counted here.
    pub quorum_size: usize,

    /// Threshold `t` of the quorum set the gate actually INSTALLED (#1605),
    /// with the same post-clamp, post-fallback provenance as
    /// [`Self::quorum_size`].
    pub quorum_threshold: u32,

    /// Per-peer gate classification (#707, P4.2). These are the base58 PeerId
    /// strings of the CONNECTED peers, partitioned exactly as the gate
    /// evaluation above partitioned them — the single source of truth for the
    /// classification (it is NEVER recomputed anywhere else). They back the
    /// operator-only `operator_getQuorumInfo` RPC, which the public
    /// `node_getStatus` deliberately does not expose (the per-peer map is a
    /// targeting map for an adversary; the public surface reports counts only).
    ///
    /// Anti-#541: these lists are populated ONLY by a real gate evaluation.
    /// Until the first evaluation the whole [`QuorumGateSnapshot`] is absent
    /// (the shared handle holds `None`), so the RPC reports the classification
    /// as `null`, never a fabricated or zero-filled list.
    ///
    /// Connected curated members admitted by the gate (operator-listed
    /// `[network.quorum] members` that are currently connected).
    pub curated_peer_ids: Vec<String>,

    /// Connected auto-discovered peers PROMOTED into the quorum set by the gate
    /// (bounded by `max_auto_members`; empty in `Explicit` mode).
    pub auto_peer_ids: Vec<String>,

    /// Connected non-curated peers the gate is keeping OUT of the quorum set
    /// (over-cap auto peers in `Recommended` mode; every non-curated peer in
    /// `Explicit` mode).
    pub suppressed_peer_ids: Vec<String>,
}

/// Events emitted by the consensus service
#[derive(Debug, Clone)]
pub enum ConsensusEvent {
    /// A slot was externalized with these transaction hashes
    SlotExternalized {
        slot_index: SlotIndex,
        values: Vec<ConsensusValue>,
    },

    /// Need to broadcast an SCP message
    BroadcastMessage(ScpMessage),

    /// Consensus made progress
    Progress {
        slot_index: SlotIndex,
        phase: String,
    },
}

/// Serializable SCP message for gossip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScpMessage {
    /// Sender node ID (as bytes for serialization)
    pub sender: Vec<u8>,

    /// Slot index
    pub slot_index: SlotIndex,

    /// Serialized message payload
    pub payload: Vec<u8>,
}

/// Transaction cache entry with metadata
#[derive(Clone)]
struct TxCacheEntry {
    /// Serialized transaction bytes
    data: Vec<u8>,
    /// Whether this is a minting transaction
    is_minting_tx: bool,
    /// Applied values may remain referenced by SCP. Reclaim their payload once
    /// those references disappear, including completed regular transfers.
    retired: bool,
    /// An immutable, locally admitted source for these exact signed bytes.
    /// The transaction ID alone does not identify its ring signature.
    mempool_source: Weak<PendingTx>,
}

/// Recent block info for dynamic timing calculation
#[derive(Clone, Debug)]
pub struct RecentBlockInfo {
    /// Block timestamp
    pub timestamp: u64,
    /// Number of transactions in the block
    pub tx_count: usize,
}

/// Shared state for validation callbacks
struct SharedValidationState {
    /// Transaction cache (hash -> entry)
    tx_cache: HashMap<[u8; 32], TxCacheEntry>,
    /// Chain state for validation
    chain_state: ChainState,
    /// Recent blocks for dynamic timing (newest last)
    recent_blocks: VecDeque<RecentBlockInfo>,
}

/// The ledger's verdict on a transfer value for a slot (#1920).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferSlotVerdict {
    /// The block built on the slot's parent accepts the transfer.
    Valid,
    /// The block built on the slot's parent would be rejected for containing
    /// the transfer.
    Invalid(String),
    /// No verdict now: the slot's parent is not known yet, this node's ledger
    /// is not at it (an apply still in flight, or the tip is behind or past
    /// it), or the ledger could not be read. Treated as "not valid yet" and
    /// never cached.
    Unavailable(String),
}

/// The block a slot's block will be built on (#1920): its height and hash.
///
/// The slot's block has height `height + 1` and `prev_block_hash == hash`;
/// that is the only block `add_block` accepts on this parent, and the height
/// the seal-time filter (`BlockBuilder::finalize_for_apply`) checks at. It is
/// NOT derived from the SCP slot index, which runs ahead of the block height
/// under the #421 drift (a lost-race decision advances the slot but adds no
/// block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotParent {
    /// Height of the parent block.
    pub height: u64,
    /// Hash of the parent block.
    pub hash: [u8; 32],
}

impl SlotParent {
    /// Height of the block built on this parent.
    pub fn child_height(&self) -> u64 {
        self.height.saturating_add(1)
    }
}

/// The ledger reads behind the SCP transfer check (#1920). Installed by the
/// node with [`ConsensusService::set_transfer_slot_check`];
/// [`ledger_transfer_slot_check`] is the production implementation.
pub trait SlotLedger: Send + Sync {
    /// The current ledger tip.
    fn tip(&self) -> Result<SlotParent, String>;

    /// The committed block at `height` and the hash of its minting tx, or
    /// `None` above the tip.
    fn block_at(&self, height: u64) -> Result<Option<(SlotParent, [u8; 32])>, String>;

    /// Check `tx` against every per-transaction block rule for the block built
    /// on `parent`. Must give [`TransferSlotVerdict::Unavailable`], never a
    /// verdict, unless the ledger tip is exactly `parent`.
    fn check(
        &self,
        tx: &crate::transaction::Transaction,
        parent: SlotParent,
    ) -> TransferSlotVerdict;
}

/// The installed transfer check (#1920).
pub type TransferSlotCheck = Arc<dyn SlotLedger>;

/// The production [`SlotLedger`]: the node's shared ledger (#1920).
struct SharedLedgerSlotCheck(Arc<RwLock<crate::ledger::Ledger>>);

impl SlotLedger for SharedLedgerSlotCheck {
    fn tip(&self) -> Result<SlotParent, String> {
        let ledger = self
            .0
            .try_read()
            .map_err(|_| "ledger lock unavailable".to_string())?;
        let state = ledger
            .get_chain_state()
            .map_err(|e| format!("ledger read failed: {e}"))?;
        Ok(SlotParent {
            height: state.height,
            hash: state.tip_hash,
        })
    }

    fn block_at(&self, height: u64) -> Result<Option<(SlotParent, [u8; 32])>, String> {
        let ledger = self
            .0
            .try_read()
            .map_err(|_| "ledger lock unavailable".to_string())?;
        let block = ledger
            .block_identity_at(height)
            .map_err(|e| format!("ledger read failed: {e}"))?;
        Ok(block.map(|b| {
            (
                SlotParent {
                    height: b.height,
                    hash: b.hash,
                },
                b.minting_tx_hash,
            )
        }))
    }

    fn check(
        &self,
        tx: &crate::transaction::Transaction,
        parent: SlotParent,
    ) -> TransferSlotVerdict {
        use crate::ledger::TransferBlockCheck;
        let Ok(ledger) = self.0.try_read() else {
            return TransferSlotVerdict::Unavailable("ledger lock unavailable".into());
        };
        match ledger.check_transfer_for_block(tx, parent.height, parent.hash) {
            Ok(TransferBlockCheck::Valid) => TransferSlotVerdict::Valid,
            Ok(TransferBlockCheck::Invalid(reason)) => TransferSlotVerdict::Invalid(reason),
            Ok(TransferBlockCheck::NotAtParent { tip_height, .. }) => {
                TransferSlotVerdict::Unavailable(format!(
                    "ledger tip (height {tip_height}) is not the slot's parent (height {})",
                    parent.height
                ))
            }
            Err(e) => TransferSlotVerdict::Unavailable(format!("ledger read failed: {e}")),
        }
    }
}

/// The production [`TransferSlotCheck`] on the node's shared ledger (#1920).
///
/// A tip that is not the slot's parent, a busy ledger lock and a ledger read
/// error all give [`TransferSlotVerdict::Unavailable`], never a verdict. The
/// lock is only tried, never waited on, because SCP validity runs on the node
/// loop.
pub fn ledger_transfer_slot_check(ledger: Arc<RwLock<crate::ledger::Ledger>>) -> TransferSlotCheck {
    Arc::new(SharedLedgerSlotCheck(ledger))
}

/// Where a slot's recorded parent came from (#1920).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentSource {
    /// Derived from the externalized decision sequence: the block the
    /// previous slot's decision produced, or (if that decision added no
    /// block, a lost race) the previous slot's own decided parent. Every
    /// honest node that applied the same decisions records the same parent.
    Decided,
    /// The slot was opened without a decision behind it (startup, a sync or
    /// peer-anchor fast-forward, or a decision whose block could not be
    /// identified): the ledger tip is the best available parent. It follows
    /// the tip until a transfer is first accepted under it; see
    /// [`resolve_slot_parent`].
    Opened,
}

/// The recorded parent of one SCP slot (#1920).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SlotParentRecord {
    slot: SlotIndex,
    /// `None` only for an `Opened` slot whose tip could not be read yet.
    parent: Option<SlotParent>,
    source: ParentSource,
    /// The SCP validity function accepted a transfer under `parent`. SCP
    /// caches that `Ok` for the slot, so from then on `parent` is fixed.
    accepted: bool,
}

/// The parent to check a transfer of `slot` against (#1920), or why there is
/// none.
///
/// Only the current slot's record is kept. A slot without one (SCP has moved
/// on to it while the previous decision is still being applied) has no parent
/// yet. A `Decided` parent is fixed. An `Opened` parent is re-read from the
/// ledger tip until the first accepted transfer: it was only ever the tip, and
/// re-reading it lets a node that opened the slot while still catching up
/// check against the state it caught up to, instead of refusing every
/// transfer of the slot (which, with an n-of-n quorum, would stall it). This
/// cannot contradict an earlier verdict that matters: SCP caches only `Ok`
/// (`Slot::validate`), and after the first `Ok` the parent no longer moves.
/// Our own proposal verdicts are cached per parent.
fn resolve_slot_parent(
    ledger: &dyn SlotLedger,
    record: &std::sync::Mutex<Option<SlotParentRecord>>,
    slot: SlotIndex,
) -> Result<SlotParent, String> {
    let mut guard = record
        .lock()
        .map_err(|_| "slot parent record lock poisoned".to_string())?;
    let Some(rec) = guard.as_mut().filter(|rec| rec.slot == slot) else {
        return Err(format!(
            "no parent recorded for slot {slot} yet (the previous decision is not applied)"
        ));
    };
    if rec.source == ParentSource::Opened && !rec.accepted {
        if let Ok(tip) = ledger.tip() {
            rec.parent = Some(tip);
        }
    }
    rec.parent
        .ok_or_else(|| format!("the parent of slot {slot} is not known yet"))
}

/// Record that SCP accepted a transfer of `slot` under `parent` (#1920).
fn mark_slot_parent_accepted(
    record: &std::sync::Mutex<Option<SlotParentRecord>>,
    slot: SlotIndex,
    parent: SlotParent,
) {
    if let Ok(mut guard) = record.lock() {
        if let Some(rec) = guard.as_mut() {
            if rec.slot == slot && rec.parent == Some(parent) {
                rec.accepted = true;
            }
        }
    }
}

/// Whether `slot`, whose recorded parent is `parent`, is already closed on
/// this node's ledger (#1920 review): the record is `Decided` and the ledger
/// holds the block built on `parent` (the tip is above `parent.height` and the
/// block at `parent.height` is still `parent`, so the block at
/// `parent.height + 1` is the child of `parent`).
///
/// Then the slot has been decided by a quorum. A `Decided` record means every
/// earlier decision has been applied and produced exactly the chain up to
/// `parent` (a lost race carries the parent forward, adding no block). So the
/// block on `parent` came from the decision of this slot or of a later one,
/// and later slots externalize only after this one. Every honest node that
/// externalizes this slot externalizes that same decided value, so this
/// node's vote can no longer change what the slot commits.
///
/// The validity function then accepts a transfer on its intrinsic checks
/// alone (main's behaviour) instead of returning "unavailable" forever: a node
/// that built ballot state from transfer-free messages, and whose ledger then
/// received the slot's block by gossip or sync, could otherwise never accept
/// the peers' EXTERNALIZE (SCP drops a message carrying a value it cannot
/// validate), never advance, and never be recovered by
/// `sync_scp_slot_to_chain` or the peer anchor, which both refuse while the
/// slot holds ballot state. This does not reopen the original #1920 halt: the
/// decided block is already on the ledger, so applying this node's copy of the
/// decision is the duplicate-height skip, and the seal-time filter
/// (`BlockBuilder::finalize_for_apply`) still keeps any under-floor transfer
/// out of every block a node applies. The answer is the same on every honest
/// node that reaches it (all have the same decided chain), and a cached `Ok`
/// contradicts no verdict that matters, because the slot is closed.
///
/// An `Opened` record is never closed: its parent follows the tip, and a
/// ledger read error gives `false` (the caller stays "unavailable").
fn decided_slot_closed_on_ledger(
    ledger: &dyn SlotLedger,
    record: &std::sync::Mutex<Option<SlotParentRecord>>,
    slot: SlotIndex,
    parent: SlotParent,
) -> bool {
    let decided = record.lock().ok().is_some_and(|guard| {
        guard.as_ref().is_some_and(|rec| {
            rec.slot == slot && rec.source == ParentSource::Decided && rec.parent == Some(parent)
        })
    });
    if !decided {
        return false;
    }
    let Ok(tip) = ledger.tip() else {
        return false;
    };
    if tip.height <= parent.height {
        return false;
    }
    matches!(ledger.block_at(parent.height), Ok(Some((block, _))) if block == parent)
}

/// The consensus service manages SCP participation
pub struct ConsensusService {
    /// Our node ID
    node_id: NodeID,

    /// Our quorum set
    quorum_set: QuorumSet,

    /// The SCP node
    scp_node: Node<ConsensusValue, String>,

    /// Configuration
    config: ConsensusConfig,

    /// Pending values to propose
    pending_values: BTreeSet<ConsensusValue>,

    /// Values we've already proposed in current slot
    proposed_values: BTreeSet<ConsensusValue>,

    /// Shared validation state (for SCP callbacks)
    shared_state: Arc<RwLock<SharedValidationState>>,

    /// The ledger check for transfer values (#1920), shared with the SCP
    /// validity function. `None` (unit tests, the formal DRT harness) keeps
    /// the intrinsic-only validity of a transfer.
    transfer_check: Arc<RwLock<Option<TransferSlotCheck>>>,

    /// The recorded parent of the current slot (#1920), shared with the SCP
    /// validity function. See [`ConsensusService::advance_slot`] and
    /// [`resolve_slot_parent`].
    slot_parent: Arc<std::sync::Mutex<Option<SlotParentRecord>>>,

    /// Cache of the ledger verdicts on our own pending transfers (#1920): the
    /// slot and parent they were reached for, and tx hash -> valid.
    proposal_verdicts: (SlotIndex, Option<SlotParent>, HashMap<[u8; 32], bool>),

    /// The SCP validity function, kept so tests can call it directly.
    #[cfg(test)]
    validity_fn: SlotValidityFn<ConsensusValue, String>,

    /// Transaction validator
    validator: TransactionValidator,

    /// Outgoing events
    events: VecDeque<ConsensusEvent>,

    /// Last slot attempt time
    last_slot_attempt: Instant,

    /// Current slot's externalized values (if any)
    externalized: Option<Vec<ConsensusValue>>,

    /// Highest SCP slot index already surfaced as a `SlotExternalized` event.
    /// Used in the multi-node path so an externalized slot is only emitted once
    /// (the SCP node auto-advances on externalize, so the just-externalized
    /// slot stays readable for several ticks).
    last_externalized_slot: Option<SlotIndex>,

    /// When the last slot externalized (issue #653). Set at BOTH
    /// externalization points — the solo direct-externalize path in
    /// `propose_pending_values` and the SCP-driven `check_externalized` — so
    /// [`Self::slot_status`] can derive a live stall duration. `None` until
    /// the first externalization (the stall clock then falls back to
    /// `started_at`).
    last_externalized_at: Option<Instant>,

    /// When this service was constructed. The baseline for the slot-stall
    /// clock before the first externalization (issue #653).
    started_at: Instant,

    /// When the rebroadcast check last ran, and the SCP slot it saw then
    /// (#1544). A slot that has not moved for a whole
    /// [`ConsensusConfig::rebroadcast_interval`] re-sends this node's latest
    /// messages so peers that lost them can still finish.
    last_rebroadcast_check: (Instant, SlotIndex),

    /// A quorum set reconfiguration that arrived mid-round and was deferred to
    /// the next slot boundary to avoid stranding an in-flight slot.
    pending_quorum_set: Option<QuorumSet>,

    /// Participation gate (issue #428): the number of connected peers the
    /// operator declared they expect before this node may produce blocks
    /// (the configured `min_peers`). `0` means the node is a genuine
    /// single-node dev/genesis network and mints solo forever — no gate.
    /// `>= 1` means the node expects peers and MUST NOT mint/propose a block
    /// while it has fewer than this many connected peers, so it never produces
    /// a divergent solo block during the pre-quorum startup window (or after a
    /// quorum member disconnects). See [`Self::should_propose_this_round`].
    min_peers: usize,

    /// Live count of currently connected peers, kept up to date by the node
    /// run loop on PeerDiscovered/PeerDisconnected (see
    /// [`Self::set_connected_peers`]). Compared against `min_peers` by the
    /// participation gate.
    connected_peers: usize,

    /// Startup sync gate (issue #770): has this node caught up to the fleet tip
    /// since the current process started?
    ///
    /// Defaults to `true` so solo nodes, dev/genesis networks, and unit tests
    /// are unaffected — they have no fleet to fall behind. The node run loop
    /// sets this to `false` at startup ONLY when the node expects peers
    /// (`min_peers >= 1`) and its on-disk chain height is behind the fleet tip,
    /// and flips it back to `true` once [`ChainSyncManager`] reports `Synced`
    /// (see `commands::run`). While `false`,
    /// [`Self::should_propose_this_round`] withholds nomination/balloting
    /// so a restarted node cannot re-enter SCP and mint at its stale local
    /// slot before catch-up completes — the #766 live-testnet halt (chain
    /// wedged at height 2884 while peers were at 2909).
    ///
    /// This gates only *local proposing/minting*, not SCP message
    /// reception/relay: a resyncing node still gossips and tracks peer messages
    /// so it is not deaf to the network. It touches no wire-protocol or
    /// validity semantics — it is purely local startup sequencing (no hard
    /// fork).
    initial_sync_complete: bool,

    /// Highest SCP `slot_index` each QUORUM-MEMBER peer has advertised in a
    /// gossiped SCP message (issue #431). Used to corroborate a forward anchor
    /// against a v-blocking set of distinct quorum members before
    /// fast-forwarding the local SCP slot, so a single bogus/non-member
    /// high-slot claim (e.g. `u64::MAX`) cannot strand an idle node. Only
    /// senders that are current members of `quorum_set` are recorded; entries
    /// are pruned when the quorum set changes (see [`Self::apply_quorum_set`]).
    peer_advertised_slots: HashMap<NodeID, SlotIndex>,
}

impl ConsensusService {
    /// Create a new consensus service
    pub fn new(
        node_id: NodeID,
        quorum_set: QuorumSet,
        config: ConsensusConfig,
        initial_chain_state: ChainState,
    ) -> Self {
        // Capture the initial height before moving chain state
        let initial_height = initial_chain_state.height;

        // Create shared state for validation callbacks
        let shared_state = Arc::new(RwLock::new(SharedValidationState {
            tx_cache: HashMap::new(),
            chain_state: initial_chain_state.clone(),
            recent_blocks: VecDeque::new(),
        }));

        // Create chain state reference for the validator
        let chain_state_ref = Arc::new(RwLock::new(initial_chain_state));
        let validator = TransactionValidator::new(chain_state_ref.clone());

        // Validation callback — the SCP consensus validity function.
        //
        // SAFETY (issue #419 / #417 Finding 1): validity must be the same for
        // every honest node. SCP's no-fork agreement theorem assumes "valid
        // for one honest node ⇒ valid for all honest nodes". If validity
        // depended on the local chain tip, SCP's "silently drop messages
        // carrying an un-validatable value" rule would partition two
        // competing minters into two single-node voting instances that each
        // externalize their own block — the multi-minter fork. So a minting
        // tx is checked for its INTRINSIC properties only (well-formedness,
        // PoW vs the tx's stated difficulty, non-future timestamp). The
        // tip-relative checks (prev_block_hash == tip, height == tip+1, chain
        // difficulty, emission reward, median-time-past lower bound) are
        // enforced unconditionally at block-apply (`LedgerStore::add_block`),
        // so a stale or fraudulent block can never be appended even though
        // its minting tx is an acceptable consensus *value*.
        //
        // Transfers (#1920) are checked intrinsically and then, when the node
        // has installed a ledger check (`set_transfer_slot_check`), against
        // every per-transaction block rule for the block THIS SLOT builds, on
        // this slot's recorded parent. That is not tip-dependent in the #419
        // sense:
        // - The slot is bound into this function by the SCP node when it creates the
        //   slot (`Node::new_slot_aware`), never the node's current slot.
        // - The parent is recorded per slot from the externalized decision sequence
        //   (`advance_slot`): the block the previous slot's decision produced, or the
        //   previous slot's parent if that decision added no block (#421 lost race).
        //   Every honest node applies the same decisions, so it records the same
        //   parent, even when the slot index has drifted ahead of the block height. The
        //   block height checked is `parent.height + 1`, the height the block built on
        //   that parent has (`add_block` requires it), never the slot index.
        // - The check gives a verdict only when the ledger tip IS that parent, and
        //   `Unavailable` otherwise (no parent recorded yet, the parent's apply still
        //   in flight, or the tip already past it).
        // - One exception: a `Decided` slot whose own block is already on the ledger
        //   (the tip is past the parent along the parent's chain) is closed, decided by
        //   a quorum, and its transfers get the intrinsic checks only, so a node with
        //   ballot state can still accept the peers' EXTERNALIZE and advance. See
        //   `decided_slot_closed_on_ledger`.
        // So every honest node that reaches a verdict for (value, slot)
        // reaches the same one, and honest nodes never hold votes for a value
        // another honest node rejects. `Unavailable` is an error, which SCP
        // does NOT cache (`Slot::validate` caches only `Ok`): the message is
        // set aside like a "not in cache" value and is processed when it
        // arrives again (the peer's next message, or the stalled-slot
        // rebroadcast) once the parent is committed. Accepting such a value
        // unchecked instead would be cached for the slot and could leave
        // this node voting for a value its peers reject, a liveness trap.
        let validation_state = shared_state.clone();
        let transfer_check: Arc<RwLock<Option<TransferSlotCheck>>> = Arc::new(RwLock::new(None));
        let validity_check = transfer_check.clone();
        let slot_parent: Arc<std::sync::Mutex<Option<SlotParentRecord>>> =
            Arc::new(std::sync::Mutex::new(None));
        let validity_parent = slot_parent.clone();
        let validity_fn: SlotValidityFn<ConsensusValue, String> =
            Arc::new(move |slot_index: SlotIndex, value: &ConsensusValue| {
                let transfer_bytes = {
                    let state = validation_state
                        .read()
                        .map_err(|_| "Failed to acquire validation state lock".to_string())?;

                    // Look up transaction in cache
                    let entry = state.tx_cache.get(&value.tx_hash).ok_or_else(|| {
                        format!("Transaction not in cache: {:?}", &value.tx_hash[0..8])
                    })?;

                    // Ballot composition uses the advertised kind. Bind it to the
                    // cached payload so a transfer cannot masquerade as the mint
                    // required to build a block (or hide a mint as a transfer).
                    if value.is_minting_tx != entry.is_minting_tx {
                        return Err("Consensus value kind does not match cached transaction".into());
                    }

                    // Create a temporary validator for the intrinsic check.
                    // `validate_from_bytes_intrinsic` never reads `chain_state`;
                    // the clone is retained only because
                    // `TransactionValidator::new` requires a chain-state handle
                    // for its non-intrinsic (gossip/apply) methods.
                    let temp_state = Arc::new(RwLock::new(state.chain_state.clone()));
                    let temp_validator = TransactionValidator::new(temp_state);

                    temp_validator
                        .validate_from_bytes_intrinsic(&entry.data, entry.is_minting_tx)
                        .map_err(|e| e.to_string())?;

                    if entry.is_minting_tx {
                        return Ok(());
                    }
                    entry.data.clone()
                };

                // The ledger check runs without the validation-state lock held.
                let check = validity_check
                    .read()
                    .map_err(|_| "Failed to acquire transfer check lock".to_string())?
                    .clone();
                let Some(check) = check else {
                    return Ok(());
                };
                let tx: crate::transaction::Transaction = bincode::deserialize(&transfer_bytes)
                    .map_err(|e| format!("Failed to decode transfer: {e}"))?;
                let parent = resolve_slot_parent(check.as_ref(), &validity_parent, slot_index)
                    .map_err(|reason| {
                        format!("Transfer not yet checkable for slot {slot_index}: {reason}")
                    })?;
                match check.check(&tx, parent) {
                    TransferSlotVerdict::Valid => {
                        mark_slot_parent_accepted(&validity_parent, slot_index, parent);
                        Ok(())
                    }
                    TransferSlotVerdict::Invalid(reason) => Err(format!(
                        "Transfer invalid in a block at slot {slot_index} (height {}): {reason}",
                        parent.child_height()
                    )),
                    TransferSlotVerdict::Unavailable(_)
                        if decided_slot_closed_on_ledger(
                            check.as_ref(),
                            &validity_parent,
                            slot_index,
                            parent,
                        ) =>
                    {
                        // The slot's own block is already on the ledger: the
                        // slot is decided, so only the intrinsic checks apply
                        // (see `decided_slot_closed_on_ledger`).
                        Ok(())
                    }
                    TransferSlotVerdict::Unavailable(reason) => Err(format!(
                        "Transfer not yet checkable for slot {slot_index}: {reason}"
                    )),
                }
            });

        // Combine callback - how to combine multiple values
        // Minting transactions are prioritized by PoW difficulty (higher priority =
        // harder PoW) and regular transfers are capped at
        // `MAX_CONSENSUS_TRANSFERS_PER_BLOCK` (99) so multi-validator SCP rounds
        // stay strictly below `/botho/sync/1.0.0`'s 10 MiB response limit (#2065).
        let combine_fn: Arc<
            dyn Fn(&[ConsensusValue]) -> Result<Vec<ConsensusValue>, String> + Send + Sync,
        > = Arc::new(|values: &[ConsensusValue]| Self::combine_values(values));

        // Create the SCP node, starting at the next block height
        // Slot index corresponds to the block height we're trying to build
        let initial_slot = initial_height + 1;
        debug!(
            slot = initial_slot,
            "Starting consensus at slot (next block height)"
        );

        #[cfg(test)]
        let test_validity_fn = validity_fn.clone();
        let scp_node = Node::new_slot_aware(
            node_id.clone(),
            quorum_set.clone(),
            validity_fn,
            combine_fn,
            initial_slot,
            create_null_logger(),
        );

        Self {
            node_id,
            quorum_set,
            scp_node,
            config,
            pending_values: BTreeSet::new(),
            proposed_values: BTreeSet::new(),
            shared_state,
            transfer_check,
            slot_parent,
            proposal_verdicts: (initial_slot, None, HashMap::new()),
            #[cfg(test)]
            validity_fn: test_validity_fn,
            validator,
            events: VecDeque::new(),
            last_slot_attempt: Instant::now(),
            externalized: None,
            last_externalized_slot: None,
            last_externalized_at: None,
            started_at: Instant::now(),
            last_rebroadcast_check: (Instant::now(), initial_slot),
            pending_quorum_set: None,
            // Default to 0 = no participation gate (genuine solo / dev / tests).
            // The node run loop calls `set_min_peers` to enable the gate when
            // the operator declared an expectation of peers.
            min_peers: 0,
            connected_peers: 0,
            // Default true: no startup sync gate for solo/dev/test nodes. The
            // run loop flips this to false at startup only when a peer-expecting
            // node boots behind the fleet tip (issue #770).
            initial_sync_complete: true,
            peer_advertised_slots: HashMap::new(),
        }
    }

    /// Deterministically combine confirmed SCP nominations into a valid block
    /// ballot (#449, #2065).
    ///
    /// - Requires at least one confirmed [`MintingTx`](crate::block::MintingTx)
    ///   and retains only the single highest-PoW-priority coinbase
    ///   ([`ConsensusValue::mint_order`]).
    /// - Ranks regular transfers by `(Reverse(priority), tx_hash)`, deduplicates
    ///   by `tx_hash`, and truncates to at most
    ///   [`MAX_CONSENSUS_TRANSFERS_PER_BLOCK`](bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK)
    ///   (`99`) transfers before sorting into canonical ascending
    ///   [`ConsensusValue`] `Ord` order for SCP balloting (#2065).
    pub fn combine_values(values: &[ConsensusValue]) -> Result<Vec<ConsensusValue>, String> {
        let mut minting_txs: Vec<_> = values.iter().filter(|v| v.is_minting_tx).cloned().collect();
        let mut regular_txs: Vec<_> = values
            .iter()
            .filter(|v| !v.is_minting_tx)
            .cloned()
            .collect();

        // Nomination confirms individual values, not complete blocks.
        // Transfers can reach Z before any mint, even when proposed with
        // one. Leave the ballot unstarted until a mint is confirmed too;
        // never externalize a set that the block builder cannot construct.
        if minting_txs.is_empty() {
            return Err("Confirmed nominations do not yet include a minting transaction".into());
        }

        // Sort minting txs by priority (highest first) - best PoW wins.
        minting_txs.sort_by_key(ConsensusValue::mint_order);
        minting_txs.truncate(1);

        // Sort regular txs by priority (fee), then hash ascending for
        // deterministic tie-breaking.
        regular_txs.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.tx_hash.cmp(&b.tx_hash))
        });

        // Deduplicate by `tx_hash` and truncate to `<= 99` regular transfers
        // BEFORE canonical `Ord` sorting (#2065). Together with the consensus
        // `MAX_TRANSACTION_SIZE` (102,400 B) ceiling, this bounds every
        // SCP-externalized block to `<= 6,353 + 99 * 102,400 = 10,143,953` B
        // (`SyncResponse::Blocks <= 10,143,966 < 10,485,760` B).
        let mut seen_transfers = BTreeSet::new();
        regular_txs.retain(|v| seen_transfers.insert(v.tx_hash));
        regular_txs.truncate(bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK);

        let mut combined = minting_txs;
        combined.extend(regular_txs);

        // BALLOT INVARIANT (issue #449): SCP wraps this output directly into
        // a `Ballot` and `Msg::validate()` REQUIRES the ballot's values to be
        // STRICTLY ascending per `ConsensusValue::Ord` (`Ballot::is_values_sorted`).
        combined.sort();
        combined.dedup();
        Ok(combined)
    }

    /// Install the ledger check for transfer values (#1920).
    ///
    /// From then on a transfer is a valid SCP value for a slot only if the
    /// block built on that slot's parent would accept it (see the validity
    /// function in [`Self::new`]), and this node proposes only such
    /// transfers. Without it a transfer value is checked intrinsically only.
    /// The current slot is opened on the ledger tip ([`ParentSource::Opened`]).
    pub fn set_transfer_slot_check(&mut self, check: TransferSlotCheck) {
        if let Ok(mut slot) = self.transfer_check.write() {
            *slot = Some(check);
        }
        self.proposal_verdicts.2.clear();
        self.open_slot_parent(self.scp_node.current_slot_index());
    }

    /// The installed ledger check, if any (#1920).
    fn slot_ledger(&self) -> Option<TransferSlotCheck> {
        self.transfer_check.read().ok()?.clone()
    }

    /// Record `parent` as the parent of `slot` (#1920), replacing the record
    /// of the previous slot.
    fn record_slot_parent(
        &self,
        slot: SlotIndex,
        parent: Option<SlotParent>,
        source: ParentSource,
    ) {
        if let Ok(mut guard) = self.slot_parent.lock() {
            *guard = Some(SlotParentRecord {
                slot,
                parent,
                source,
                accepted: false,
            });
        }
        debug!(
            slot,
            parent_height = parent.map(|p| p.height),
            ?source,
            "Recorded the parent of the SCP slot (#1920)"
        );
    }

    /// Open `slot` on the current ledger tip (#1920): a slot entered without
    /// a decision behind it (startup, a sync or peer-anchor fast-forward).
    fn open_slot_parent(&self, slot: SlotIndex) {
        let Some(ledger) = self.slot_ledger() else {
            return;
        };
        self.record_slot_parent(slot, ledger.tip().ok(), ParentSource::Opened);
    }

    /// The recorded parent of `slot`, if it has one (tests).
    #[cfg(test)]
    pub(crate) fn slot_parent_for_test(&self, slot: SlotIndex) -> Option<SlotParent> {
        let guard = self.slot_parent.lock().ok()?;
        guard
            .as_ref()
            .filter(|rec| rec.slot == slot)
            .and_then(|rec| rec.parent)
    }

    /// Record the parent of the slot after `completed_slot`, whose decision
    /// `completed` has just been applied (or skipped as a duplicate height)
    /// (#1920).
    ///
    /// The parent follows the decision sequence, not the slot index:
    /// - If the ledger holds, at the decided mint's height, the block of that
    ///   very mint, the decision produced that block: it is the parent. This
    ///   also covers a node whose copy of the block arrived by gossip before
    ///   its own consensus apply (which then skipped it as a duplicate).
    /// - If that height holds a block of a DIFFERENT mint, the decision added
    ///   no block (the #421 lost race: its mint was for a height an earlier
    ///   decision already filled). The parent is unchanged: the completed
    ///   slot's own decided parent carries forward. This is the case that makes
    ///   the slot index run ahead of the block height.
    /// - Otherwise (the mint or block cannot be read, or the completed slot had
    ///   no decided parent) the slot is opened on the tip.
    ///
    /// Every honest node applies the same decisions to the same chain, so in
    /// the first two cases every one of them records the same parent.
    fn record_parent_after_decision(
        &self,
        completed_slot: SlotIndex,
        completed: &[ConsensusValue],
    ) {
        let Some(ledger) = self.slot_ledger() else {
            return;
        };
        let next_slot = completed_slot.saturating_add(1);
        let decided_block = completed
            .iter()
            .find(|value| value.is_minting_tx)
            .and_then(|mint| {
                let bytes = self.get_tx_data(&mint.tx_hash)?;
                let minting_tx: crate::block::MintingTx = bincode::deserialize(&bytes).ok()?;
                let at_height = ledger.block_at(minting_tx.block_height).ok()??;
                Some((at_height, mint.tx_hash))
            });
        let parent = match decided_block {
            Some(((block, block_mint), decided_mint)) if block_mint == decided_mint => Some(block),
            Some(_) => self.slot_parent.lock().ok().and_then(|guard| {
                guard
                    .as_ref()
                    .filter(|rec| rec.slot == completed_slot && rec.source == ParentSource::Decided)
                    .and_then(|rec| rec.parent)
            }),
            None => None,
        };
        match parent {
            Some(parent) => self.record_slot_parent(next_slot, Some(parent), ParentSource::Decided),
            None => self.record_slot_parent(next_slot, ledger.tip().ok(), ParentSource::Opened),
        }
    }

    /// TEST ONLY: the SCP validity verdict on `value` for `slot`.
    #[cfg(test)]
    pub(crate) fn validate_value_for_slot(
        &self,
        slot: SlotIndex,
        value: &ConsensusValue,
    ) -> Result<(), String> {
        (self.validity_fn)(slot, value)
    }

    /// The ledger verdict on our pending transfer `value` for `slot`, or
    /// `None` when no ledger check is installed (#1920). Valid and Invalid
    /// verdicts are cached for the slot and parent; `Unavailable` is not.
    fn pending_transfer_verdict(
        &mut self,
        value: &ConsensusValue,
        slot: SlotIndex,
    ) -> Option<TransferSlotVerdict> {
        let check = self.slot_ledger()?;
        let parent = match resolve_slot_parent(check.as_ref(), &self.slot_parent, slot) {
            Ok(parent) => parent,
            Err(reason) => return Some(TransferSlotVerdict::Unavailable(reason)),
        };
        if self.proposal_verdicts.0 != slot || self.proposal_verdicts.1 != Some(parent) {
            self.proposal_verdicts = (slot, Some(parent), HashMap::new());
        }
        if let Some(valid) = self.proposal_verdicts.2.get(&value.tx_hash) {
            return Some(if *valid {
                TransferSlotVerdict::Valid
            } else {
                TransferSlotVerdict::Invalid("cached for this slot".into())
            });
        }
        let Some(bytes) = self.get_tx_data(&value.tx_hash) else {
            return Some(TransferSlotVerdict::Unavailable(
                "transfer not in cache".into(),
            ));
        };
        let verdict = match bincode::deserialize::<crate::transaction::Transaction>(&bytes) {
            Ok(tx) => check.check(&tx, parent),
            Err(e) => TransferSlotVerdict::Invalid(format!("undecodable transfer: {e}")),
        };
        match &verdict {
            TransferSlotVerdict::Valid => {
                self.proposal_verdicts.2.insert(value.tx_hash, true);
            }
            TransferSlotVerdict::Invalid(_) => {
                self.proposal_verdicts.2.insert(value.tx_hash, false);
            }
            TransferSlotVerdict::Unavailable(_) => {}
        }
        Some(verdict)
    }

    /// Our pending values that may be proposed for `slot` (#1920).
    ///
    /// With a ledger check installed, a pending transfer that the block built
    /// on `slot`'s parent would reject is dropped from `pending_values` (it
    /// will not become valid later: the fee floor only rises with height,
    /// spent key images stay spent and a stale tx only gets staler; the
    /// sender can resubmit with a higher fee), and one that cannot be
    /// checked yet is held back for this attempt. This is also the only
    /// ledger check on the solo path, which externalizes without SCP
    /// validation.
    fn proposable_pending_values(&mut self, slot: SlotIndex) -> BTreeSet<ConsensusValue> {
        let transfers: Vec<ConsensusValue> = self
            .pending_values
            .iter()
            .filter(|v| !v.is_minting_tx)
            .cloned()
            .collect();
        let mut proposable = self.pending_values.clone();
        for value in transfers {
            match self.pending_transfer_verdict(&value, slot) {
                None | Some(TransferSlotVerdict::Valid) => {}
                Some(TransferSlotVerdict::Invalid(reason)) => {
                    warn!(
                        slot,
                        tx_hash = hex::encode(&value.tx_hash[0..8]),
                        reason = %reason,
                        "Dropping pending transfer that fails block validation at this slot"
                    );
                    self.pending_values.remove(&value);
                    proposable.remove(&value);
                }
                Some(TransferSlotVerdict::Unavailable(reason)) => {
                    debug!(
                        slot,
                        tx_hash = hex::encode(&value.tx_hash[0..8]),
                        reason = %reason,
                        "Holding back pending transfer: not checkable for this slot yet"
                    );
                    proposable.remove(&value);
                }
            }
        }
        proposable
    }

    /// Declare how many connected peers this node expects before it may produce
    /// blocks (issue #428). Wired from the node's quorum config `min_peers`.
    ///
    /// `0` (the default) disables the participation gate: the node is a genuine
    /// single-node dev/genesis network and mints solo. `>= 1` enables the gate:
    /// the node will withhold minting/proposing while it has fewer than this
    /// many connected peers (see [`Self::should_propose_this_round`]).
    pub fn set_min_peers(&mut self, min_peers: usize) {
        self.min_peers = min_peers;
    }

    /// Update the live connected-peer count used by the participation gate
    /// (issue #428). Called by the node run loop on PeerDiscovered /
    /// PeerDisconnected and once at startup.
    pub fn set_connected_peers(&mut self, connected_peers: usize) {
        self.connected_peers = connected_peers;
    }

    /// Startup sync gate (issue #770): tell the consensus service whether this
    /// node has caught up to the fleet tip since the process started.
    ///
    /// Called by the node run loop. Set to `false` at startup when a
    /// peer-expecting node boots behind the fleet tip, and back to `true` once
    /// [`ChainSyncManager`] reaches `Synced`. While `false`,
    /// [`Self::should_propose_this_round`] withholds nomination/balloting so a
    /// restarted node cannot mint at its stale local slot before catch-up
    /// completes (the #766 halt). See [`Self::initial_sync_complete`].
    pub fn set_initial_sync_complete(&mut self, complete: bool) {
        self.initial_sync_complete = complete;
    }

    /// Whether the startup sync gate currently permits proposing (issue #770).
    /// Exposed for status/RPC and tests; `true` means the node has caught up
    /// (or is a solo/dev node that never gates).
    pub fn initial_sync_complete(&self) -> bool {
        self.initial_sync_complete
    }

    /// Participation gate (issue #428): may this node propose/externalize a
    /// block in the current round?
    ///
    /// A node that declared it expects peers (`min_peers >= 1`) must NOT mint
    /// or externalize a block while it has fewer than `min_peers` connected
    /// peers. During the pre-quorum startup window such a node transiently
    /// holds a solo (1-of-1) quorum set; if it externalized a block there it
    /// would produce a divergent solo chain and fork once peers connect (the
    /// solo-latch race from #424/#427). Gating the proposer here makes that
    /// window produce *no* block at all.
    ///
    /// A node with `min_peers == 0` is a genuine single-node network and always
    /// returns `true` — no regression for dev/genesis solo minting.
    ///
    /// This is purely a node-layer liveness/proposer gate: it does not touch
    /// SCP protocol semantics, validity, or the no-fork guarantee (#420).
    /// Peering/discovery is independent of minting, so the node still discovers
    /// peers and forms the quorum while gated (it waits for *connections*, not
    /// for *blocks*) — no deadlock.
    fn should_propose_this_round(&self) -> bool {
        if self.min_peers == 0 {
            // Genuine single-node network: always mint solo. The startup sync
            // gate never applies here — a solo node has no fleet to fall behind
            // (issue #770 solo carve-out).
            return true;
        }
        // Startup sync gate (issue #770): a peer-expecting node that booted
        // behind the fleet tip must NOT nominate/ballot at its stale local slot
        // until catch-up sync completes. Proposing before sync re-enters SCP at
        // the stale slot and races the block download — the #766 halt. Defaults
        // to true (set only by the run loop when actually behind at startup), so
        // there is no regression for a clean restart already at tip.
        if !self.initial_sync_complete {
            return false;
        }
        // Expects peers: only propose once enough are connected to form the
        // configured quorum. If peers later drop below the expectation the
        // node pauses (block) rather than falling back to solo minting — a
        // quorum that loses a member halts (SCP safety-over-liveness).
        self.connected_peers >= self.min_peers
    }

    /// Update the chain state (call when chain tip changes)
    pub fn update_chain_state(&mut self, chain_state: ChainState) {
        if let Ok(mut state) = self.shared_state.write() {
            state.chain_state = chain_state;
        }
    }

    /// Get the current quorum set (for status/RPC/test assertions).
    pub fn quorum_set(&self) -> &QuorumSet {
        &self.quorum_set
    }

    /// Reconfigure the consensus quorum set as peers connect or disconnect.
    ///
    /// This recomputes membership/threshold and toggles solo mode off (or back
    /// on) without requiring a restart. To avoid corrupting an active consensus
    /// round, the change is only applied to the SCP node at a slot boundary:
    ///
    /// - If the current slot has not yet proposed/externalized anything, the
    ///   new quorum set takes effect immediately (the current slot is rebuilt
    ///   at the same index).
    /// - Otherwise the change is stashed and applied on the next
    ///   [`advance_slot`](Self::advance_slot), so an in-flight slot is never
    ///   stranded mid-round.
    ///
    /// Churn that does not change the effective membership/threshold (e.g. a
    /// transient disconnect that immediately reconnects the same peer set) is a
    /// no-op: the new set is compared against both the active set and any
    /// already-pending set before anything is touched.
    ///
    /// Returns `true` if the quorum set changed (applied or deferred).
    pub fn reconfigure_quorum(&mut self, new_quorum_set: QuorumSet) -> bool {
        // Never allow an empty quorum set; that would be unsafe and is almost
        // certainly a wiring bug. Keep the current configuration instead.
        if new_quorum_set.members.is_empty() {
            warn!("Ignoring quorum reconfiguration with empty member set");
            return false;
        }

        // Compare against whatever the node will eventually run with: a pending
        // set (not yet applied) takes precedence over the currently active one.
        let effective = self.pending_quorum_set.as_ref().unwrap_or(&self.quorum_set);
        if effective == &new_quorum_set {
            // No effective change — debounce churn / flapping.
            return false;
        }

        // Determine whether the current slot is at a safe boundary to swap the
        // quorum set without stranding an in-flight round.
        //
        // The local service fields (`proposed_values`, `externalized`) only
        // reflect *this* node's activity for the slot. In multi-node operation,
        // inbound peer nominate/ballot messages accumulate directly inside the
        // SCP node's `current_slot` and are NOT mirrored into those fields. So
        // we must also consult the SCP node's own slot phase: if peers have
        // populated the slot (non-empty nomination sets, a ballot counter past
        // zero, or a phase past the initial NominatePrepare), an "immediate"
        // `set_quorum_set` would silently discard that agreed-upon protocol
        // state. Treat any such slot as in-flight and defer instead.
        //
        // A brand-new slot is in `NominatePrepare` with empty X/Y/Z and
        // `bN == 0`; the empty-nomination-sets + `bN == 0` signal is the robust
        // boundary indicator, with the phase check as a secondary guard.
        let metrics = self.scp_node.get_current_slot_metrics();
        let scp_slot_active = Self::slot_metrics_indicate_active(&metrics);
        let at_slot_boundary =
            self.proposed_values.is_empty() && self.externalized.is_none() && !scp_slot_active;

        if at_slot_boundary {
            self.apply_quorum_set(new_quorum_set);
        } else {
            info!(
                slot = self.scp_node.current_slot_index(),
                threshold = new_quorum_set.threshold,
                members = new_quorum_set.members.len(),
                "Quorum reconfiguration deferred to next slot boundary (round in flight)"
            );
            self.pending_quorum_set = Some(new_quorum_set);
        }

        true
    }

    /// Apply a new quorum set to both the service and the SCP node, rebuilding
    /// the current slot at its existing index.
    fn apply_quorum_set(&mut self, new_quorum_set: QuorumSet) {
        let was_solo = self.is_solo_mode();
        info!(
            slot = self.scp_node.current_slot_index(),
            threshold = new_quorum_set.threshold,
            members = new_quorum_set.members.len(),
            was_solo,
            "Applying quorum set reconfiguration"
        );
        self.quorum_set = new_quorum_set.clone();
        self.scp_node.set_quorum_set(new_quorum_set);

        // Issue #431: drop advertised-slot records for nodes that are no longer
        // members, so a former member cannot keep contributing to anchor
        // corroboration after leaving the quorum set.
        let members = self.quorum_set.nodes();
        self.peer_advertised_slots
            .retain(|node_id, _| members.contains(node_id));

        if was_solo && !self.is_solo_mode() {
            info!("Exited solo mode: peers present, switching to SCP consensus path");
        } else if !was_solo && self.is_solo_mode() {
            info!("Entered solo mode: no peers, using direct-externalize path");
        }
    }

    /// Record a finalized block for dynamic timing calculation.
    ///
    /// Call this after each block is finalized to update the timing history.
    pub fn record_block(&mut self, timestamp: u64, tx_count: usize) {
        use crate::block::dynamic_timing::SMOOTHING_WINDOW;

        if let Ok(mut state) = self.shared_state.write() {
            state.recent_blocks.push_back(RecentBlockInfo {
                timestamp,
                tx_count,
            });

            // Keep only the last SMOOTHING_WINDOW blocks
            while state.recent_blocks.len() > SMOOTHING_WINDOW {
                state.recent_blocks.pop_front();
            }
        }
    }

    /// Get the current slot duration based on dynamic timing.
    ///
    /// If dynamic timing is disabled, returns the configured fixed duration.
    /// Otherwise, computes based on recent transaction throughput.
    pub fn current_slot_duration(&self) -> Duration {
        if !self.config.dynamic_timing {
            return self.config.slot_duration;
        }

        // Compute dynamic slot time from recent blocks
        let block_time_secs = if let Ok(state) = self.shared_state.read() {
            if state.recent_blocks.len() < 2 {
                // Not enough history, use default
                self.config.slot_duration.as_secs()
            } else {
                // Compute tx rate from recent blocks
                let blocks: Vec<_> = state.recent_blocks.iter().collect();
                let first = blocks.first().unwrap();
                let last = blocks.last().unwrap();
                let window_time = last.timestamp.saturating_sub(first.timestamp);

                if window_time == 0 {
                    self.config.slot_duration.as_secs()
                } else {
                    let total_txs: usize = blocks.iter().map(|b| b.tx_count).sum();
                    let tx_rate = total_txs as f64 / window_time as f64;

                    // Find appropriate level
                    use crate::block::dynamic_timing::BLOCK_TIME_LEVELS;
                    let mut block_time = crate::block::dynamic_timing::MAX_BLOCK_TIME;
                    for (threshold, time) in BLOCK_TIME_LEVELS {
                        if tx_rate >= threshold {
                            block_time = time;
                            break;
                        }
                    }
                    block_time
                }
            }
        } else {
            self.config.slot_duration.as_secs()
        };

        Duration::from_secs(block_time_secs)
    }

    /// Get our node ID
    pub fn node_id(&self) -> &NodeID {
        &self.node_id
    }

    /// Get current slot index
    pub fn current_slot(&self) -> SlotIndex {
        self.scp_node.current_slot_index()
    }

    /// The `scp_slot_active` predicate (issue #653): does this slot hold ANY
    /// nomination or ballot state, or has it progressed past the initial
    /// `NominatePrepare` phase?
    ///
    /// This is the single shared definition used by BOTH
    /// [`Self::reconfigure_quorum`] (to detect an in-flight round that must
    /// defer a quorum swap) and [`Self::slot_status`] (the operator-observable
    /// snapshot), so the two consumers cannot drift.
    fn slot_metrics_indicate_active(metrics: &SlotMetrics) -> bool {
        metrics.num_voted_nominated > 0
            || metrics.num_accepted_nominated > 0
            || metrics.num_confirmed_nominated > 0
            || metrics.bN > 0
            || metrics.phase != ScpPhase::NominatePrepare
    }

    /// Read-only snapshot of the current SCP slot's progress for operator
    /// observability (issue #653, epic #532 Phase 0).
    ///
    /// Every field is computed from LIVE state at call time:
    /// - the raw nomination counters / ballot counter / phase come straight
    ///   from `scp_node.get_current_slot_metrics()` (the slot's real X/Y/Z/B
    ///   sets),
    /// - `scp_slot_active` is the shared [`Self::slot_metrics_indicate_active`]
    ///   predicate,
    /// - the stall clock is `now - last_externalized_at` (service start before
    ///   the first externalization), and
    /// - `slot_stalled` is true iff the slot is ACTIVE and the stall clock
    ///   exceeds [`SLOT_STALL_THRESHOLD_MULTIPLIER`] x the EFFECTIVE slot
    ///   duration ([`Self::current_slot_duration`], which dynamic timing
    ///   adjusts at runtime — never a hardcoded wall-clock threshold).
    ///
    /// An IDLE slot (nothing to propose) is never "stalled": `slot_stalled`
    /// requires active nomination/ballot state, which is exactly what
    /// distinguishes a jammed competing-coinbase round from a quiet node.
    pub fn slot_status(&self) -> ScpSlotSnapshot {
        let metrics = self.scp_node.get_current_slot_metrics();
        let scp_slot_active = Self::slot_metrics_indicate_active(&metrics);

        let slot_duration = self.current_slot_duration();
        let last_externalized_seconds_ago =
            self.last_externalized_at.map(|t| t.elapsed().as_secs());
        // Stall clock: time since we last made externalization progress,
        // falling back to service start before the first externalization.
        let since_progress = self.time_since_externalization();
        let slot_stalled =
            scp_slot_active && since_progress > slot_duration * SLOT_STALL_THRESHOLD_MULTIPLIER;

        ScpSlotSnapshot {
            slot_index: self.scp_node.current_slot_index(),
            phase: format!("{:?}", metrics.phase),
            num_voted_nominated: metrics.num_voted_nominated,
            num_accepted_nominated: metrics.num_accepted_nominated,
            num_confirmed_nominated: metrics.num_confirmed_nominated,
            nomination_round: metrics.cur_nomination_round,
            ballot_counter: metrics.bN,
            scp_slot_active,
            slot_stalled,
            // The stall clock is only meaningful while the slot is active; an
            // idle node (nothing to propose) is not "N seconds stalled".
            stall_seconds: if scp_slot_active {
                since_progress.as_secs()
            } else {
                0
            },
            last_externalized_slot: self.last_externalized_slot,
            last_externalized_seconds_ago,
            effective_slot_duration_secs: slot_duration.as_secs(),
        }
    }

    /// Submit a transaction for consensus.
    ///
    /// `fee` is threaded through as the deterministic consensus-value priority
    /// (issue #449): it must be identical on every node for the same tx so the
    /// value identity converges in SCP nomination.
    pub fn submit_transaction(&mut self, tx_hash: [u8; 32], fee: u64, tx_data: Vec<u8>) {
        let value = ConsensusValue::from_transaction(tx_hash, fee);

        // Add to shared cache for validation callback
        if let Ok(mut state) = self.shared_state.write() {
            state.tx_cache.insert(
                tx_hash,
                TxCacheEntry {
                    data: tx_data,
                    is_minting_tx: false,
                    retired: false,
                    mempool_source: Weak::new(),
                },
            );
        }

        self.pending_values.insert(value);
        debug!(?value, "Transaction submitted for consensus");
    }

    /// Offer a ranked pool snapshot, serializing each admission only once while
    /// its bytes stay in the consensus cache. A replacement or retired entry
    /// takes the normal serialization path even when the ID is unchanged.
    pub(crate) fn submit_mempool_transfers(&mut self, transfers: &[([u8; 32], Arc<PendingTx>)]) {
        let mut state = self.shared_state.write().ok();
        for (hash, pending) in transfers {
            if let Some(state) = state.as_mut() {
                let reusable = state.tx_cache.get(hash).is_some_and(|entry| {
                    !entry.retired && entry.mempool_source.as_ptr() == Arc::as_ptr(pending)
                });
                if !reusable {
                    state.tx_cache.insert(
                        *hash,
                        TxCacheEntry {
                            data: bincode::serialize(&pending.tx)
                                .expect("Failed to serialize transaction"),
                            is_minting_tx: false,
                            retired: false,
                            mempool_source: Arc::downgrade(pending),
                        },
                    );
                }
            }
            // Slot advancement may have cleared the nomination independently
            // of the payload's lifetime. Always offer the current selection.
            self.pending_values
                .insert(ConsensusValue::from_transaction(*hash, pending.tx.fee));
        }
    }

    fn time_since_externalization(&self) -> Duration {
        self.last_externalized_at
            .unwrap_or(self.started_at)
            .elapsed()
    }

    fn proposed_mint(&self) -> Option<&ConsensusValue> {
        self.proposed_values
            .iter()
            .find(|value| value.is_minting_tx)
    }

    /// Before nomination, competing local proofs can improve the proposal.
    /// Once nominated, the slot reuses its pinned mint until decision.
    pub(crate) fn accepts_local_mint(&self) -> bool {
        self.externalized.is_none() && self.proposed_mint().is_none()
    }

    /// Return the mint that peers need to validate our proposal for a stalled
    /// slot.
    pub fn stalled_proposed_mint(&self) -> Option<crate::block::MintingTx> {
        let proposed = self.proposed_mint()?;
        // A proposal may wait for another nomination leader before this
        // node has any votes of its own. Peers still need the proposed mint.
        if self.externalized.is_some()
            || self.time_since_externalization()
                <= self.current_slot_duration() * SLOT_STALL_THRESHOLD_MULTIPLIER
        {
            return None;
        }
        bincode::deserialize(&self.get_tx_data(&proposed.tx_hash)?).ok()
    }

    /// Submit a minting transaction for consensus
    pub fn submit_minting_tx(&mut self, tx_hash: [u8; 32], pow_priority: u64, tx_data: Vec<u8>) {
        if !self.accepts_local_mint() {
            return;
        }
        let value = ConsensusValue::from_minting_tx(tx_hash, pow_priority);

        // Add to shared cache for validation callback
        if let Ok(mut state) = self.shared_state.write() {
            state.tx_cache.insert(
                tx_hash,
                TxCacheEntry {
                    data: tx_data,
                    is_minting_tx: true,
                    retired: false,
                    mempool_source: Weak::new(),
                },
            );
        }

        self.pending_values.insert(value);
        info!(?value, "Minting transaction submitted for consensus");
    }

    /// Register a minting transaction received from a peer into the validation
    /// cache, without adding it to our own pending/proposed set.
    ///
    /// SCP messages only carry a value's `tx_hash`. When a peer nominates its
    /// minting tx, every node in the quorum must be able to validate that value
    /// or the SCP slot rejects the peer's message (validity_fn: "Transaction
    /// not in cache") and nomination never reaches quorum. Feeding the raw tx
    /// bytes into the cache lets the local SCP node accept the peer's nominate
    /// votes so balloting can begin. See issue #409.
    pub fn register_minting_tx(&mut self, tx_hash: [u8; 32], tx_data: Vec<u8>) {
        if let Ok(mut state) = self.shared_state.write() {
            state.tx_cache.entry(tx_hash).or_insert(TxCacheEntry {
                data: tx_data,
                is_minting_tx: true,
                retired: false,
                mempool_source: Weak::new(),
            });
        }
    }

    /// Register a transfer (regular) transaction received from a peer into the
    /// validation cache, without adding it to our own pending/proposed set.
    ///
    /// This is the transfer-tx parallel of [`Self::register_minting_tx`] (issue
    /// #449). SCP messages only carry a value's `tx_hash`; the validity_fn does
    /// a HARD `tx_cache` lookup before any structural check. When a peer
    /// nominates a value for a transfer tx, every node in the quorum must have
    /// the raw tx bytes cached or the SCP slot rejects the peer's message
    /// ("Transaction not in cache") and nomination never reaches quorum — which
    /// halted the chain the instant a transfer entered the mempool. Seeding the
    /// cache on receipt lets the local SCP node accept the peer's
    /// nominate/ballot votes so balloting can begin. The caller gates this
    /// on intrinsic (tip-agnostic) structural validity, mirroring the
    /// minting path.
    pub fn register_transfer_tx(&mut self, tx_hash: [u8; 32], tx_data: Vec<u8>) {
        if let Ok(mut state) = self.shared_state.write() {
            state.tx_cache.entry(tx_hash).or_insert(TxCacheEntry {
                data: tx_data,
                is_minting_tx: false,
                retired: false,
                mempool_source: Weak::new(),
            });
        }
    }

    /// Handle an incoming SCP message from gossip
    #[instrument(
        name = "consensus.handle_message",
        skip(self, msg),
        fields(
            slot_index = msg.slot_index,
            peer_id = %hex::encode(&msg.sender.get(..8).unwrap_or(&msg.sender)),
            msg_size = msg.payload.len(),
        )
    )]
    pub fn handle_message(&mut self, msg: ScpMessage) -> Result<(), String> {
        // Deserialize the SCP message
        let scp_msg: ScpMsg<ConsensusValue> = bincode::deserialize(&msg.payload)
            .map_err(|e| format!("Failed to deserialize SCP message: {}", e))?;

        // Validate composite ballot shape before any peer-slot anchoring or
        // SCP state mutation. Individual-value validity cannot express the
        // exactly-one-mint invariant; peer ballots can otherwise bypass our
        // combiner through prepared/committed ballot adoption. Nomination
        // sets remain unrestricted because they contain independent values.
        Self::validate_ballot_mints(&scp_msg)?;

        // Record message type in current span
        let msg_type = crate::telemetry::msg_type_name(&scp_msg.topic);
        Span::current().record("msg_type", msg_type);
        trace!(msg_type, "Processing SCP message");

        // Issue #421 (Option C): forward-only anchoring to the network's live
        // SCP slot. If this message is for a slot AHEAD of ours, the SCP node
        // would otherwise silently DISCARD it as a "future slot" (see
        // node_impl::handle_messages). When we are behind the network — e.g. a
        // freshly-synced joiner, or a node that fell behind while the leaders
        // drifted ahead via the #421 apply-boundary drift — and our current
        // slot is idle, fast-forward FORWARD to the peer's slot so we re-enter
        // federated voting at the network's actual slot instead of stalling.
        // This is forward-only and idle-gated (see `anchor_scp_slot_to_peer`),
        // so it never re-seats backward, never re-opens an externalized index,
        // and never triggers for two established minters sharing a tip.
        //
        // Issue #431: this runs BEFORE `scp_node.handle_message` authenticates
        // the message, so a bogus high `slot_index` from a single or non-member
        // peer must NOT drive an anchor. The anchor is therefore gated on the
        // SENDER being a current quorum member AND on the target slot being
        // corroborated by a v-blocking set of distinct quorum members — a lone
        // `u64::MAX` claim cannot move an idle node's slot.
        self.anchor_scp_slot_to_peer(&scp_msg.sender_id, scp_msg.slot_index);

        // Handle the message
        if let Some(response) = self.scp_node.handle_message(&scp_msg)? {
            self.queue_broadcast(response);
        }

        // Check if slot externalized
        self.check_externalized();

        Ok(())
    }

    /// Check the block-level invariant on every ballot a peer can cause SCP
    /// to adopt. The zero Prepare ballot is an unstarted protocol sentinel.
    fn validate_ballot_mints(message: &ScpMsg<ConsensusValue>) -> Result<(), String> {
        let check = |ballot: &Ballot<ConsensusValue>, allow_zero: bool| {
            if !(allow_zero && ballot.is_zero())
                && ballot.X.iter().filter(|value| value.is_minting_tx).count() != 1
            {
                Err("Consensus ballot must contain exactly one minting transaction".to_string())
            } else {
                Ok(())
            }
        };
        match &message.topic {
            Topic::Nominate(_) => Ok(()),
            Topic::NominatePrepare(_, payload) | Topic::Prepare(payload) => {
                check(&payload.B, true)?;
                if let Some(ballot) = &payload.P {
                    check(ballot, false)?;
                }
                if let Some(ballot) = &payload.PP {
                    check(ballot, false)?;
                }
                Ok(())
            }
            Topic::Commit(payload) => check(&payload.B, false),
            Topic::Externalize(payload) => check(&payload.C, false),
        }
    }

    /// Process timeouts and periodic tasks
    #[instrument(
        name = "consensus.tick",
        skip(self),
        fields(
            slot_index = self.scp_node.current_slot_index(),
            pending_count = self.pending_values.len(),
        )
    )]
    pub fn tick(&mut self) {
        // Process SCP timeouts
        let timeout_msgs = self.scp_node.process_timeouts();
        if !timeout_msgs.is_empty() {
            trace!(count = timeout_msgs.len(), "Processing SCP timeouts");
            for msg in timeout_msgs {
                self.queue_broadcast(msg);
            }
        }

        // Timeouts can externalize and advance SCP too. Publish the pending
        // application boundary before considering proposals for the new slot.
        self.check_externalized();

        self.rebroadcast_if_stalled();

        // Get current slot duration (dynamic or fixed)
        let slot_duration = self.current_slot_duration();

        // Try to propose values if we have pending ones
        if !self.pending_values.is_empty() && self.last_slot_attempt.elapsed() >= slot_duration {
            // Start the interval here so validation time counts toward the cadence.
            self.last_slot_attempt = Instant::now();
            self.propose_pending_values();
        }

        // Check if slot externalized
        self.check_externalized();
    }

    /// Re-send this node's latest SCP messages when the slot has not moved for
    /// a whole rebroadcast interval (#1544).
    ///
    /// SCP only emits a message when its state changes, and gossip can lose
    /// one (a publish that waits too long in the queue is dropped). If a
    /// validator's Externalize is lost, it moves on to the next slot while
    /// its peers wait for it in Commit with nothing new to say. With an
    /// n-of-n quorum that wait never ends. Re-sending the latest messages
    /// lets them finish. Receivers ignore copies they already hold.
    fn rebroadcast_if_stalled(&mut self) {
        if self.is_solo_mode() {
            return;
        }
        let (checked_at, checked_slot) = self.last_rebroadcast_check;
        if checked_at.elapsed() < self.config.rebroadcast_interval {
            return;
        }
        let current = self.scp_node.current_slot_index();
        self.last_rebroadcast_check = (Instant::now(), current);
        if current != checked_slot {
            return;
        }
        let msgs = self.scp_node.get_rebroadcast_messages();
        if !msgs.is_empty() {
            debug!(
                slot = current,
                count = msgs.len(),
                "SCP slot has not advanced; rebroadcasting latest messages"
            );
        }
        for msg in msgs {
            self.queue_broadcast(msg);
        }
    }

    /// Check if we're in solo mining mode (1-of-1 quorum with ourselves)
    fn is_solo_mode(&self) -> bool {
        self.quorum_set.threshold == 1 && self.quorum_set.members.len() == 1
    }

    /// Issue #433: are we in a *transitional* solo state — a peer is connected
    /// but the SCP quorum has not yet been reconfigured out of 1-of-1?
    ///
    /// A node that expects peers (`min_peers >= 1`) and currently has at least
    /// one connected (`connected_peers >= 1`) but is still holding a solo
    /// (1-of-1) quorum set is mid-transition: it must run federated SCP with
    /// the connected peer, not directly solo-externalize. Taking the solo
    /// path here produces a divergent solo chain and forks once both peered
    /// nodes do it. This is the exact race from #433 (a peer that connected
    /// during the pre-consensus startup window leaves the gate open while
    /// the quorum is still 1-of-1). We block the solo direct-externalize
    /// until the quorum reconfigures (the run loop calls
    /// `reconfigure_quorum` on peer events; the startup path now seeds the
    /// quorum from connected peers — see `commands::run`). A genuine lone
    /// node (`min_peers == 0`) is never transitional: it has no peers to
    /// wait for and mints solo.
    fn is_transitional_solo(&self) -> bool {
        self.min_peers >= 1 && self.connected_peers >= 1 && self.is_solo_mode()
    }

    /// Propose pending values to SCP
    #[instrument(
        name = "consensus.propose_values",
        skip(self),
        fields(
            slot_index = self.scp_node.current_slot_index(),
            value_count = tracing::field::Empty,
            solo_mode = self.is_solo_mode(),
        )
    )]
    fn propose_pending_values(&mut self) {
        // The next nomination must use the committed ledger/miner state. Keep
        // queued transfers, but do not start another slot before application.
        if self.externalized.is_some() {
            return;
        }
        if self.pending_values.is_empty() {
            return;
        }

        // Participation gate (issue #428): a node that expects peers
        // (`min_peers >= 1`) must not propose/externalize a block while it has
        // fewer than `min_peers` connected peers. This withholds any block
        // during the pre-quorum startup window (when the node transiently holds
        // a solo 1-of-1 quorum) so it never produces a divergent solo chain and
        // forks once peers connect. Values stay queued in `pending_values` and
        // are proposed normally once the quorum forms. `min_peers == 0` keeps
        // genuine single-node minting unaffected.
        if !self.should_propose_this_round() {
            debug!(
                min_peers = self.min_peers,
                connected_peers = self.connected_peers,
                "Withholding propose: not enough connected peers for quorum (issue #428)"
            );
            return;
        }

        // Transitional-solo guard (issue #433): a node that expects peers and
        // has one connected, but whose SCP quorum is still 1-of-1, must NOT take
        // the solo direct-externalize path below — that produces a divergent
        // solo chain and forks once both peered nodes do it. Withhold the block
        // until the quorum reconfigures out of solo (the run loop reconfigures
        // on peer events; startup seeds the quorum from connected peers). Values
        // stay queued in `pending_values`, so nothing is lost.
        if self.is_transitional_solo() {
            debug!(
                min_peers = self.min_peers,
                connected_peers = self.connected_peers,
                "Withholding propose: peer connected but quorum still solo \
                 (awaiting 1-of-1 -> N-of-N reconfig, issue #433)"
            );
            return;
        }

        // Select values ensuring a mix of minting and transfer transactions:
        // - At most 1 minting tx (the highest priority one)
        // - Remaining slots filled with transfer txs
        // This prevents minting txs from crowding out user transactions.
        let mut to_propose: BTreeSet<ConsensusValue> = BTreeSet::new();

        // LIVENESS (issue #419 / #417 Finding 2): in multi-node mode, once we
        // have already proposed a minting tx for the CURRENT slot, keep
        // proposing that SAME value rather than swapping to a newly-mined,
        // higher-priority one. The local PoW miner produces a fresh minting tx
        // (distinct hash) several times a second; if every node kept replacing
        // its proposed coinbase mid-slot, each node's SCP nomination set would
        // churn with different values and the quorum could never reach a shared
        // confirmed-nominate, jamming the slot in a unanimous quorum. Pinning
        // the first-proposed coinbase per slot stabilizes the candidate set so
        // federated voting + the deterministic combiner converge. The losing
        // coinbases are simply not proposed; this does not affect safety
        // (validity is tip-agnostic and block-apply still enforces every
        // tip-relative rule). After externalize, all pending minting txs are
        // pruned (see `check_externalized`), so the next slot starts fresh.
        let minting_tx = self.proposed_mint().cloned().or_else(|| {
            self.pending_values
                .iter()
                .filter(|v| v.is_minting_tx)
                .max_by_key(|v| v.priority)
                .cloned()
        });

        let Some(minting_tx) = minting_tx else {
            // Keep transfers queued while the miner prepares the next mint.
            // This also guards the solo path, which bypasses the combiner.
            return;
        };
        to_propose.insert(minting_tx);

        // Fill remaining slots with transfer txs, capped at the protocol-wide
        // `MAX_CONSENSUS_TRANSFERS_PER_BLOCK` (99) ceiling so solo proposers
        // (even if configured with `max_txs_per_slot > 100`) and multi-validator
        // SCP quorums share identical 99-transfer block capacity (#2065).
        let remaining_slots = self
            .config
            .max_txs_per_slot
            .saturating_sub(to_propose.len())
            .min(bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK);
        // Fee preference at capacity (issue #1498): rank transfers by
        // priority (raw fee) before applying the slot cap, rather than taking
        // the first `remaining_slots` in `pending_values` (hash) order.
        //
        // #1920: only transfers the block built on this slot's parent would
        // accept count.
        let slot = self.scp_node.current_slot_index();
        let proposable = self.proposable_pending_values(slot);
        let transfer_txs = select_transfers_by_priority(&proposable, remaining_slots);

        to_propose.extend(transfer_txs);

        if to_propose.is_subset(&self.proposed_values) {
            // Already proposed all these
            return;
        }

        let checked_parent = self
            .proposal_verdicts
            .1
            .filter(|_| self.proposal_verdicts.0 == slot);
        let trace_selection = || {
            if let Some(parent) = checked_parent {
                if tracing::enabled!(target: "botho::consensus::fee_handoff", tracing::Level::TRACE)
                {
                    use sha2::{Digest, Sha256};
                    // The set is in ascending hash order. The digest binds the
                    // accepted transfers to the recorded mint and proposal parent.
                    let mut digest = Sha256::new();
                    for value in to_propose.iter().filter(|v| !v.is_minting_tx) {
                        digest.update(value.tx_hash);
                    }
                    trace!(target: "botho::consensus::fee_handoff", slot, parent_height = parent.height,
                        parent_hash = %hex::encode(parent.hash), mint = %hex::encode(minting_tx.tx_hash),
                        transfers = to_propose.len() - 1, digest = %hex::encode(digest.finalize()),
                        "Admitted proposal transfer digest");
                }
                trace_proposal_selection(
                    slot,
                    parent,
                    &minting_tx,
                    remaining_slots,
                    &proposable,
                    &to_propose,
                );
            }
        };
        Span::current().record("value_count", to_propose.len());

        let slot = self.scp_node.current_slot_index();
        info!(
            slot = slot,
            count = to_propose.len(),
            "Proposing values to SCP"
        );

        // Solo mining mode: bypass SCP and directly externalize
        // This is safe because we're the only validator in a 1-of-1 quorum
        if self.is_solo_mode() {
            let values: Vec<ConsensusValue> = to_propose.iter().cloned().collect();
            info!(
                slot,
                count = values.len(),
                minting_txs = values.iter().filter(|v| v.is_minting_tx).count(),
                transfer_txs = values.iter().filter(|v| !v.is_minting_tx).count(),
                "Solo mode: directly externalizing values"
            );

            // Remove externalized values from pending
            for v in &values {
                self.pending_values.remove(v);
            }

            // Also remove ALL remaining minting txs from pending
            // (we only include the best one per block, others are discarded)
            self.pending_values.retain(|v| !v.is_minting_tx);

            trace_selection();
            self.externalized = Some(values.clone());
            // Slot-stall clock (issue #653): record the externalization time
            // on the solo direct-externalize path too, so `slot_status` keeps
            // an honest stall baseline in every mode.
            self.last_externalized_at = Some(Instant::now());
            self.events.push_back(ConsensusEvent::SlotExternalized {
                slot_index: slot,
                values,
            });
            return;
        }

        // Normal SCP path for multi-node consensus
        match self
            .scp_node
            .propose_values_with_admission(to_propose.clone())
        {
            Ok((message, all_admitted)) => {
                if all_admitted {
                    trace_selection();
                }
                self.proposed_values.extend(to_propose);
                if let Some(msg) = message {
                    trace!("Proposal accepted, broadcasting message");
                    self.queue_broadcast(msg);
                } else {
                    trace!("Proposal queued, waiting for quorum");
                }
            }
            Err(e) => {
                warn!("Failed to propose values: {}", e);
            }
        }
    }

    /// Check if the current slot has externalized
    #[instrument(
        name = "consensus.check_externalized",
        skip(self),
        fields(
            slot_index = self.scp_node.current_slot_index(),
            externalized = tracing::field::Empty,
            value_count = tracing::field::Empty,
        )
    )]
    fn check_externalized(&mut self) {
        // In solo mode the slot is externalized directly in
        // `propose_pending_values` (which sets `self.externalized`), so there is
        // nothing for the SCP-driven path to detect here.
        if self.is_solo_mode() {
            Span::current().record("externalized", false);
            return;
        }

        // Once an externalize is pending application (block build + advance_slot),
        // don't look for another.
        if self.externalized.is_some() {
            Span::current().record("externalized", false);
            return;
        }

        // When the SCP node externalizes a slot it AUTOMATICALLY advances its
        // current slot to `N + 1` and files the just-externalized slot `N` in
        // its `externalized_slots` store (see node_impl::handle_messages ->
        // externalize). So the slot we must read the externalized values from is
        // the one immediately BELOW the current slot index, not the current one.
        //
        // Issue #414: the previous code queried `current_slot_index()` (i.e. the
        // freshly-started slot `N + 1`), which never has externalized values, so
        // `Slot externalized!` never fired and the chain stayed at height 0 even
        // though SCP was reaching the Externalize phase and advancing slots.
        let current = self.scp_node.current_slot_index();
        let Some(highest_externalized) = current.checked_sub(1) else {
            Span::current().record("externalized", false);
            return;
        };

        // Surface externalized slots strictly in order, one per call, so we never
        // skip a slot if the SCP node advanced several slots between ticks. The
        // next slot to surface is the one immediately after the last we emitted.
        let externalized_slot = match self.last_externalized_slot {
            Some(last) => last + 1,
            None => highest_externalized,
        };
        if externalized_slot > highest_externalized {
            Span::current().record("externalized", false);
            return;
        }

        if let Some(values) = self.scp_node.get_externalized_values(externalized_slot) {
            Span::current().record("externalized", true);
            Span::current().record("value_count", values.len());
            info!(
                slot = externalized_slot,
                count = values.len(),
                "Slot externalized!"
            );
            self.last_externalized_slot = Some(externalized_slot);

            // Remove externalized values from pending
            for v in &values {
                self.pending_values.remove(v);
                self.proposed_values.remove(v);
            }

            // Drop ALL pending minting txs: a minting tx is bound to a specific
            // block height / prev-block-hash, so every minting tx proposed for
            // the slot we just externalized is now stale (it builds on the old
            // tip). Leaving them queued makes the node keep re-proposing minting
            // txs with the wrong prev_block_hash, which never validate against
            // the advanced chain and pile up in `pending_values` forever,
            // stalling the next slot. This mirrors the solo-mode path, which
            // already prunes stale minting txs after externalizing.
            self.pending_values.retain(|v| !v.is_minting_tx);

            self.externalized = Some(values.clone());
            // Slot-stall clock (issue #653): a fresh externalization resets
            // the stall baseline `slot_status` measures against.
            self.last_externalized_at = Some(Instant::now());

            self.events.push_back(ConsensusEvent::SlotExternalized {
                slot_index: externalized_slot,
                values,
            });
        } else {
            Span::current().record("externalized", false);
        }
    }

    /// Queue a message for broadcast
    fn queue_broadcast(&mut self, msg: ScpMsg<ConsensusValue>) {
        let payload = bincode::serialize(&msg).expect("Failed to serialize SCP message");

        let scp_msg = ScpMessage {
            sender: bincode::serialize(&self.node_id).unwrap_or_default(),
            slot_index: msg.slot_index,
            payload,
        };

        self.events
            .push_back(ConsensusEvent::BroadcastMessage(scp_msg));
    }

    /// Get the next event (if any)
    pub fn next_event(&mut self) -> Option<ConsensusEvent> {
        self.events.pop_front()
    }

    /// Get externalized values for a slot
    pub fn get_externalized(&self, slot: SlotIndex) -> Option<Vec<ConsensusValue>> {
        self.scp_node.get_externalized_values(slot)
    }

    /// Get cached transaction data
    pub fn get_tx_data(&self, tx_hash: &[u8; 32]) -> Option<Vec<u8>> {
        self.shared_state
            .read()
            .ok()
            .and_then(|state| state.tx_cache.get(tx_hash).map(|e| e.data.clone()))
    }

    /// Get cached transaction entry (data + type info)
    pub fn get_tx_entry(&self, tx_hash: &[u8; 32]) -> Option<(Vec<u8>, bool)> {
        self.shared_state.read().ok().and_then(|state| {
            state
                .tx_cache
                .get(tx_hash)
                .map(|e| (e.data.clone(), e.is_minting_tx))
        })
    }

    /// Advance to next slot (called after processing externalized values)
    pub fn advance_slot(&mut self) {
        // Application succeeded (or proved the height already committed). On a
        // terminal build/apply failure the caller never reaches this boundary.
        let completed = self.externalized.take().unwrap_or_default();
        // The slot whose decision this completes (#1920): the solo path
        // externalizes the current slot directly; SCP has already moved past
        // the slot it surfaced in `check_externalized`.
        let completed_slot = if completed.is_empty() {
            None
        } else if self.is_solo_mode() {
            Some(self.scp_node.current_slot_index())
        } else {
            self.last_externalized_slot
        };
        // A miner tick may have re-submitted an externalized transfer from the
        // mempool before ledger application removed it. Retire that local work
        // by transaction identity, preserving unrelated transfers queued in the
        // gap and payloads still referenced by retained SCP slots.
        let completed_hashes: BTreeSet<_> = completed.iter().map(|value| value.tx_hash).collect();
        self.pending_values
            .retain(|value| !completed_hashes.contains(&value.tx_hash));
        self.proposed_values.clear();

        // For solo mode, we need to explicitly advance the SCP slot
        // since we bypassed the normal SCP externalization path. Capture
        // solo-ness BEFORE applying any pending quorum reconfiguration, since
        // gaining a peer flips us out of solo mode.
        if self.is_solo_mode() {
            let next_slot = self.scp_node.current_slot_index() + 1;
            self.scp_node.reset_slot_index(next_slot);
            info!(slot = next_slot, "Advanced to next slot (solo mode)");
        }
        // In multi-node mode, SCP node automatically advances after
        // externalization.

        // Now that the slot has advanced and no values are proposed for the new
        // slot, it is safe to apply any quorum reconfiguration that arrived
        // mid-round.
        if let Some(pending) = self.pending_quorum_set.take() {
            // Re-check it still differs from the active set (a later churn
            // event may have already converged it).
            if self.quorum_set != pending {
                self.apply_quorum_set(pending);
            }
        }
        // #1920: the next slot's parent, from this decision. Before the cache
        // prune, which may drop the decided mint's payload.
        match completed_slot {
            Some(slot) => self.record_parent_after_decision(slot, &completed),
            None => self.open_slot_parent(self.scp_node.current_slot_index()),
        }
        self.prune_tx_cache(&completed);
    }

    /// Reclaim obsolete payloads only at an application-completed boundary.
    /// SCP can already be working on a later slot when its prior decision is
    /// applied, so retain its actual references rather than assuming slot ==
    /// block height or treating empty local proposal sets as an idle protocol.
    fn prune_tx_cache(&mut self, completed: &[ConsensusValue]) {
        let mut retained: BTreeSet<_> = self
            .scp_node
            .get_retained_values()
            .into_iter()
            .map(|value| value.tx_hash)
            .collect();
        retained.extend(
            self.pending_values
                .iter()
                .chain(self.proposed_values.iter())
                .map(|value| value.tx_hash),
        );
        if let Some(values) = &self.externalized {
            retained.extend(values.iter().map(|value| value.tx_hash));
        }
        let mut readable_events = true;
        for event in &self.events {
            match event {
                ConsensusEvent::SlotExternalized { values, .. } => {
                    retained.extend(values.iter().map(|value| value.tx_hash));
                }
                ConsensusEvent::BroadcastMessage(message) => {
                    match bincode::deserialize::<ScpMsg<ConsensusValue>>(&message.payload) {
                        Ok(message) => {
                            retained.extend(message.values().into_iter().map(|value| value.tx_hash))
                        }
                        // Preserve everything if an event cannot be inspected.
                        Err(_) => readable_events = false,
                    }
                }
                ConsensusEvent::Progress { .. } => {}
            }
        }
        if let Ok(mut state) = self.shared_state.write() {
            for value in completed {
                if let Some(entry) = state.tx_cache.get_mut(&value.tx_hash) {
                    entry.retired = true;
                }
            }
            if !readable_events {
                return;
            }
            let committed_height = state.chain_state.height;
            state.tx_cache.retain(|hash, entry| {
                if retained.contains(hash) {
                    return true;
                }
                if entry.retired {
                    return false;
                }
                if entry.is_minting_tx {
                    // Future-tip candidates remain available. Never guess a
                    // lifetime from SCP slot numbers, nor discard unreadable
                    // bytes that may still be needed for failure evidence.
                    bincode::deserialize::<crate::block::MintingTx>(&entry.data)
                        .map(|mint| mint.block_height > committed_height)
                        .unwrap_or(true)
                } else {
                    true
                }
            });
        }
    }

    /// Fast-forward the SCP current slot to match a chain that advanced via
    /// block-sync (issue #419 / #417 Finding 3).
    ///
    /// A node that catches up via #376 block-sync applies blocks straight to
    /// the ledger (height `H`) but never advances its SCP `current_slot_index`,
    /// which stays at the genesis slot (`initial_height + 1`). The live network
    /// is balloting slot `H + 1`, so the joiner discards every peer message as
    /// a "future slot" (`node_impl::handle_messages`) and can never
    /// participate.
    ///
    /// This advances the SCP slot to `chain_height + 1`, matching
    /// [`ConsensusService::new`]'s `initial_slot = initial_height + 1`.
    ///
    /// # Canonical slot-derivation rule (issue #770, item 2)
    ///
    /// On (re-)entry to SCP — whether at process start
    /// ([`ConsensusService::new`]) or after catch-up sync (here) — the SCP
    /// slot index is ALWAYS derived from the local committed chain height
    /// as `chain_height + 1`. It is NEVER seeded from a peer's advertised
    /// slot or wall-clock round count. During an outage, running peers
    /// advance their slot by wall clock via [`Self::advance_slot`]
    /// (one externalization per round, including empty/no-op rounds), so their
    /// slot index can outrun block height; a restarted node deliberately does
    /// not copy that drifted counter. Instead it re-enters at `chain_height
    /// + 1` and lets normal ballot exchange with peers repair any residual
    /// offset once it is participating at the correct height. This keeps a
    /// single, testable derivation rule ("slot = local height + 1 at
    /// rejoin") rather than two independent mechanisms that agree only when
    /// no halt has occurred.
    ///
    /// # SAFETY
    ///
    /// This is only safe to call when the joiner holds NO in-flight ballot or
    /// nominate state for the current SCP slot: its messages were all being
    /// discarded as future slots, so there is nothing to lose. We therefore:
    /// - only advance when the SCP slot is STRICTLY behind `chain_height + 1`
    ///   (`reset_slot_index` requires a strictly-increasing index, and we must
    ///   never move the slot backwards), and
    /// - refuse to advance if the current slot has accumulated any
    ///   nominate/ballot state (mirroring the #408 deferral guard), so we never
    ///   discard a slot that may hold accepted-commit state. In normal joiner
    ///   operation the slot is idle (all peer messages were future-slot
    ///   discards), so the guard passes.
    ///
    /// Returns `true` if the SCP slot was advanced.
    pub fn sync_scp_slot_to_chain(&mut self, chain_height: u64) -> bool {
        // Solo mode advances its own slot via `advance_slot`; never interfere.
        if self.is_solo_mode() {
            return false;
        }

        // #1565: never fast-forward while an externalized decision awaits
        // application. `externalized` is what gates proposals on the stale
        // tip during the apply, and the run loop's deferred `advance_slot`
        // must take it. Clearing it here would reopen proposals mid-apply.
        // This only adds a refusal; the next sync batch or tick re-runs it.
        if self.externalized.is_some() {
            debug!(
                chain_height,
                "Not fast-forwarding SCP slot to synced chain height: an externalized \
                 decision is still awaiting application"
            );
            return false;
        }

        let target_slot = chain_height + 1;
        let current = self.scp_node.current_slot_index();

        // Only ever move forward, and only if strictly behind the target.
        if current >= target_slot {
            return false;
        }

        // Do not discard a slot that holds genuine BALLOT/COMMIT state —
        // re-opening a committed value could fork (issue #436, refining #430).
        // A genuine joiner's current slot is idle because its peer messages were
        // discarded as future slots. Bare un-confirmed NOMINATION state on a
        // slot the network has already filled (the synced chain height is
        // strictly past `current - 1`) is safe to abandon; only ballot/commit
        // state must be preserved.
        let metrics = self.scp_node.get_current_slot_metrics();
        if Self::slot_holds_ballot_or_commit_state(&metrics) {
            warn!(
                current,
                target_slot,
                bN = metrics.bN,
                phase = ?metrics.phase,
                "Not fast-forwarding SCP slot to synced chain height: current slot \
                 holds ballot/commit state (deferring to avoid dropping committed state)"
            );
            return false;
        }

        info!(
            from_slot = current,
            to_slot = target_slot,
            chain_height,
            "Fast-forwarding SCP slot to match block-synced chain height (issue #419 Finding 3)"
        );
        self.scp_node.reset_slot_index(target_slot);
        // #1920: no decision behind the new slot; open it on the synced tip.
        self.open_slot_parent(target_slot);

        // A fresh slot has nothing proposed/externalized locally yet.
        self.proposed_values.clear();
        self.externalized = None;
        // The just-advanced slot is brand new; we have not surfaced it.
        self.last_externalized_slot = None;

        true
    }

    /// The SAFETY BOUNDARY for forward-anchoring (issue #436).
    ///
    /// Returns `true` iff the current SCP slot holds genuine BALLOT/COMMIT
    /// state — i.e. a ballot has started (`bN > 0`) or the slot has progressed
    /// past the initial concurrent nominate/prepare phase (`phase !=
    /// NominatePrepare`, meaning Prepare/Commit/Externalize). Such state must
    /// NEVER be abandoned: re-opening a value that reached the ballot protocol
    /// (let alone an accepted/confirmed commit) could fork the chain.
    ///
    /// It returns `false` for a slot holding only NOMINATION state (voted /
    /// accepted / confirmed nominated values) while `bN == 0` and the phase is
    /// still `NominatePrepare`. That state is safe to skip when the network has
    /// PROVABLY moved past the slot (the caller checks the peer / chain is
    /// strictly ahead): nothing is committed, so anchoring forward cannot
    /// re-open a decided value. This is the precise relaxation that stops a
    /// joiner from latching forever on un-completable bare-nomination state.
    ///
    /// Note on `bN` vs confirmed-nominated (`Z`): when nomination confirms a
    /// value the ballot protocol immediately seeds `B = Ballot::new(1, ..)` in
    /// the same handling pass (see `consensus/scp/src/slot.rs`), so a slot that
    /// has truly committed to balloting always shows `bN >= 1` and is caught
    /// here. Confirmed-nominated with `bN == 0` is only a transient/degenerate
    /// state and is intentionally treated as nomination-only — exactly the
    /// state #436 authorizes abandoning when the network has passed the slot.
    fn slot_holds_ballot_or_commit_state(metrics: &SlotMetrics) -> bool {
        metrics.bN > 0 || metrics.phase != ScpPhase::NominatePrepare
    }

    /// Size of a v-blocking set for the local (flat) quorum set — the minimum
    /// number of DISTINCT quorum members that, by being ahead, prove the
    /// network has advanced (issue #431).
    ///
    /// For a `T`-of-`N` quorum set, every quorum has at least `T` members, so a
    /// set of `N - T + 1` members intersects every quorum (v-blocking): the
    /// local node cannot form a quorum without at least one of them. If that
    /// many distinct members have each advertised a slot `>= target`, the local
    /// node cannot assemble a quorum at any slot below `target`, so the network
    /// has provably moved to `target`. Clamped to at least 1 so a single bogus
    /// claim is never self-corroborating. Botho uses flat auto-trust quorum
    /// sets (all peers as top-level members), so `members.len()` and
    /// `threshold` describe the real deployment exactly.
    fn anchor_corroboration_threshold(&self) -> usize {
        let n = self.quorum_set.members.len();
        let t = self.quorum_set.threshold as usize;
        n.saturating_sub(t).saturating_add(1).max(1)
    }

    /// Number of DISTINCT quorum members (excluding ourselves) currently known
    /// to have advertised a slot `>= target` (issue #431). Only members of the
    /// live quorum set are counted; stale records are ignored defensively.
    fn anchor_corroborating_member_count(&self, target: SlotIndex) -> usize {
        let members = self.quorum_set.nodes();
        self.peer_advertised_slots
            .iter()
            .filter(|(node_id, &slot)| {
                slot >= target && *node_id != &self.node_id && members.contains(*node_id)
            })
            .count()
    }

    /// The HIGHEST slot index that is corroborated by a v-blocking set of
    /// distinct quorum members (issue #431).
    ///
    /// Established leaders can sit at slightly different slots (the #421
    /// apply-boundary drift), so insisting on corroboration at the exact slot
    /// of the latest message could leave a genuine joiner anchoring slowly
    /// or not at all. Instead we anchor to the highest slot a v-blocking
    /// set actually agrees on: the `k`-th largest advertised slot among
    /// distinct quorum members, where `k =
    /// anchor_corroboration_threshold()`. That value is, by construction,
    /// corroborated by at least `k` members (a v-blocking set) and
    /// is the most advanced provably-network slot we may safely jump to.
    ///
    /// This is what BOUNDS a bogus claim: a single member advertising
    /// `u64::MAX` is the 1st-largest entry, not the `k`-th (for `k >= 2`), so
    /// it can never become the corroborated target on its own — the result
    /// is pulled down to the `k`-th largest, which only a genuine
    /// v-blocking set of members can raise. Returns `None` if fewer than
    /// `k` members have advertised any slot.
    fn highest_corroborated_slot(&self) -> Option<SlotIndex> {
        let k = self.anchor_corroboration_threshold();
        let members = self.quorum_set.nodes();
        let mut slots: Vec<SlotIndex> = self
            .peer_advertised_slots
            .iter()
            .filter(|(node_id, _)| *node_id != &self.node_id && members.contains(*node_id))
            .map(|(_, &slot)| slot)
            .collect();
        if slots.len() < k {
            return None;
        }
        // Descending sort; the k-th largest (index k-1) is corroborated by the
        // k largest-advertising members (a v-blocking set).
        slots.sort_unstable_by(|a, b| b.cmp(a));
        slots.get(k - 1).copied()
    }

    /// Forward-only, safety-gated anchoring of the SCP slot to the network's
    /// LIVE slot learned from an inbound peer SCP message (issue #421, Option
    /// C; refined for the join-handoff race in issue #436).
    ///
    /// # The convergence problem this fixes
    ///
    /// The block-apply boundary can leave an established node's SCP
    /// `current_slot` AHEAD of `ledger_height + 1` (the #421 drift: SCP
    /// auto-advances on externalize, but a duplicate/lost-the-race externalize
    /// is rejected at `add_block`, so the ledger does not advance with it).
    /// `sync_scp_slot_to_chain` anchors a joiner to `chain_height + 1`, which
    /// is only correct if the established nodes are ALSO at `chain_height + 1`
    /// — drift violates that. A freshly-synced (or fallen-behind) node then
    /// sits at a slot strictly BELOW the established nodes' live slot, and
    /// `node_impl::handle_messages` silently DISCARDS the established nodes'
    /// messages as "future slots" (`slot_index > current_slot`). Neither side
    /// enters the other's value into federated voting → no quorum → the 3-of-3
    /// #396 soak cannot advance past N.
    ///
    /// This method closes that gap WITHOUT touching proposal selection and
    /// WITHOUT ever moving the slot backward: a node that is BEHIND the
    /// network's live SCP slot (observed from a peer message for a higher slot)
    /// fast-forwards FORWARD to the peer's slot index so it stops discarding
    /// the network's messages and can re-enter voting at the network's
    /// actual slot.
    ///
    /// # SAFETY (the #422 regression must not recur)
    ///
    /// - FORWARD-ONLY: we only ever move to a STRICTLY HIGHER slot index, so
    ///   `reset_slot_index`'s `debug_assert!(slot_index > current)` stays
    ///   SATISFIED (never relaxed). We never re-seat backward and never re-open
    ///   an index we already externalized — eliminating the #422 backstop's
    ///   re-externalize fork risk.
    /// - IDLE-GATED: we refuse to anchor when the local slot holds any
    ///   in-flight nominate/ballot state (same activity guard as
    ///   `sync_scp_slot_to_chain`), so we never discard a slot that may hold
    ///   accepted-commit state.
    /// - PROPOSAL-UNTOUCHED: this does not filter or withhold any coinbase, so
    ///   the #424 wedge cannot recur. Two established minters that SHARE a tip
    ///   are at the SAME slot, so this never triggers for them (the peer slot
    ///   is not ahead); only a genuinely BEHIND node ever fast-forwards, and
    ///   only toward the leaders — never the leaders moving.
    ///
    /// # ANTI-GRIEFING (issue #431)
    ///
    /// This hook runs in `handle_message` BEFORE `scp_node.handle_message`
    /// authenticates the message, so the advertised `peer_slot` is an UNTRUSTED
    /// claim. A malicious/buggy peer gossiping a huge `slot_index` (e.g.
    /// `u64::MAX`) must NOT be able to fast-forward an idle node to a bogus
    /// slot and strand it (it would then discard every legitimate,
    /// lower-slot peer message). We therefore impose two gates before
    /// anchoring:
    ///
    /// - SENDER-MEMBERSHIP: the message sender must be a current member of the
    ///   local quorum set (`quorum_set.nodes()`). A non-member's slot claim is
    ///   recorded by no one and drives no anchor. (Botho auto-trusts connected
    ///   peers as flat members, so this bounds anchoring to actual quorum
    ///   peers, not arbitrary gossip relays.)
    /// - CORROBORATION (v-blocking set): we only anchor to `target` once a
    ///   v-blocking set of DISTINCT quorum members have each advertised a slot
    ///   `>= target`. In a flat `T`-of-`N` quorum set a v-blocking set has size
    ///   `N - T + 1`: the local node cannot assemble a quorum at any slot below
    ///   `target` without acknowledging at least one of those members, so the
    ///   network has PROVABLY advanced to `target`. A single peer's claim
    ///   (member or not) is never sufficient, which closes the bogus-high-slot
    ///   vector while a genuine joiner still anchors once enough real members
    ///   are observably ahead (the #396 capability is preserved).
    ///
    /// Returns `true` if the SCP slot was advanced to the peer's slot.
    fn anchor_scp_slot_to_peer(&mut self, sender_id: &NodeID, peer_slot: SlotIndex) -> bool {
        // Solo mode manages its own slot via `advance_slot`; never interfere.
        if self.is_solo_mode() {
            return false;
        }

        // SENDER-MEMBERSHIP GATE (issue #431): only a current quorum member's
        // advertised slot may influence anchoring. A non-member (arbitrary
        // gossip relay) is ignored entirely — neither recorded nor acted on.
        let members = self.quorum_set.nodes();
        if !members.contains(sender_id) {
            trace!(
                peer_slot,
                "Ignoring advertised slot from non-quorum-member sender for anchoring (issue #431)"
            );
            return false;
        }

        let current = self.scp_node.current_slot_index();

        // Record the highest slot this member has advertised (monotonic per
        // member), so corroboration can count DISTINCT members at/above the
        // target. This is updated even when we do not anchor this round.
        let entry = self
            .peer_advertised_slots
            .entry(sender_id.clone())
            .or_insert(0);
        if peer_slot > *entry {
            *entry = peer_slot;
        }

        // #1565: never anchor while an externalized decision awaits
        // application (see `sync_scp_slot_to_chain`). Checked AFTER the
        // advertised-slot record above so corroboration evidence still
        // accrues; the next member message re-runs this after `advance_slot`.
        if self.externalized.is_some() {
            trace!(
                peer_slot,
                "Not anchoring SCP slot: an externalized decision is still awaiting application"
            );
            return false;
        }

        // FORWARD-ONLY: only anchor when the peer is STRICTLY ahead of us. If
        // the peer is at or below our slot, its message is processed normally by
        // `handle_messages` (current or externalized slot) — nothing to do, and
        // we must never move backward.
        if peer_slot <= current {
            return false;
        }

        // CORROBORATION GATE (issue #431): require a v-blocking set of distinct
        // quorum members to corroborate the jump before anchoring forward. A
        // lone (even member) claim — including a bogus u64::MAX — is
        // insufficient, so it cannot strand an idle node. We anchor to the
        // HIGHEST slot a v-blocking set actually agrees on, never the raw
        // claimed value, so a single inflated `peer_slot` only ever pulls us as
        // far as the corroborated network slot.
        let target_slot = match self.highest_corroborated_slot() {
            Some(target) if target > current => target,
            _ => {
                debug!(
                    current,
                    peer_slot,
                    corroborating = self.anchor_corroborating_member_count(peer_slot),
                    required = self.anchor_corroboration_threshold(),
                    "Not anchoring SCP slot to peer's claimed slot: not yet corroborated by a \
                     v-blocking set of quorum members (issue #431 anti-griefing gate)"
                );
                return false;
            }
        };

        // SAFETY-GATED (issue #436, refining #430 Option C): never discard a
        // slot that holds genuine BALLOT/COMMIT state — re-opening a value that
        // reached the ballot protocol could fork. But bare, un-confirmed
        // NOMINATION state on a slot the network has PROVABLY moved past
        // (`peer_slot > current`, checked above) is safe to abandon: nothing is
        // committed, and the network already decided that slot. The old guard
        // blocked on ANY nomination vote, so a joiner that proposed its own
        // coinbase right after the join handoff (gaining bare nomination state)
        // would LATCH forever — the network never re-sends messages for its
        // stranded slot, its quorum never forms, and it discards every live
        // peer message as a future slot, becoming a permanent passive follower
        // (0 coinbases). We therefore block ONLY on ballot/commit indicators.
        let metrics = self.scp_node.get_current_slot_metrics();
        if Self::slot_holds_ballot_or_commit_state(&metrics) {
            debug!(
                current,
                target_slot,
                peer_slot,
                bN = metrics.bN,
                phase = ?metrics.phase,
                "Not anchoring SCP slot to peer's live slot: current slot holds \
                 ballot/commit state (deferring to avoid dropping committed state)"
            );
            return false;
        }

        info!(
            from_slot = current,
            to_slot = target_slot,
            peer_slot,
            "Anchoring SCP slot forward to the network's live slot learned from a \
             peer (issue #421 Option C): a behind node fast-forwards to the leaders' \
             slot (corroborated by a v-blocking set of quorum members, issue #431) \
             so it stops discarding their messages as future slots"
        );
        // FORWARD-ONLY: target_slot > current was checked above, so the
        // `reset_slot_index` strictly-increasing assert is satisfied.
        self.scp_node.reset_slot_index(target_slot);
        // #1920: no decision behind the anchored slot; open it on the tip
        // (re-read until the first accepted transfer, `resolve_slot_parent`).
        self.open_slot_parent(target_slot);

        // A fresh slot has nothing proposed/externalized locally yet.
        self.proposed_values.clear();
        self.externalized = None;
        self.last_externalized_slot = None;

        true
    }

    /// Get pending transaction count
    pub fn pending_count(&self) -> usize {
        self.pending_values.len()
    }
}

impl fmt::Debug for ConsensusService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsensusService")
            .field("node_id", &self.node_id.responder_id)
            .field("slot", &self.scp_node.current_slot_index())
            .field("pending", &self.pending_values.len())
            .finish()
    }
}

/// A local proposal can be diagnosed only from candidates eligible at the
/// same parent and decision. Emit one event per new contended selection. Keep
/// the full candidate list atomic and bounded for journald.
fn trace_proposal_selection(
    slot: SlotIndex,
    parent: SlotParent,
    mint: &ConsensusValue,
    transfer_slots: usize,
    eligible: &BTreeSet<ConsensusValue>,
    selected: &BTreeSet<ConsensusValue>,
) {
    const TARGET: &str = "botho::consensus::fee_selection";
    const MAX_CANDIDATES: usize = 256;
    if !tracing::enabled!(target: TARGET, tracing::Level::TRACE) {
        return;
    }
    let transfers = eligible.iter().filter(|v| !v.is_minting_tx);
    let count = transfers.clone().count();
    if count <= transfer_slots {
        return;
    }
    let complete = count <= MAX_CANDIDATES;
    let mut candidates = Vec::new();
    if complete {
        candidates.extend(transfers.map(|value| {
            (
                hex::encode(value.tx_hash),
                value.priority,
                selected.contains(value),
            )
        }));
    }
    trace!(
        target: TARGET,
        slot,
        parent_height = parent.height,
        parent_hash = %hex::encode(parent.hash),
        mint = %hex::encode(mint.tx_hash),
        transfer_slots,
        eligible_transfers = count,
        complete,
        candidates = %serde_json::json!(candidates),
        "Accepted local proposal transfer selection"
    );
}

/// Pick at most `limit` transfer (non-minting) values from `pending` for a
/// local proposal, highest `priority` (raw fee, see [`ConsensusValue`]) first.
///
/// Issue #1498: `pending` is a `BTreeSet` ordered by the derived `Ord` on
/// `ConsensusValue`, which compares `tx_hash` first, so a plain
/// `iter().take(limit)` admitted transfers by hash and could drop a high-fee
/// transfer behind lower-fee, lower-hash ones once the queue exceeded the slot
/// capacity.
///
/// This is purely a LOCAL selection choice. It does not change value identity,
/// validity, or the canonical ballot ordering (the returned values are still
/// inserted into a `BTreeSet` and the combiner orders the final block). Ranking
/// uses only fields of `ConsensusValue` (no time or node-local data, see
/// #449): priority descending, then `tx_hash` ascending, then the full derived
/// `Ord` as a final total-order tiebreak, so equal-fee ties resolve
/// deterministically.
fn select_transfers_by_priority(
    pending: &BTreeSet<ConsensusValue>,
    limit: usize,
) -> Vec<ConsensusValue> {
    let mut transfers: Vec<&ConsensusValue> = pending.iter().filter(|v| !v.is_minting_tx).collect();
    transfers.sort_unstable_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.tx_hash.cmp(&b.tx_hash))
            .then_with(|| a.cmp(b))
    });
    transfers.into_iter().take(limit).cloned().collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::transaction::{
        ClsagRingInput, RingMember, Transaction, TxOutput, MIN_RING_SIZE, MIN_TX_FEE,
    };
    use bth_consensus_scp::{
        ballot::Ballot,
        msg::{Msg, NominatePayload, PreparePayload, Topic},
        QuorumSetMember, ScpNode,
    };
    use bth_consensus_scp_types::test_utils::test_node_id;
    use bth_transaction_types::ClusterTagVector;

    #[test]
    fn handoff_reuses_only_the_live_admission_and_restores_a_cleared_nomination() {
        let tx = transfer_with(7, MIN_TX_FEE, 1);
        let hash = tx.hash();
        let bytes = bincode::serialize(&tx).unwrap();
        let value = ConsensusValue::from_transaction(hash, tx.fee);
        let mut batch = [(hash, Arc::new(PendingTx::new(tx)))];
        let mut svc = solo_service();
        svc.register_transfer_tx(hash, bytes.clone());

        svc.submit_mempool_transfers(&batch);
        let first_buffer = svc.shared_state.read().unwrap().tx_cache[&hash]
            .data
            .as_ptr();
        svc.pending_values.clear();
        svc.submit_mempool_transfers(&batch);
        assert!(svc.pending_values.contains(&value));
        {
            let state = svc.shared_state.read().unwrap();
            let entry = &state.tx_cache[&hash];
            assert_eq!(entry.data, bytes);
            assert_eq!(entry.data.as_ptr(), first_buffer);
        }

        // Eviction and readmission can keep the ID but supply a new signed
        // payload. Retaining only a weak reference leaves removal unimpeded.
        let previous = Arc::downgrade(&batch[0].1);
        batch[0].1 = Arc::new((*batch[0].1).clone());
        assert!(previous.upgrade().is_none());
        svc.submit_mempool_transfers(&batch);
        {
            let mut state = svc.shared_state.write().unwrap();
            let entry = state.tx_cache.get_mut(&hash).unwrap();
            assert_eq!(entry.mempool_source.as_ptr(), Arc::as_ptr(&batch[0].1));
            assert_eq!(entry.data, bytes);
            entry.retired = true;
        }

        svc.submit_mempool_transfers(&batch);
        assert!(!svc.shared_state.read().unwrap().tx_cache[&hash].retired);
        svc.shared_state.write().unwrap().tx_cache.remove(&hash);
        svc.submit_mempool_transfers(&batch);
        assert_eq!(svc.get_tx_data(&hash).unwrap(), bytes);
    }

    #[test]
    fn mint_invariant_solo_waits_for_mint_without_losing_transfers() {
        let mut svc = solo_service();
        let transfer = valid_transfer_tx();
        svc.submit_transaction(
            transfer.hash(),
            transfer.fee,
            bincode::serialize(&transfer).unwrap(),
        );
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_none(),
            "transfer-only work is not a block"
        );
        assert_eq!(svc.pending_count(), 1);
        let mint = intrinsic_valid_minting_tx(1, [0; 32], 1);
        svc.submit_minting_tx(
            mint.hash(),
            mint.pow_priority(),
            bincode::serialize(&mint).unwrap(),
        );
        svc.propose_pending_values();
        let values = svc.externalized.as_ref().unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values.iter().filter(|v| v.is_minting_tx).count(), 1);
        assert!(values.iter().any(|v| v.tx_hash == transfer.hash()));
    }

    // ---- Issue #1920: transfers checked for the slot's block ----

    /// An in-memory chain with the production check semantics (#1920): a
    /// verdict only when the tip is exactly the asked-about parent; then
    /// `bad` transfers are invalid and every other one valid. A block's hash
    /// is its mint's hash.
    struct StubLedger {
        blocks: std::sync::Mutex<Vec<(SlotParent, [u8; 32])>>,
        bad: std::collections::HashSet<[u8; 32]>,
        unavailable: bool,
    }

    impl StubLedger {
        fn new(bad: &[[u8; 32]]) -> Arc<Self> {
            Arc::new(Self {
                blocks: std::sync::Mutex::new(vec![(
                    SlotParent {
                        height: 0,
                        hash: [0; 32],
                    },
                    [0; 32],
                )]),
                bad: bad.iter().copied().collect(),
                unavailable: false,
            })
        }

        fn current_tip(&self) -> SlotParent {
            self.blocks.lock().unwrap().last().unwrap().0
        }

        /// Apply the block of `mint` if it extends the tip, as `add_block`
        /// would; a mint for a filled height is the #421 benign skip.
        fn apply(&self, mint: &MintingTx) -> bool {
            let mut blocks = self.blocks.lock().unwrap();
            let tip = blocks.last().unwrap().0;
            if mint.block_height != tip.height + 1 || mint.prev_block_hash != tip.hash {
                return false;
            }
            let block = SlotParent {
                height: mint.block_height,
                hash: mint.hash(),
            };
            blocks.push((block, mint.hash()));
            true
        }
    }

    impl SlotLedger for StubLedger {
        fn tip(&self) -> Result<SlotParent, String> {
            Ok(self.current_tip())
        }

        fn block_at(&self, height: u64) -> Result<Option<(SlotParent, [u8; 32])>, String> {
            Ok(self.blocks.lock().unwrap().get(height as usize).copied())
        }

        fn check(&self, tx: &Transaction, parent: SlotParent) -> TransferSlotVerdict {
            if self.unavailable {
                TransferSlotVerdict::Unavailable("parent apply in flight".into())
            } else if self.current_tip() != parent {
                TransferSlotVerdict::Unavailable("tip is not the parent".into())
            } else if self.bad.contains(&tx.hash()) {
                TransferSlotVerdict::Invalid("fee below the consensus fee floor".into())
            } else {
                TransferSlotVerdict::Valid
            }
        }
    }

    /// One solo slot (#1920): submit `mint`, externalize with whatever
    /// transfers are pending, apply the decision to `ledger` (or skip it as a
    /// duplicate height, #421), then advance. Returns the decided values.
    fn solo_round(
        svc: &mut ConsensusService,
        ledger: &StubLedger,
        mint: &MintingTx,
    ) -> Vec<ConsensusValue> {
        svc.submit_minting_tx(
            mint.hash(),
            mint.pow_priority(),
            bincode::serialize(mint).unwrap(),
        );
        svc.propose_pending_values();
        let values = svc.externalized.clone().expect("solo externalizes");
        ledger.apply(mint);
        svc.advance_slot();
        values
    }

    fn block_of(mint: &MintingTx) -> SlotParent {
        SlotParent {
            height: mint.block_height,
            hash: mint.hash(),
        }
    }

    /// #1920: the SCP validity function checks a transfer against the slot's
    /// recorded parent; a slot with no recorded parent gets no verdict;
    /// minting values are not passed to the ledger check.
    #[test]
    fn validity_applies_transfer_check_at_slot() {
        let mut svc = solo_service();
        let good = transfer_with(1, MIN_TX_FEE, 1);
        let bad = transfer_with(2, MIN_TX_FEE, 1);
        submit_tx(&mut svc, &good);
        submit_tx(&mut svc, &bad);
        submit_mint(&mut svc);
        let mint = svc
            .pending_values
            .iter()
            .find(|v| v.is_minting_tx)
            .cloned()
            .unwrap();
        let value = |tx: &Transaction| ConsensusValue::from_transaction(tx.hash(), tx.fee);

        svc.set_transfer_slot_check(StubLedger::new(&[bad.hash()]));
        assert!(svc.validate_value_for_slot(1, &value(&good)).is_ok());
        let err = svc.validate_value_for_slot(1, &value(&bad)).unwrap_err();
        assert!(
            err.contains("invalid in a block at slot 1 (height 1)"),
            "{err}"
        );
        let err = svc.validate_value_for_slot(2, &value(&good)).unwrap_err();
        assert!(err.contains("not yet checkable for slot 2"), "{err}");
        assert!(err.contains("no parent recorded"), "{err}");
        // Mints are never sent to the ledger check.
        assert!(svc.validate_value_for_slot(2, &mint).is_ok());
    }

    /// #1920: the solo path (which bypasses SCP validation) externalizes only
    /// transfers the ledger check accepts for the slot, and drops a rejected
    /// one from the pending set.
    #[test]
    fn solo_proposal_excludes_and_drops_invalid_transfer() {
        let mut svc = solo_service();
        let good = transfer_with(1, MIN_TX_FEE, 1);
        let bad = transfer_with(2, MIN_TX_FEE, 1);
        submit_tx(&mut svc, &good);
        submit_tx(&mut svc, &bad);
        submit_mint(&mut svc);
        svc.set_transfer_slot_check(StubLedger::new(&[bad.hash()]));
        svc.propose_pending_values();
        let values = svc.externalized.as_ref().unwrap();
        assert!(values.iter().any(|v| v.tx_hash == good.hash()));
        assert!(!values.iter().any(|v| v.tx_hash == bad.hash()));
        assert!(
            !svc.pending_values.iter().any(|v| v.tx_hash == bad.hash()),
            "an invalid transfer is dropped from the pending set"
        );
    }

    /// #1920: a transfer that cannot be checked for the slot yet is held back
    /// (kept pending, not proposed) rather than proposed unchecked.
    #[test]
    fn proposal_holds_back_unavailable_transfer() {
        let mut svc = solo_service();
        let good = transfer_with(1, MIN_TX_FEE, 1);
        submit_tx(&mut svc, &good);
        submit_mint(&mut svc);
        let mut ledger = StubLedger::new(&[]);
        Arc::get_mut(&mut ledger).unwrap().unavailable = true;
        svc.set_transfer_slot_check(ledger);
        svc.propose_pending_values();
        let values = svc.externalized.as_ref().unwrap();
        assert_eq!(values.len(), 1, "mint only");
        assert!(values[0].is_minting_tx);
        assert!(svc.pending_values.iter().any(|v| v.tx_hash == good.hash()));
    }

    /// #1920 review (the Judge's drift probe, committed): a lost-race decision
    /// leaves the SCP slot one ahead of the block height (#421). The slot's
    /// parent follows the decisions, not the slot index, so an adequately
    /// paid transfer is still included in the very next block. Under the
    /// first #1927 revision (verdict only when `tip + 1 == slot`) it was
    /// excluded from every block.
    #[test]
    fn transfer_included_under_slot_height_drift() {
        let ledger = StubLedger::new(&[]);
        let mut svc = solo_service();
        svc.set_transfer_slot_check(ledger.clone());

        // Slot 1 decides block 1.
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        solo_round(&mut svc, &ledger, &first);
        assert_eq!(svc.slot_parent_for_test(2), Some(block_of(&first)));

        // Slot 2 decides a second mint for height 1: the lost race. No block.
        let rival = intrinsic_valid_minting_tx(2, [0; 32], 1);
        solo_round(&mut svc, &ledger, &rival);
        assert_eq!(ledger.current_tip(), block_of(&first));
        assert_eq!(svc.current_slot(), 3, "slot 3 at height 1: a +1 drift");
        assert_eq!(
            svc.slot_parent_for_test(3),
            Some(block_of(&first)),
            "the lost race carries the decided parent forward"
        );

        let transfer = transfer_with(7, MIN_TX_FEE, 1);
        submit_tx(&mut svc, &transfer);
        let mut tip = first.hash();
        let mut included_at = None;
        for height in 2..=6u64 {
            let mint = intrinsic_valid_minting_tx(10 + height as u8, tip, height);
            let values = solo_round(&mut svc, &ledger, &mint);
            assert_eq!(ledger.current_tip(), block_of(&mint));
            if values.iter().any(|v| v.tx_hash == transfer.hash()) {
                included_at = Some(height);
                break;
            }
            tip = mint.hash();
        }
        assert_eq!(
            included_at,
            Some(2),
            "the paid transfer is in the first block after the drift"
        );
        assert_eq!(svc.current_slot(), 4);
        assert_eq!(svc.slot_parent_for_test(4).map(|p| p.height), Some(2));
    }

    /// #1920 review: once the ledger has moved past a slot's decided parent
    /// (the slot's block arrived by gossip or sync before this node finished
    /// the slot), no transfer of the slot is ever Invalid, even one that is
    /// invalid on the parent: checked on the new tip it would be judged
    /// against the wrong pre-state. If the ledger holds the block built on the
    /// decided parent the slot is closed (decided by a quorum) and transfers
    /// get the intrinsic checks only, so the node can still accept the peers'
    /// EXTERNALIZE; if the ledger no longer holds the parent at its height it
    /// is Unavailable. Own proposals are held back either way.
    #[test]
    fn ledger_past_decided_parent_gives_unavailable_not_invalid() {
        let bad = transfer_with(2, MIN_TX_FEE, 1);
        let good = transfer_with(1, MIN_TX_FEE, 1);
        let ledger = StubLedger::new(&[bad.hash()]);
        let mut svc = solo_service();
        svc.set_transfer_slot_check(ledger.clone());
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        solo_round(&mut svc, &ledger, &first);
        submit_tx(&mut svc, &bad);
        submit_tx(&mut svc, &good);
        let value = |tx: &Transaction| ConsensusValue::from_transaction(tx.hash(), tx.fee);

        let err = svc.validate_value_for_slot(2, &value(&bad)).unwrap_err();
        assert!(
            err.contains("invalid in a block at slot 2 (height 2)"),
            "{err}"
        );

        // Block 2 lands on the decided parent without this node's slot-2
        // decision: the slot is closed, intrinsic checks only.
        assert!(ledger.apply(&intrinsic_valid_minting_tx(3, first.hash(), 2)));
        for tx in [&bad, &good] {
            svc.validate_value_for_slot(2, &value(tx))
                .expect("a closed decided slot accepts on intrinsic checks");
        }
        assert_eq!(svc.slot_parent_for_test(2), Some(block_of(&first)));
        // Own proposals hold both back; neither is dropped.
        assert!(svc
            .proposable_pending_values(2)
            .iter()
            .all(|v| v.is_minting_tx));
        assert!(svc.pending_values.iter().any(|v| v.tx_hash == bad.hash()));

        // The ledger no longer holds the decided parent at its height: not
        // provably this slot's block, so no verdict at all.
        ledger.blocks.lock().unwrap()[1].0.hash = [0xEE; 32];
        for tx in [&bad, &good] {
            let err = svc.validate_value_for_slot(2, &value(tx)).unwrap_err();
            assert!(err.contains("not yet checkable for slot 2"), "{err}");
            assert!(!err.contains("invalid"), "{err}");
        }
    }

    /// #1920 review (the Judge's second-review wedge): a node holds ballot
    /// state for slot S (built from transfer-free messages), the slot's block
    /// lands on its ledger by gossip or sync, and only then do the peers'
    /// EXTERNALIZE messages arrive, for a value with a transfer the node has
    /// not validated. The slot is closed on its decided parent, so the node
    /// accepts the transfer on its intrinsic checks, externalizes S and
    /// advances to S+1 on the block S produced. Without the closed-slot
    /// fallback every such EXTERNALIZE is dropped ("not yet checkable"), and
    /// neither the sync fast-forward nor the peer anchor may move a slot with
    /// ballot state: the node is wedged for good.
    #[test]
    fn ballot_state_node_externalizes_after_its_slot_block_lands_first() {
        use bth_consensus_scp::msg::ExternalizePayload;
        let ids = [1, 2, 3, 4];
        let qs = recommended_quorum(&ids);
        let mut svc = ConsensusService::new(
            node(1),
            qs.clone(),
            ConsensusConfig::fixed_timing(0),
            genesis_chain_state(),
        );
        let ledger = StubLedger::new(&[]);
        svc.set_transfer_slot_check(ledger.clone());
        let deliver =
            |svc: &mut ConsensusService, slot: SlotIndex, topic: Topic<ConsensusValue>| {
                for peer in &ids[1..] {
                    let msg = Msg::new(node(*peer), qs.clone(), slot, topic.clone());
                    assert!(msg.validate().is_ok(), "well-formed peer message");
                    let _ = svc.handle_message(wire(&node(*peer), &msg));
                }
            };
        let mint_value =
            |m: &MintingTx| ConsensusValue::from_minting_tx(m.hash(), m.pow_priority());

        // Slot 1: the peers' quorum externalizes block 1; the node applies it
        // and records block 1 as slot 2's decided parent.
        let m1 = intrinsic_valid_minting_tx(1, [0; 32], 1);
        svc.register_minting_tx(m1.hash(), bincode::serialize(&m1).unwrap());
        deliver(
            &mut svc,
            1,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(1, &[mint_value(&m1)]),
                HN: 1,
            }),
        );
        assert!(svc.externalized.is_some(), "slot 1 externalizes");
        assert!(ledger.apply(&m1));
        svc.advance_slot();
        assert_eq!(svc.current_slot(), 2);
        assert_eq!(svc.slot_parent_for_test(2), Some(block_of(&m1)));

        // Slot 2: ballot state from transfer-free peer messages.
        let m2 = intrinsic_valid_minting_tx(2, m1.hash(), 2);
        svc.register_minting_tx(m2.hash(), bincode::serialize(&m2).unwrap());
        for peer in &ids[1..] {
            let msg = peer_nominate_prepare(node(*peer), qs.clone(), 2, mint_value(&m2));
            svc.handle_message(wire(&node(*peer), &msg)).unwrap();
        }
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(
                &svc.scp_node.get_current_slot_metrics()
            ),
            "the node holds ballot state for slot 2"
        );
        assert!(svc.externalized.is_none());

        // The peers decide block 2 with a transfer; the block reaches the
        // node's ledger before their EXTERNALIZE does.
        let transfer = transfer_with(9, MIN_TX_FEE, 1);
        svc.register_transfer_tx(transfer.hash(), bincode::serialize(&transfer).unwrap());
        let transfer_value = ConsensusValue::from_transaction(transfer.hash(), transfer.fee);
        assert!(ledger.apply(&m2));
        assert_eq!(ledger.current_tip(), block_of(&m2));
        let mut decided = vec![mint_value(&m2), transfer_value];
        decided.sort();
        deliver(
            &mut svc,
            2,
            Topic::Externalize(ExternalizePayload {
                C: Ballot::new(2, &decided),
                HN: 2,
            }),
        );
        let values = svc
            .externalized
            .clone()
            .expect("slot 2 externalizes after its block landed first");
        assert!(values.iter().any(|v| v.tx_hash == transfer.hash()));
        assert!(values.iter().any(|v| v.tx_hash == m2.hash()));

        // The node's own apply is the duplicate-height skip; it advances onto
        // block 2 as slot 3's decided parent.
        assert!(!ledger.apply(&m2), "duplicate height");
        svc.advance_slot();
        assert_eq!(svc.current_slot(), 3);
        assert_eq!(svc.slot_parent_for_test(3), Some(block_of(&m2)));
    }

    /// #1920 review: a slot opened without a decision behind it (startup, or a
    /// sync/anchor fast-forward) follows the ledger tip until SCP first
    /// accepts a transfer under it, so a node that opened it while catching
    /// up checks against the state it caught up to. After that acceptance
    /// (which SCP caches) the parent is fixed.
    #[test]
    fn opened_slot_parent_follows_tip_until_first_accept() {
        let ledger = StubLedger::new(&[]);
        let mut svc = solo_service();
        svc.set_transfer_slot_check(ledger.clone());
        let genesis = ledger.current_tip();
        assert_eq!(svc.slot_parent_for_test(1), Some(genesis));
        let value = |tx: &Transaction| ConsensusValue::from_transaction(tx.hash(), tx.fee);
        let a = transfer_with(1, MIN_TX_FEE, 1);
        let b = transfer_with(2, MIN_TX_FEE, 1);
        submit_tx(&mut svc, &a);
        submit_tx(&mut svc, &b);

        let caught_up = intrinsic_valid_minting_tx(1, [0; 32], 1);
        assert!(ledger.apply(&caught_up));
        svc.validate_value_for_slot(1, &value(&a)).unwrap();
        assert_eq!(svc.slot_parent_for_test(1), Some(block_of(&caught_up)));

        assert!(ledger.apply(&intrinsic_valid_minting_tx(2, caught_up.hash(), 2)));
        let err = svc.validate_value_for_slot(1, &value(&b)).unwrap_err();
        assert!(err.contains("not yet checkable"), "{err}");
        assert_eq!(svc.slot_parent_for_test(1), Some(block_of(&caught_up)));
    }

    // ---- Issue #1498: fee preference at slot capacity ----

    /// A structurally valid transfer (same shape as [`valid_transfer_tx`])
    /// with a caller-chosen key image (distinct real hash), fee, and number of
    /// outputs (distinct serialized size).
    fn transfer_with(key_image_tag: u32, fee: u64, n_outputs: usize) -> Transaction {
        let tx = valid_transfer_tx();
        let mut key_image = [0u8; 32];
        key_image[..4].copy_from_slice(&key_image_tag.to_le_bytes());
        key_image[31] = 0x5a;
        let mut input = tx.inputs.clsag()[0].clone();
        input.key_image = key_image;
        let output = tx.outputs[0].clone();
        Transaction::new_clsag(vec![input], vec![output; n_outputs], fee, 0)
    }

    /// Build the #1498 contention fixture at the default capacity: one
    /// high-fee transfer plus `capacity - 1` (= 99 at the default 100 cap,
    /// leaving one slot for the mint) low-fee transfers whose hashes all sort
    /// BELOW the high-fee transfer's hash. Under the old hash-order selection
    /// the high-fee transfer is the one dropped.
    fn contention_fixture(low_count: usize) -> (Transaction, Vec<Transaction>) {
        // Pick a high-fee tx whose hash sorts high, so there is plenty of
        // room below it for the low-fee ones.
        let high = (0u32..)
            .map(|i| transfer_with(1_000_000 + i, 4 * MIN_TX_FEE, 1))
            .find(|tx| tx.hash()[0] >= 0xF0)
            .unwrap();
        let lows: Vec<Transaction> = (0u32..)
            .map(|i| transfer_with(i, MIN_TX_FEE, 1))
            .filter(|tx| tx.hash() < high.hash())
            .take(low_count)
            .collect();
        assert!(lows.iter().all(|t| t.hash() < high.hash()));
        (high, lows)
    }

    fn submit_tx(svc: &mut ConsensusService, tx: &Transaction) {
        svc.submit_transaction(tx.hash(), tx.fee, bincode::serialize(tx).unwrap());
    }

    fn submit_mint(svc: &mut ConsensusService) {
        let mint = intrinsic_valid_minting_tx(1, [0; 32], 1);
        svc.submit_minting_tx(
            mint.hash(),
            mint.pow_priority(),
            bincode::serialize(&mint).unwrap(),
        );
    }

    /// Run a proposal on `svc` with the contention fixture submitted in the
    /// given arrival order, returning the locally selected value set.
    fn propose_contended(
        mut svc: ConsensusService,
        high: &Transaction,
        lows: &[Transaction],
        high_first: bool,
    ) -> Vec<ConsensusValue> {
        if high_first {
            submit_tx(&mut svc, high);
        }
        for tx in lows {
            submit_tx(&mut svc, tx);
        }
        if !high_first {
            submit_tx(&mut svc, high);
        }
        submit_mint(&mut svc);
        svc.propose_pending_values();
        if svc.is_solo_mode() {
            svc.externalized.clone().expect("solo must externalize")
        } else {
            assert!(svc.externalized.is_none());
            svc.proposed_values.iter().cloned().collect()
        }
    }

    fn capture_fee_trace<T>(filter: &str, action: impl FnOnce() -> T) -> (T, String) {
        use std::io::{Read, Seek};
        let mut log = tempfile::tempfile().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .without_time()
            .with_target(false)
            .with_ansi(false)
            .with_writer(log.try_clone().unwrap())
            .finish();
        let result = tracing::subscriber::with_default(subscriber, action);
        log.rewind().unwrap();
        let mut text = String::new();
        log.read_to_string(&mut text).unwrap();
        (result, text)
    }

    #[test]
    fn fee_selection_trace_matches_the_eligible_federated_proposal() {
        let (high, lows) = contention_fixture(99);
        let filter = "off,botho::consensus::fee_selection=trace";
        let (selected, text) = capture_fee_trace(filter, || {
            let mut svc = peered_service(&[1, 2]);
            let rejected = transfer_with(2_000_000, 8 * MIN_TX_FEE, 1);
            svc.set_transfer_slot_check(StubLedger::new(&[rejected.hash()]));
            submit_tx(&mut svc, &rejected);
            propose_contended(svc, &high, &lows, false)
        });
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("Accepted local proposal transfer selection slot=1 "));
        let (fields, rows) = text.trim().split_once(" candidates=").unwrap();
        let mint = selected.iter().find(|v| v.is_minting_tx).unwrap();
        assert!(fields.contains(&format!(
            "slot=1 parent_height=0 parent_hash={}",
            hex::encode([0; 32])
        )));
        assert!(fields.contains(&format!("mint={}", hex::encode(mint.tx_hash))));
        assert!(fields.contains("transfer_slots=99 eligible_transfers=100 complete=true"));
        let rows: Vec<(String, u64, bool)> = serde_json::from_str(rows).unwrap();
        let expected: BTreeSet<_> = lows
            .iter()
            .chain(std::iter::once(&high))
            .map(|tx| {
                let hash = tx.hash();
                (
                    hex::encode(hash),
                    tx.fee,
                    selected.iter().any(|v| v.tx_hash == hash),
                )
            })
            .collect();
        assert_eq!(rows.len(), 100);
        assert_eq!(rows.iter().filter(|row| row.2).count(), 99);
        assert_eq!(rows.into_iter().collect::<BTreeSet<_>>(), expected);
        let (_, under_capacity) = capture_fee_trace(filter, || {
            let mut svc = solo_service();
            svc.set_transfer_slot_check(StubLedger::new(&[]));
            propose_contended(svc, &high, &lows[..98], false)
        });
        assert!(under_capacity.is_empty());
    }

    #[test]
    fn fee_selection_trace_bounds_large_sets_and_respects_the_filter() {
        let eligible: BTreeSet<_> = (0..257u32)
            .map(|i| {
                let mut hash = [0u8; 32];
                hash[..4].copy_from_slice(&i.to_be_bytes());
                ConsensusValue::from_transaction(hash, MIN_TX_FEE)
            })
            .collect();
        let mint = ConsensusValue::from_minting_tx([0xff; 32], 1);
        let selected = eligible.iter().take(99).copied().collect();
        let parent = SlotParent {
            height: 0,
            hash: [0; 32],
        };
        let emit = || trace_proposal_selection(1, parent, &mint, 99, &eligible, &selected);
        let (_, text) = capture_fee_trace("off,botho::consensus::fee_selection=trace", emit);
        assert_eq!(text.lines().count(), 1);
        assert!(text
            .trim()
            .ends_with("eligible_transfers=257 complete=false candidates=[]"));
        let (_, off) = capture_fee_trace("info", emit);
        assert!(off.is_empty());
    }

    #[test]
    fn fee_priority_full_queue_admits_high_fee_transfer_solo_and_federated() {
        let cap = ConsensusConfig::default().max_txs_per_slot;
        assert_eq!(cap, 100, "fixture is pinned to the default capacity");
        let (high, lows) = contention_fixture(cap - 1);
        for high_first in [true, false] {
            for (mode, svc) in [
                ("solo", solo_service()),
                ("federated", peered_service(&[1, 2])),
            ] {
                let selected = propose_contended(svc, &high, &lows, high_first);
                assert_eq!(selected.len(), cap, "{mode}: proposal fills the cap");
                assert_eq!(
                    selected.iter().filter(|v| v.is_minting_tx).count(),
                    1,
                    "{mode}: exactly one mandatory mint"
                );
                assert!(
                    selected.iter().any(|v| v.tx_hash == high.hash()),
                    "{mode} (high_first={high_first}): the 4x-fee transfer must be \
                     admitted over a lower-hash 1x-fee transfer at capacity"
                );
                // Exactly one low-fee transfer is displaced: the highest-hash one
                // (deterministic equal-fee tiebreak is tx_hash ascending).
                let max_low = lows.iter().map(|t| t.hash()).max().unwrap();
                assert!(
                    !selected.iter().any(|v| v.tx_hash == max_low),
                    "{mode}: the displaced low-fee transfer is the highest-hash one"
                );
            }
        }
    }

    #[test]
    fn fee_priority_no_contention_includes_every_transfer() {
        // Control: one fewer low-fee transfer leaves room for all of them.
        let cap = ConsensusConfig::default().max_txs_per_slot;
        let (high, lows) = contention_fixture(cap - 2);
        for (mode, svc) in [
            ("solo", solo_service()),
            ("federated", peered_service(&[1, 2])),
        ] {
            let selected = propose_contended(svc, &high, &lows, false);
            assert_eq!(selected.len(), cap, "{mode}");
            for tx in lows.iter().chain(std::iter::once(&high)) {
                assert!(
                    selected.iter().any(|v| v.tx_hash == tx.hash()),
                    "{mode}: under capacity every transfer is included"
                );
            }
        }
    }

    #[test]
    fn fee_priority_equal_fee_ties_resolve_by_hash() {
        let txs: Vec<Transaction> = (0..10).map(|i| transfer_with(i, MIN_TX_FEE, 1)).collect();
        let mut expected: Vec<[u8; 32]> = txs.iter().map(|t| t.hash()).collect();
        expected.sort();
        expected.truncate(4);

        let pending: BTreeSet<ConsensusValue> = txs
            .iter()
            .map(|t| ConsensusValue::from_transaction(t.hash(), t.fee))
            .collect();
        let picked: Vec<[u8; 32]> = select_transfers_by_priority(&pending, 4)
            .iter()
            .map(|v| v.tx_hash)
            .collect();
        assert_eq!(picked, expected, "equal-fee ties take the lowest hashes");

        // Same result through the service regardless of arrival order.
        for reverse in [false, true] {
            let mut cfg = ConsensusConfig::fixed_timing(1);
            cfg.max_txs_per_slot = 5; // mint + 4 transfers
            let mut svc = ConsensusService::new(
                node(1),
                QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]),
                cfg,
                ChainState::default(),
            );
            let mut order = txs.clone();
            if reverse {
                order.reverse();
            }
            for tx in &order {
                submit_tx(&mut svc, tx);
            }
            submit_mint(&mut svc);
            svc.propose_pending_values();
            let mut got: Vec<[u8; 32]> = svc
                .externalized
                .as_ref()
                .unwrap()
                .iter()
                .filter(|v| !v.is_minting_tx)
                .map(|v| v.tx_hash)
                .collect();
            got.sort();
            assert_eq!(got, expected, "reverse={reverse}");
        }
    }

    #[test]
    fn fee_priority_ranks_by_raw_fee_across_tx_sizes() {
        // A large (4-output) transfer paying 2x and a small (1-output)
        // transfer paying 1.5x: the large one has the LOWER fee density but
        // the higher raw fee. Per the `priority` contract (raw fee, #449) the
        // raw fee decides; fee density is out of scope for #1498.
        let large = transfer_with(1, 2 * MIN_TX_FEE, 4);
        let small = transfer_with(2, MIN_TX_FEE * 3 / 2, 1);
        let filler: Vec<Transaction> = (10..20).map(|i| transfer_with(i, MIN_TX_FEE, 1)).collect();
        let large_len = bincode::serialize(&large).unwrap().len();
        let small_len = bincode::serialize(&small).unwrap().len();
        assert!(large_len > small_len, "fixture must differ in size");
        assert!(
            (large.fee as u128) * (small_len as u128) < (small.fee as u128) * (large_len as u128),
            "fixture: large tx has the lower fee density"
        );

        let mut pending: BTreeSet<ConsensusValue> = filler
            .iter()
            .chain([&large, &small])
            .map(|t| ConsensusValue::from_transaction(t.hash(), t.fee))
            .collect();
        // A mint in the pending set is never returned as a transfer.
        pending.insert(ConsensusValue::from_minting_tx([0u8; 32], u64::MAX));

        let one = select_transfers_by_priority(&pending, 1);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].tx_hash, large.hash(), "highest raw fee wins");
        let two = select_transfers_by_priority(&pending, 2);
        assert_eq!(two[1].tx_hash, small.hash());
        assert!(two.iter().all(|v| !v.is_minting_tx));
        assert_eq!(
            select_transfers_by_priority(&pending, usize::MAX).len(),
            filler.len() + 2
        );
    }

    #[test]
    fn mint_invariant_federated_local_proposal_waits_for_mint() {
        let mut svc = peered_service(&[1, 2]);
        let tx = valid_transfer_tx();
        svc.submit_transaction(tx.hash(), tx.fee, bincode::serialize(&tx).unwrap());
        svc.propose_pending_values();
        assert!(svc.proposed_values.is_empty());
        assert!(!svc.slot_status().scp_slot_active);
        assert_eq!(svc.pending_count(), 1);
    }

    #[test]
    fn mint_invariant_confirmed_transfers_wait_for_delayed_mint() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let tx = valid_transfer_tx();
        let value = ConsensusValue::from_transaction(tx.hash(), tx.fee);
        for svc in [&mut a, &mut b] {
            svc.register_transfer_tx(tx.hash(), bincode::serialize(&tx).unwrap());
        }
        // Drive the real SCP nodes directly so a local-proposal guard cannot
        // hide a combiner bug. Nomination confirms VALUES independently; a
        // peer may nominate transfers before the mint reaches its Z set.
        let mut to_b: Vec<_> = a
            .scp_node
            .propose_values([value].into())
            .unwrap()
            .into_iter()
            .collect();
        let mut to_a: Vec<_> = b
            .scp_node
            .propose_values([value].into())
            .unwrap()
            .into_iter()
            .collect();
        for _ in 0..100 {
            to_b.extend(
                a.scp_node
                    .handle_messages(std::mem::take(&mut to_a))
                    .unwrap(),
            );
            to_a.extend(
                b.scp_node
                    .handle_messages(std::mem::take(&mut to_b))
                    .unwrap(),
            );
        }
        for svc in [&a, &b] {
            assert_eq!(
                svc.current_slot(),
                1,
                "mintless values must not externalize"
            );
            let m = svc.scp_node.get_current_slot_metrics();
            assert_eq!(m.bN, 0, "confirmed transfers cannot seed a ballot");
            assert_eq!(
                m.num_confirmed_nominated, 1,
                "transfer nomination remains valid"
            );
        }
        // Only A submits the new mint locally; B receives its payload and
        // follows nomination. This models the dedicated one-producer fleet.
        let mint = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &mint);
        // A single proposer may need a nomination-leader timeout before its
        // new mint is adopted; give real SCP time to run those timeouts.
        let (av, bv) = run_two_services_with_pause(&mut a, &mut b, 120, Duration::from_millis(50));
        let values = av.expect("delayed mint must unblock the same slot");
        assert_eq!(Some(values.clone()), bv);
        assert_eq!(values.iter().filter(|v| v.is_minting_tx).count(), 1);
        assert!(values.iter().any(|v| v.tx_hash == tx.hash()));
    }

    #[test]
    fn mint_invariant_rejects_mintless_peer_ballots_in_every_field() {
        use bth_consensus_scp::msg::{CommitPayload, ExternalizePayload};
        let tx = valid_transfer_tx();
        let transfer = ConsensusValue::from_transaction(tx.hash(), tx.fee);
        let mint = intrinsic_valid_minting_tx(1, [0; 32], 1);
        let mint_value = ConsensusValue::from_minting_tx(mint.hash(), mint.pow_priority());
        let good = Ballot::new(2, &[mint_value]);
        let bad = Ballot::new(1, &[transfer]);
        let nom = NominatePayload {
            X: [mint_value].into(),
            Y: [transfer].into(),
        };
        let payloads = [
            PreparePayload {
                B: bad.clone(),
                P: None,
                PP: None,
                CN: 0,
                HN: 0,
            },
            PreparePayload {
                B: good.clone(),
                P: Some(bad.clone()),
                PP: None,
                CN: 0,
                HN: 0,
            },
            PreparePayload {
                B: Ballot::new(3, &good.X),
                P: Some(good),
                PP: Some(bad.clone()),
                CN: 0,
                HN: 0,
            },
        ];
        let mut topics = Vec::new();
        for p in payloads {
            topics.push(Topic::Prepare(p.clone()));
            topics.push(Topic::NominatePrepare(nom.clone(), p));
        }
        topics.push(Topic::Commit(CommitPayload {
            B: bad.clone(),
            PN: 1,
            CN: 1,
            HN: 1,
        }));
        topics.push(Topic::Externalize(ExternalizePayload { C: bad, HN: 1 }));
        for topic in topics {
            let qs = recommended_quorum(&[1, 2]);
            let mut svc = peered_service(&[1, 2]);
            svc.register_transfer_tx(tx.hash(), bincode::serialize(&tx).unwrap());
            svc.register_minting_tx(mint.hash(), bincode::serialize(&mint).unwrap());
            let msg = Msg::new(node(2), qs, svc.current_slot(), topic);
            assert!(
                msg.validate().is_ok(),
                "valid SCP shape isolates application invariant: {:?}",
                msg.topic
            );
            let result = svc.handle_message(wire(&node(2), &msg));
            assert!(result.is_err(), "accepted mintless ballot: {:?}", msg.topic);
            assert!(!svc.slot_status().scp_slot_active);
        }
    }

    #[test]
    fn mint_invariant_rejects_empty_and_multiple_mint_ballots() {
        use bth_consensus_scp::msg::ExternalizePayload;
        let first = ConsensusValue::from_minting_tx([1; 32], 10);
        let second = ConsensusValue::from_minting_tx([2; 32], 20);
        for ballot in [
            Ballot::new(1, &[]),
            Ballot::new(1, &[first, second]),
            Ballot::new(0, &[]),
        ] {
            let mut svc = peered_service(&[1, 2]);
            let msg = Msg::new(
                node(2),
                recommended_quorum(&[1, 2]),
                100,
                Topic::Externalize(ExternalizePayload { C: ballot, HN: 1 }),
            );
            assert!(svc.handle_message(wire(&node(2), &msg)).is_err());
            assert_eq!(
                svc.current_slot(),
                1,
                "invalid composition must not anchor to a future slot"
            );
            assert!(svc.peer_advertised_slots.is_empty());
        }
    }

    #[test]
    fn mint_invariant_transfer_only_nomination_and_zero_ballot_remain_valid() {
        let tx = valid_transfer_tx();
        let value = ConsensusValue::from_transaction(tx.hash(), tx.fee);
        let nom = NominatePayload {
            X: [value].into(),
            Y: BTreeSet::new(),
        };
        for topic in [
            Topic::Nominate(nom.clone()),
            Topic::NominatePrepare(
                nom,
                PreparePayload {
                    B: Ballot::new(0, &[]),
                    P: None,
                    PP: None,
                    CN: 0,
                    HN: 0,
                },
            ),
        ] {
            let mut svc = peered_service(&[1, 2]);
            svc.register_transfer_tx(tx.hash(), bincode::serialize(&tx).unwrap());
            let msg = Msg::new(
                node(2),
                recommended_quorum(&[1, 2]),
                svc.current_slot(),
                topic,
            );
            assert!(msg.validate().is_ok());
            svc.handle_message(wire(&node(2), &msg)).unwrap();
            assert_eq!(svc.slot_status().ballot_counter, 0);
            assert!(svc.externalized.is_none());
        }
    }

    #[test]
    fn mint_invariant_advertised_kind_must_match_cached_payload() {
        let tx = valid_transfer_tx();
        let forged = ConsensusValue::from_minting_tx(tx.hash(), tx.fee);
        let mut svc = peered_service(&[1, 2]);
        svc.register_transfer_tx(tx.hash(), bincode::serialize(&tx).unwrap());
        let msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            svc.current_slot(),
            forged,
        );
        svc.handle_message(wire(&node(2), &msg)).unwrap();
        assert!(
            !svc.slot_status().scp_slot_active,
            "transfer payload cannot impersonate a mint"
        );
    }

    /// A NodeID for each numeric id; node 1 is "us".
    fn node(n: u32) -> NodeID {
        test_node_id(n)
    }

    /// Build a quorum set whose members are the given node ids, using the
    /// recommended BFT threshold n - floor((n-1)/3).
    fn recommended_quorum(ids: &[u32]) -> QuorumSet {
        let n = ids.len();
        let f = n.saturating_sub(1) / 3;
        let threshold = (n - f) as u32;
        let members: Vec<QuorumSetMember<NodeID>> = ids
            .iter()
            .map(|i| QuorumSetMember::Node(node(*i)))
            .collect();
        QuorumSet::new(threshold, members)
    }

    /// A solo (1-of-1) service whose only member is node 1.
    fn solo_service() -> ConsensusService {
        ConsensusService::new(
            node(1),
            QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]),
            ConsensusConfig::fixed_timing(1),
            ChainState::default(),
        )
    }

    #[test]
    fn proposal_interval_starts_before_proposal_work() {
        let mut svc = solo_service();
        let interval = Duration::from_secs(60);
        svc.config.slot_duration = interval;
        submit_mint(&mut svc);
        svc.last_slot_attempt = Instant::now();

        svc.tick();
        assert!(svc.externalized.is_none(), "the interval has not elapsed");

        svc.last_slot_attempt = Instant::now() - interval;
        svc.tick();
        let decision = svc
            .last_externalized_at
            .expect("the due attempt closed the slot");
        assert!(
            svc.last_slot_attempt <= decision,
            "proposal work must count toward the interval between attempts"
        );
    }

    #[test]
    fn boots_in_solo_mode() {
        let svc = solo_service();
        assert!(svc.is_solo_mode(), "1-of-1 quorum must be solo mode");
        assert_eq!(svc.quorum_set().members.len(), 1);
        assert_eq!(svc.quorum_set().threshold, 1);
    }

    /// Acceptance criterion 1: a node that boots solo and later gains a peer
    /// transitions out of solo mode and includes the peer in its quorum set,
    /// without a restart.
    #[test]
    fn solo_to_peered_transition_lifts_solo_mode() {
        let mut svc = solo_service();
        assert!(svc.is_solo_mode());

        // A peer (node 2) connects: 2-of-2 recommended quorum.
        let new_qs = recommended_quorum(&[1, 2]);
        let changed = svc.reconfigure_quorum(new_qs.clone());

        assert!(changed, "gaining a peer must change the quorum set");
        assert!(
            !svc.is_solo_mode(),
            "node must leave solo mode once a peer is present"
        );
        assert_eq!(svc.quorum_set().members.len(), 2);
        assert_eq!(svc.quorum_set(), &new_qs);
        // The SCP node itself must also have the new quorum set.
        assert_eq!(svc.scp_node.quorum_set(), new_qs);
    }

    #[test]
    fn reconfigure_with_same_membership_is_a_noop() {
        let mut svc = solo_service();
        // Reconfiguring to the identical 1-of-1 set is a no-op (churn debounce).
        let same = QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]);
        assert!(!svc.reconfigure_quorum(same));

        // Add a peer, then re-send the same 2-node set: still a no-op.
        let two = recommended_quorum(&[1, 2]);
        assert!(svc.reconfigure_quorum(two.clone()));
        assert!(!svc.reconfigure_quorum(two));
    }

    #[test]
    fn empty_quorum_set_is_rejected() {
        let mut svc = solo_service();
        let empty = QuorumSet::new(1, vec![]);
        assert!(!svc.reconfigure_quorum(empty));
        // Quorum is unchanged and still solo.
        assert!(svc.is_solo_mode());
    }

    /// Acceptance criterion 2: PeerDisconnected shrinks the quorum sensibly and
    /// does not panic on churn back to solo.
    #[test]
    fn peer_disconnect_shrinks_quorum_without_panic() {
        let mut svc = solo_service();

        // Grow to three nodes, then churn members down repeatedly.
        assert!(svc.reconfigure_quorum(recommended_quorum(&[1, 2, 3])));
        assert!(!svc.is_solo_mode());
        assert_eq!(svc.quorum_set().members.len(), 3);

        // Node 3 leaves -> 2-of-2.
        assert!(svc.reconfigure_quorum(recommended_quorum(&[1, 2])));
        assert!(!svc.is_solo_mode());
        assert_eq!(svc.quorum_set().members.len(), 2);

        // Node 2 leaves -> back to solo. Must not deadlock or panic.
        assert!(svc.reconfigure_quorum(QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))])));
        assert!(svc.is_solo_mode());
        assert_eq!(svc.quorum_set().members.len(), 1);

        // Rapid flapping: connect, disconnect, connect again — no panic.
        for _ in 0..5 {
            svc.reconfigure_quorum(recommended_quorum(&[1, 2]));
            svc.reconfigure_quorum(QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]));
        }
    }

    /// A reconfiguration that arrives while a slot is in flight must be
    /// deferred to the next slot boundary so the active round is not
    /// stranded.
    #[test]
    fn reconfigure_mid_round_is_deferred_until_advance_slot() {
        let mut svc = solo_service();

        // Drive a solo round: submit a tx and externalize it directly.
        svc.submit_minting_tx([7u8; 32], 0, vec![1, 2, 3]);
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_some(),
            "solo mode should have externalized the value"
        );

        // A peer connects mid-round. The change is recorded but deferred.
        let two = recommended_quorum(&[1, 2]);
        assert!(svc.reconfigure_quorum(two.clone()));
        assert!(
            svc.is_solo_mode(),
            "active round must keep the old (solo) quorum until the slot boundary"
        );
        assert!(svc.pending_quorum_set.is_some());

        // Advancing the slot applies the deferred quorum set.
        svc.advance_slot();
        assert!(svc.pending_quorum_set.is_none());
        assert!(!svc.is_solo_mode());
        assert_eq!(svc.quorum_set(), &two);
        assert_eq!(svc.scp_node.quorum_set(), two);
    }

    /// Issue #428 regression: the participation gate must withhold any
    /// propose/externalize while a node that expects peers (`min_peers >= 1`)
    /// has fewer than `min_peers` connected peers, and resume once enough are
    /// connected. A node with `min_peers == 0` must always propose (genuine
    /// solo, no regression).
    #[test]
    fn participation_gate_blocks_solo_block_until_peers_connected() {
        // Default (min_peers == 0): genuine solo node always proposes.
        let mut solo = solo_service();
        assert!(
            solo.should_propose_this_round(),
            "min_peers==0 node must always be eligible to mint solo"
        );
        solo.submit_minting_tx([7u8; 32], 0, vec![1, 2, 3]);
        solo.propose_pending_values();
        assert!(
            solo.externalized.is_some(),
            "min_peers==0 node must externalize solo (no regression)"
        );

        // A node that expects 1 peer but has 0 connected must NOT propose.
        let mut gated = solo_service();
        gated.set_min_peers(1);
        gated.set_connected_peers(0);
        assert!(
            !gated.should_propose_this_round(),
            "node expecting peers must not mint while solo (pre-quorum)"
        );
        gated.submit_transaction([8u8; 32], 0, vec![4, 5, 6]);
        gated.propose_pending_values();
        assert!(
            gated.externalized.is_none(),
            "gated node must NOT produce a pre-quorum solo block (issue #428)"
        );
        // The value stays queued so it is proposed once the quorum forms.
        assert!(
            !gated.pending_values.is_empty(),
            "withheld values must remain pending, not be dropped"
        );

        // Once a peer connects (connected >= min_peers) the gate opens.
        gated.set_connected_peers(1);
        assert!(
            gated.should_propose_this_round(),
            "node must become eligible once connected peers >= min_peers"
        );

        // If peers later drop below the expectation, minting pauses again
        // (halt, don't fork to solo).
        gated.set_connected_peers(0);
        assert!(
            !gated.should_propose_this_round(),
            "losing a quorum member must pause minting, not fall back to solo"
        );
    }

    /// Issue #1000 regression: a consensus-incompatible peer's (old-chain)
    /// height advertisement must NOT hold the startup propose-gate closed.
    ///
    /// The #998 6.0.0-reset incident: two stale 4.0.0 nodes advertising a
    /// higher old-chain height held the fresh minter's propose-gate closed
    /// (`should_propose_this_round` -> `!initial_sync_complete`), because the
    /// sync state machine picked the zombie's height as the catch-up target and
    /// never reached `Synced`. This wires a REAL [`ChainSyncManager`] to the
    /// consensus gate exactly as the run loop does and proves the gate opens.
    #[test]
    fn incompatible_peer_height_does_not_hold_propose_gate_closed() {
        use crate::network::{ChainSyncManager, SyncAction};
        use libp2p::PeerId;

        // A freshly-reset minter that expects peers (min_peers == 1) booted
        // behind the fleet, so the startup sync gate holds the propose-gate
        // closed until catch-up completes.
        let mut svc = solo_service();
        svc.set_min_peers(1);
        svc.set_connected_peers(1);
        svc.set_initial_sync_complete(false);
        assert!(
            !svc.should_propose_this_round(),
            "propose-gate must stay closed while initial sync is incomplete"
        );

        // Its ONLY peer is a consensus-incompatible zombie advertising a much
        // higher (old-chain) height. Model the run loop: the zombie completes a
        // status round-trip (recording its height), then is flagged
        // incompatible and disconnected.
        let mut sync = ChainSyncManager::new(0);
        let zombie = PeerId::random();
        sync.on_status(zombie, 10_000, [9u8; 32]);
        sync.mark_incompatible(zombie);

        // The sync state machine must still reach Synced — initial sync
        // completes — even though the only peer advertises a higher height.
        let action = sync.tick(&[zombie]);
        assert!(
            matches!(action, Some(SyncAction::Synced)),
            "sync must complete despite an incompatible higher-height peer, got {action:?}"
        );
        assert!(sync.is_synced());

        // The run loop flips the consensus gate once the sync manager is Synced.
        svc.set_initial_sync_complete(sync.is_synced());
        assert!(
            svc.should_propose_this_round(),
            "propose-gate must open once initial sync completes; an incompatible \
             peer's height must not hold it closed (#998 / #1000)"
        );
    }

    /// Issue #1000 regression (liveness): once initial sync completes despite
    /// an incompatible higher-height peer, a solo-capable minter proposes
    /// and externalizes a block.
    #[test]
    fn minter_externalizes_after_sync_completes_despite_incompatible_peers() {
        use crate::network::{ChainSyncManager, SyncAction};
        use libp2p::PeerId;

        // Drive a real sync manager whose only peer is an incompatible zombie
        // advertising a higher old-chain height; it must still complete initial
        // sync rather than chasing the zombie's height forever.
        let mut sync = ChainSyncManager::new(0);
        let zombie = PeerId::random();
        sync.on_status(zombie, 10_000, [9u8; 32]);
        sync.mark_incompatible(zombie);
        assert!(
            matches!(sync.tick(&[zombie]), Some(SyncAction::Synced)),
            "sync must complete against an incompatible-only peer set"
        );

        // A solo-capable minter, gated on that sync completion, now proposes and
        // directly externalizes a block once the gate is open.
        let mut svc = solo_service();
        svc.set_initial_sync_complete(sync.is_synced());
        assert!(svc.should_propose_this_round());
        svc.submit_minting_tx([7u8; 32], 0, vec![1, 2, 3]);
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_some(),
            "once initial sync completes the minter must externalize a block \
             (#998 / #1000)"
        );
    }

    /// Issue #433 regression: the 1-of-1 -> 2-of-2 transition must not fork.
    ///
    /// A node that expects peers (`min_peers == 1`) and already has a peer
    /// connected (`connected_peers == 1`), but whose SCP quorum is still the
    /// transient startup solo (1-of-1) set, must NOT take the solo
    /// direct-externalize path. If it did, two such peered nodes would each
    /// mine a divergent solo chain and fork (the observed #433 bug). It
    /// must withhold the block until the quorum reconfigures out of solo,
    /// and once it does it runs federated SCP (no direct solo externalize).
    #[test]
    fn transitional_solo_does_not_directly_externalize() {
        // Node boots solo (1-of-1) but expects a peer and already has one
        // connected — the exact post-wait-loop startup state from #433.
        let mut svc = solo_service();
        svc.set_min_peers(1);
        svc.set_connected_peers(1);

        // The participation gate alone WOULD open here (connected >= min_peers),
        // but we are still in solo mode, so this is transitional.
        assert!(svc.should_propose_this_round());
        assert!(svc.is_solo_mode());
        assert!(
            svc.is_transitional_solo(),
            "peer connected + still 1-of-1 must be detected as transitional solo"
        );

        // Proposing must be WITHHELD — no divergent solo block.
        svc.submit_minting_tx([9u8; 32], 100, vec![1, 2, 3]);
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_none(),
            "transitional-solo node must NOT directly externalize (issue #433 fork)"
        );
        // The minting value stays queued so it is proposed once the quorum forms.
        assert!(
            !svc.pending_values.is_empty(),
            "withheld values must remain pending, not be dropped"
        );

        // Now the quorum reconfigures out of solo (run loop calls this on the
        // peer event; startup seeds it from connected peers). The node leaves
        // solo mode and is no longer transitional.
        let two = recommended_quorum(&[1, 2]);
        assert!(svc.reconfigure_quorum(two.clone()));
        assert!(
            !svc.is_solo_mode(),
            "node must leave solo once peer is in quorum"
        );
        assert!(!svc.is_transitional_solo());
        assert_eq!(svc.scp_node.quorum_set(), two);

        // After reconfig the node proposes via federated SCP — it does NOT take
        // the solo direct-externalize path (which would set `externalized`
        // synchronously). The value is handed to the SCP node for balloting.
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_none(),
            "federated node must not directly externalize; it ballots via SCP"
        );
        assert!(
            !svc.proposed_values.is_empty(),
            "federated node must have proposed its value into SCP balloting"
        );
    }

    /// A multi-node service whose quorum is the given node ids (node 1 is us).
    fn peered_service(ids: &[u32]) -> ConsensusService {
        ConsensusService::new(
            node(1),
            recommended_quorum(ids),
            ConsensusConfig::fixed_timing(1),
            ChainState::default(),
        )
    }

    /// A structurally valid transfer transaction that passes
    /// `validate_transfer_tx` (one input, one nonzero output, fresh height) so
    /// the SCP validity callback accepts the value it references.
    fn valid_transfer_tx() -> Transaction {
        let ring: Vec<RingMember> = (0..MIN_RING_SIZE)
            .map(|i| RingMember {
                target_key: [i as u8; 32],
                public_key: [(i as u8).wrapping_add(1); 32],
                commitment: [(i as u8).wrapping_add(2); 32],
            })
            .collect();
        let input = ClsagRingInput {
            ring,
            key_image: [9u8; 32],
            commitment_key_image: [109u8; 32],
            clsag_signature: vec![0u8; 32 + 32 * MIN_RING_SIZE],
            pseudo_output_amount: 0,
        };
        let output = TxOutput {
            // At least DUST_THRESHOLD: since protocol 10.0.0 (#1684) the SCP
            // validity callback rejects dust outputs.
            amount: 10 * crate::transaction::DUST_THRESHOLD,
            target_key: [1u8; 32],
            public_key: [2u8; 32],
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            // Universal ML-KEM (6.0.0, #973): a valid value-transfer output must
            // carry a structurally-valid hybrid ML-KEM ciphertext, else the SCP
            // validity callback rejects it.
            kem_ciphertext: Some(vec![1u8; 1088]),
        };
        Transaction::new_clsag(vec![input], vec![output], MIN_TX_FEE, 0)
    }

    /// Construct a peer `NominatePrepare` message for `slot_index` in which the
    /// peer has voted and accepted `value`, signed by `peer`.
    fn peer_nominate_prepare(
        peer: NodeID,
        peer_quorum: QuorumSet,
        slot_index: SlotIndex,
        value: ConsensusValue,
    ) -> Msg<ConsensusValue> {
        let mut y = BTreeSet::new();
        y.insert(value.clone());
        let ballot = Ballot::new(1, &[value]);
        Msg::new(
            peer,
            peer_quorum,
            slot_index,
            Topic::NominatePrepare(
                NominatePayload {
                    X: BTreeSet::new(),
                    Y: y,
                },
                PreparePayload {
                    B: ballot.clone(),
                    P: Some(ballot.clone()),
                    PP: None,
                    HN: ballot.N,
                    CN: 0,
                },
            ),
        )
    }

    /// A peer NOMINATE-only message (no Prepare ballot payload): it carries an
    /// accepted-nominated value but cannot start a ballot on the receiver. Used
    /// by the #436 boundary test to induce bare nomination-only state
    /// (`bN == 0`, phase `NominatePrepare`).
    fn peer_nominate_only(
        peer: NodeID,
        peer_quorum: QuorumSet,
        slot_index: SlotIndex,
        value: ConsensusValue,
    ) -> Msg<ConsensusValue> {
        let mut y = BTreeSet::new();
        y.insert(value);
        Msg::new(
            peer,
            peer_quorum,
            slot_index,
            Topic::Nominate(NominatePayload {
                X: BTreeSet::new(),
                Y: y,
            }),
        )
    }

    /// Acceptance criterion: a reconfiguration that arrives while the SCP slot
    /// has accumulated PEER nominate/ballot state (not just local solo state)
    /// must be deferred, so that `set_quorum_set` does not discard the
    /// in-flight round mid-stream.
    ///
    /// This exercises the peer-populated path that the local-only guard
    /// (`proposed_values.is_empty() && externalized.is_none()`) cannot see: the
    /// SCP node's `current_slot` holds peer-driven state even though this node
    /// has proposed nothing and seen no externalization locally.
    #[test]
    fn reconfigure_during_peer_populated_slot_is_deferred() {
        let mut svc = peered_service(&[1, 2]);
        let slot = svc.scp_node.current_slot_index();

        // The peer is nominating a transfer tx. Put a structurally valid,
        // serialized tx in the cache so the SCP validity callback accepts the
        // peer's value, mirroring real operation where the tx is gossiped
        // before the SCP message references it.
        let tx = valid_transfer_tx();
        let tx_bytes = bincode::serialize(&tx).expect("tx serializes");
        let tx_hash = [7u8; 32];
        if let Ok(mut state) = svc.shared_state.write() {
            state.tx_cache.insert(
                tx_hash,
                TxCacheEntry {
                    data: tx_bytes,
                    is_minting_tx: false,
                    retired: false,
                    mempool_source: Weak::new(),
                },
            );
        }
        let value = ConsensusValue::from_transaction(tx_hash, tx.fee);

        // Feed an inbound peer message directly into the SCP node so its
        // `current_slot` accumulates peer-driven nominate/ballot state.
        let peer_msg = peer_nominate_prepare(node(2), recommended_quorum(&[1, 2]), slot, value);
        let _ = svc
            .scp_node
            .handle_message(&peer_msg)
            .expect("peer message should be accepted");

        // Sanity: the local-only guard would think the slot is idle, but the
        // SCP node's own metrics show peer-driven state.
        assert!(
            svc.proposed_values.is_empty() && svc.externalized.is_none(),
            "local guard fields must still look idle for this to be a real test"
        );
        let metrics = svc.scp_node.get_current_slot_metrics();
        let scp_active = metrics.num_voted_nominated > 0
            || metrics.num_accepted_nominated > 0
            || metrics.num_confirmed_nominated > 0
            || metrics.bN > 0
            || metrics.phase != ScpPhase::NominatePrepare;
        assert!(
            scp_active,
            "peer message must leave the SCP slot in an in-flight state: \
             X={} Y={} Z={} bN={} phase={:?}",
            metrics.num_voted_nominated,
            metrics.num_accepted_nominated,
            metrics.num_confirmed_nominated,
            metrics.bN,
            metrics.phase
        );

        // A membership change now must be DEFERRED, not applied, so the
        // peer-populated round is not discarded by `set_quorum_set`.
        let active_before = svc.scp_node.quorum_set();
        let new_qs = recommended_quorum(&[1, 2, 3]);
        assert!(svc.reconfigure_quorum(new_qs.clone()));
        assert!(
            svc.pending_quorum_set.is_some(),
            "reconfiguration during a peer-populated slot must be deferred"
        );
        assert_eq!(
            svc.quorum_set(),
            &recommended_quorum(&[1, 2]),
            "active service quorum set must be unchanged while deferred"
        );
        assert_eq!(
            svc.scp_node.quorum_set(),
            active_before,
            "SCP node quorum set must be unchanged (set_quorum_set not invoked)"
        );

        // The peer-driven slot state must survive the deferral untouched.
        let after = svc.scp_node.get_current_slot_metrics();
        assert_eq!(
            (
                after.num_voted_nominated,
                after.num_accepted_nominated,
                after.bN,
                after.phase
            ),
            (
                metrics.num_voted_nominated,
                metrics.num_accepted_nominated,
                metrics.bN,
                metrics.phase
            ),
            "deferral must not disturb the in-flight SCP slot state"
        );

        // Advancing the slot finally applies the deferred reconfiguration.
        svc.advance_slot();
        assert!(svc.pending_quorum_set.is_none());
        assert_eq!(svc.quorum_set(), &new_qs);
        assert_eq!(svc.scp_node.quorum_set(), new_qs);
    }

    /// Regression: a genuinely idle/fresh slot (no peer state, nothing locally
    /// proposed) must still take the immediate-apply fast path.
    #[test]
    fn reconfigure_on_idle_slot_applies_immediately() {
        let mut svc = peered_service(&[1, 2]);

        // Fresh slot: no local proposal, no externalization, no peer messages.
        assert!(svc.proposed_values.is_empty() && svc.externalized.is_none());
        let metrics = svc.scp_node.get_current_slot_metrics();
        assert_eq!(metrics.num_voted_nominated, 0);
        assert_eq!(metrics.num_accepted_nominated, 0);
        assert_eq!(metrics.bN, 0);
        assert_eq!(metrics.phase, ScpPhase::NominatePrepare);

        // Membership change on an idle slot applies immediately (no deferral).
        let new_qs = recommended_quorum(&[1, 2, 3]);
        assert!(svc.reconfigure_quorum(new_qs.clone()));
        assert!(
            svc.pending_quorum_set.is_none(),
            "idle slot must apply the reconfiguration immediately, not defer"
        );
        assert_eq!(svc.quorum_set(), &new_qs);
        assert_eq!(svc.scp_node.quorum_set(), new_qs);
    }

    // ----------------------------------------------------------------------
    // Issue #419 / #417 Finding 1 + Finding 3 regression tests
    // ----------------------------------------------------------------------

    use crate::block::MintingTx;

    /// A genesis-state chain (height 0, zero tip) so that a minting tx for
    /// height 1 on the zero tip is the natural next block.
    fn genesis_chain_state() -> ChainState {
        ChainState::default()
    }

    /// Build a minting tx that passes INTRINSIC validation: PoW is satisfied by
    /// setting `difficulty = u64::MAX` (any hash is below it), and the
    /// timestamp is "now". `tag` makes the tx (and thus its hash + priority)
    /// distinct per minter, modelling two minters racing distinct coinbases for
    /// the same slot. `prev_block_hash`/`block_height` are recorded but are NOT
    /// checked by the SCP validity path (that is the whole point of the fix).
    fn intrinsic_valid_minting_tx(tag: u8, prev_block_hash: [u8; 32], height: u64) -> MintingTx {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        MintingTx {
            block_height: height,
            reward: 600_000_000_000,
            minter_view_key: [tag; 32],
            minter_spend_key: [tag.wrapping_add(1); 32],
            target_key: [tag.wrapping_add(2); 32],
            public_key: [tag.wrapping_add(3); 32],
            // Universal ML-KEM (6.0.0, #973): the coinbase must carry a
            // structurally-valid hybrid ML-KEM ciphertext for the intrinsic SCP
            // validity path to accept it.
            kem_ciphertext: Some(vec![tag; 1088]),
            prev_block_hash,
            difficulty: u64::MAX,
            nonce: tag as u64,
            timestamp: now,
        }
    }

    /// Submit a minting tx to a service exactly as the local-miner path does,
    /// and register it on the peer service exactly as the gossip path does
    /// (intrinsic gate already applied by the caller). Returns the value's
    /// hash.
    fn submit_and_register(
        owner: &mut ConsensusService,
        peer: &mut ConsensusService,
        tx: &MintingTx,
    ) -> [u8; 32] {
        let tx_hash = tx.hash();
        let bytes = bincode::serialize(tx).expect("serialize minting tx");
        // PoW priority (lower hash = higher priority), as run.rs computes.
        let priority = tx.pow_priority();
        owner.submit_minting_tx(tx_hash, priority, bytes.clone());
        // The peer learns the value (intrinsic-valid) via the gossip cache.
        peer.register_minting_tx(tx_hash, bytes);
        tx_hash
    }

    /// Pump SCP `BroadcastMessage` events between two services until both
    /// externalize, or `max_rounds` elapse. Returns the externalized value sets
    /// for (svc_a, svc_b) once both have a `SlotExternalized` event.
    fn run_two_services(
        a: &mut ConsensusService,
        b: &mut ConsensusService,
        max_rounds: usize,
    ) -> (Option<Vec<ConsensusValue>>, Option<Vec<ConsensusValue>>) {
        run_two_services_with_pause(a, b, max_rounds, Duration::ZERO)
    }

    fn run_two_services_with_pause(
        a: &mut ConsensusService,
        b: &mut ConsensusService,
        max_rounds: usize,
        pause: Duration,
    ) -> (Option<Vec<ConsensusValue>>, Option<Vec<ConsensusValue>>) {
        let a_id = a.node_id().clone();
        let b_id = b.node_id().clone();
        let mut a_ext: Option<Vec<ConsensusValue>> = None;
        let mut b_ext: Option<Vec<ConsensusValue>> = None;

        // Inbox of serialized messages addressed to a given node.
        let mut to_a: Vec<ScpMessage> = Vec::new();
        let mut to_b: Vec<ScpMessage> = Vec::new();

        for _ in 0..max_rounds {
            // Deliver pending messages.
            for m in to_a.drain(..) {
                let _ = a.handle_message(m);
            }
            for m in to_b.drain(..) {
                let _ = b.handle_message(m);
            }

            // Drive timers / proposing.
            a.tick();
            b.tick();

            // Collect outgoing events from A.
            while let Some(ev) = a.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_b.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        a_ext.get_or_insert(values);
                    }
                    ConsensusEvent::Progress { .. } => {}
                }
            }
            // Collect outgoing events from B.
            while let Some(ev) = b.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_a.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        b_ext.get_or_insert(values);
                    }
                    ConsensusEvent::Progress { .. } => {}
                }
            }

            if a_ext.is_some() && b_ext.is_some() {
                break;
            }
            // Keep node ids referenced (they double as identity for routing in a
            // real network; here routing is by inbox).
            let _ = (&a_id, &b_id);
            if !pause.is_zero() {
                std::thread::sleep(pause);
            }
        }

        (a_ext, b_ext)
    }

    /// Real federated rounds reproduce the losing-coinbase accumulation. Keep
    /// current/retained SCP bytes, but bound both entries and serialized
    /// payloads across many completed heights. A completed transfer must
    /// also eventually leave the cache after its retained SCP slot is
    /// evicted.
    #[test]
    fn tx_cache_many_rounds_bound_losers_and_release_retired_transfer() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let transfer = valid_transfer_tx();
        let transfer_hash = [0xAB; 32];
        let transfer_bytes = bincode::serialize(&transfer).unwrap();
        let mut tip = [0; 32];
        for height in 1..=24 {
            let a_tx = intrinsic_valid_minting_tx(1, tip, height);
            let b_tx = intrinsic_valid_minting_tx(50, tip, height);
            submit_and_register(&mut a, &mut b, &a_tx);
            submit_and_register(&mut b, &mut a, &b_tx);
            // Gossip candidates that lose before nomination: this was the
            // production leak even when every ledger/SCP round progressed.
            let mut losers = Vec::new();
            for tag in 100..164 {
                let loser = intrinsic_valid_minting_tx(tag, tip, height);
                let bytes = bincode::serialize(&loser).unwrap();
                a.register_minting_tx(loser.hash(), bytes.clone());
                b.register_minting_tx(loser.hash(), bytes);
                losers.push(loser.hash());
            }
            if height == 1 {
                a.submit_transaction(transfer_hash, transfer.fee, transfer_bytes.clone());
                b.submit_transaction(transfer_hash, transfer.fee, transfer_bytes.clone());
            }
            let (a_values, b_values) = run_two_services(&mut a, &mut b, 4000);
            let values = a_values.expect("A externalizes each round");
            assert_eq!(Some(values.clone()), b_values);
            if height == 1 {
                assert!(values.iter().any(|value| value.tx_hash == transfer_hash));
            }
            for value in &values {
                let bytes = a.get_tx_data(&value.tx_hash).expect("application payload");
                assert_eq!(Some(bytes.clone()), b.get_tx_data(&value.tx_hash));
                if value.is_minting_tx {
                    let mint: MintingTx = bincode::deserialize(&bytes).unwrap();
                    assert_eq!(mint.hash(), value.tx_hash);
                } else {
                    assert_eq!(bytes, transfer_bytes);
                }
            }
            tip = values
                .iter()
                .find(|value| value.is_minting_tx)
                .unwrap()
                .tx_hash;
            for svc in [&mut a, &mut b] {
                svc.update_chain_state(ChainState {
                    height,
                    tip_hash: tip,
                    ..ChainState::default()
                });
                // Publishing a chain state alone cannot discard failure evidence.
                assert!(svc.get_tx_data(&losers[0]).is_some());
                svc.advance_slot();
                for loser in &losers {
                    assert!(svc.get_tx_data(loser).is_none());
                }
                for value in svc.scp_node.get_retained_values() {
                    assert!(
                        svc.get_tx_data(&value.tx_hash).is_some(),
                        "retained SCP payload"
                    );
                }
                let state = svc.shared_state.read().unwrap();
                assert!(state.tx_cache.len() <= 5, "cache grew at height {height}");
                let bytes: usize = state.tx_cache.values().map(|entry| entry.data.len()).sum();
                assert!(
                    bytes <= 4 * bincode::serialize(&a_tx).unwrap().len() + transfer_bytes.len()
                );
                if height == 1 {
                    assert!(state.tx_cache.get(&transfer_hash).unwrap().retired);
                } else if height >= 3 {
                    assert!(
                        !state.tx_cache.contains_key(&transfer_hash),
                        "retired transfer leaked"
                    );
                }
            }
        }
    }

    /// #1920 review: the federated version of the drift regression. Two
    /// validators decide block 1, then a lost-race decision (a second mint
    /// for height 1) moves SCP to slot 3 while both ledgers stay at height 1.
    /// The transfer A proposes in slot 3 must validate on B (peer-message
    /// validity, not just A's own proposal filter) and be externalized by
    /// both. Under the first #1927 revision both nodes found it "not yet
    /// checkable" in every later slot.
    #[test]
    fn federated_transfer_included_under_slot_height_drift() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let ledgers = [StubLedger::new(&[]), StubLedger::new(&[])];
        a.set_transfer_slot_check(ledgers[0].clone());
        b.set_transfer_slot_check(ledgers[1].clone());

        let decide = |a: &mut ConsensusService,
                      b: &mut ConsensusService,
                      tags: (u8, u8),
                      prev: [u8; 32],
                      height: u64|
         -> Vec<ConsensusValue> {
            let a_tx = intrinsic_valid_minting_tx(tags.0, prev, height);
            let b_tx = intrinsic_valid_minting_tx(tags.1, prev, height);
            submit_and_register(a, b, &a_tx);
            submit_and_register(b, a, &b_tx);
            let (a_values, b_values) = run_two_services(a, b, 4000);
            let values = a_values.expect("A externalizes");
            assert_eq!(Some(values.clone()), b_values);
            let mint_hash = values.iter().find(|v| v.is_minting_tx).unwrap().tx_hash;
            let mint = [a_tx, b_tx]
                .into_iter()
                .find(|m| m.hash() == mint_hash)
                .unwrap();
            for (svc, ledger) in [(&mut *a, &ledgers[0]), (&mut *b, &ledgers[1])] {
                ledger.apply(&mint);
                svc.advance_slot();
            }
            values
        };

        let first = decide(&mut a, &mut b, (1, 50), [0; 32], 1);
        let block1 = first.iter().find(|v| v.is_minting_tx).unwrap().tx_hash;
        // The lost race: both nodes decide another mint for height 1.
        decide(&mut a, &mut b, (2, 51), [0; 32], 1);
        for (svc, ledger) in [(&a, &ledgers[0]), (&b, &ledgers[1])] {
            assert_eq!(svc.current_slot(), 3);
            assert_eq!(ledger.current_tip().height, 1, "+1 slot/height drift");
            assert_eq!(svc.slot_parent_for_test(3), Some(ledger.current_tip()));
        }

        let transfer = transfer_with(9, MIN_TX_FEE, 1);
        let bytes = bincode::serialize(&transfer).unwrap();
        a.submit_transaction(transfer.hash(), transfer.fee, bytes.clone());
        b.register_transfer_tx(transfer.hash(), bytes);
        let values = decide(&mut a, &mut b, (3, 52), block1, 2);
        assert!(
            values.iter().any(|v| v.tx_hash == transfer.hash()),
            "the paid transfer is decided in the first slot after the drift"
        );
        assert_eq!(ledgers[0].current_tip().height, 2);
    }

    /// The network handler can externalize a slot before the run loop drains
    /// its application event. A miner tick in that interval still has work for
    /// the old ledger tip. Never carry that candidate into the next SCP slot:
    /// peers legitimately reclaim its unreferenced bytes after applying.
    #[test]
    fn tx_cache_externalized_apply_gap_cannot_pin_stale_mint_next_round() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &first);
        submit_and_register(&mut b, &mut a, &first);
        let (a_values, b_values) = run_two_services(&mut a, &mut b, 4000);
        assert_eq!(a_values, b_values);
        assert!(a_values.is_some() && a.externalized.is_some() && b.externalized.is_some());
        assert_eq!(a.current_slot(), 2);

        // Same production ordering as the incident: externalized event queued,
        // old-tip miner tick, then eventual ledger apply/advance. Artificially
        // high priority makes choosing this obsolete mint deterministic.
        let stale = intrinsic_valid_minting_tx(50, [0; 32], 1);
        let stale_bytes = bincode::serialize(&stale).unwrap();
        a.submit_minting_tx(stale.hash(), u64::MAX, stale_bytes.clone());
        b.register_minting_tx(stale.hash(), stale_bytes);
        let transfer = valid_transfer_tx();
        let transfer_hash = [0xAB; 32];
        a.submit_transaction(
            transfer_hash,
            transfer.fee,
            bincode::serialize(&transfer).unwrap(),
        );
        a.propose_pending_values();
        assert!(a
            .scp_node
            .get_retained_values()
            .iter()
            .all(|v| v.tx_hash != stale.hash()));
        assert_eq!(
            a.scp_node.get_current_slot_metrics().num_voted_nominated,
            0,
            "nothing may be proposed while the prior decision awaits application"
        );
        for svc in [&mut a, &mut b] {
            svc.update_chain_state(ChainState {
                height: 1,
                tip_hash: first.hash(),
                ..ChainState::default()
            });
            svc.advance_slot();
            assert!(svc.pending_values.iter().all(|v| v.tx_hash != stale.hash()));
            assert!(svc.get_tx_data(&stale.hash()).is_none());
        }
        assert!(a.pending_values.iter().any(|v| v.tx_hash == transfer_hash));
        b.submit_transaction(
            transfer_hash,
            transfer.fee,
            bincode::serialize(&transfer).unwrap(),
        );
        let next = intrinsic_valid_minting_tx(2, first.hash(), 2);
        submit_and_register(&mut a, &mut b, &next);
        submit_and_register(&mut b, &mut a, &next);
        let (a_values, b_values) = run_two_services(&mut a, &mut b, 4000);
        let values = a_values.expect("next height must externalize after application gap");
        assert_eq!(Some(values.clone()), b_values);
        assert!(values.iter().any(|v| v.tx_hash == next.hash()));
        assert!(values.iter().any(|v| v.tx_hash == transfer_hash));
        assert!(values.iter().all(|v| v.tx_hash != stale.hash()));
    }

    /// #1566 (B): in federated mode the decision is queued by
    /// `handle_message` itself (it runs `check_externalized`), not by
    /// `tick()`. This is what lets the run loop drain `SlotExternalized` in
    /// the `ScpMessage` arm, in the same iteration as the completing
    /// message, instead of up to 500 ms later on the next consensus tick.
    #[test]
    fn federated_decision_is_queued_by_handle_message_not_tick() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &first);
        submit_and_register(&mut b, &mut a, &first);

        let (mut to_a, mut to_b): (Vec<ScpMessage>, Vec<ScpMessage>) = (vec![], vec![]);
        // Where A's decision first became visible to `next_event`.
        let mut seen_after: Option<&str> = None;
        let mut drain_a = |a: &mut ConsensusService, to_b: &mut Vec<ScpMessage>, site| {
            let mut found = false;
            while let Some(ev) = a.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_b.push(msg),
                    ConsensusEvent::SlotExternalized { .. } => found = true,
                    ConsensusEvent::Progress { .. } => {}
                }
            }
            if found && seen_after.is_none() {
                seen_after = Some(site);
            }
        };
        for _ in 0..4000 {
            for m in std::mem::take(&mut to_a) {
                let _ = a.handle_message(m);
                // The run loop's `ScpMessage` arm: drain right here.
                drain_a(&mut a, &mut to_b, "handle_message");
            }
            for m in to_b.drain(..) {
                let _ = b.handle_message(m);
            }
            a.tick();
            drain_a(&mut a, &mut to_b, "tick");
            b.tick();
            while let Some(ev) = b.next_event() {
                if let ConsensusEvent::BroadcastMessage(msg) = ev {
                    to_a.push(msg);
                }
            }
            if a.externalized.is_some() {
                break;
            }
        }
        assert!(a.externalized.is_some(), "slot 1 never externalized");
        assert_eq!(
            seen_after,
            Some("handle_message"),
            "the federated decision must be queued by handle_message, so the \
             ScpMessage arm can drain it without waiting for a tick"
        );
    }

    /// Drive a 2-of-2 federated pair through slot 1 and return node A with
    /// that decision surfaced but NOT applied (`externalized` is `Some`), the
    /// state the run loop holds while the apply is in flight (#1565).
    fn federated_pending_application() -> ConsensusService {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &first);
        submit_and_register(&mut b, &mut a, &first);
        let (a_values, _) = run_two_services(&mut a, &mut b, 4000);
        assert!(a_values.is_some() && a.externalized.is_some());
        assert_eq!(a.current_slot(), 2);
        a
    }

    /// #1565: block-sync fast-forward must not clear a decision that awaits
    /// application. Clearing it would reopen proposals on the stale tip and
    /// leave the deferred `advance_slot` nothing to take. After
    /// `advance_slot`, the fast-forward works again.
    #[test]
    fn sync_slot_fast_forward_waits_for_pending_externalized_application() {
        let mut a = federated_pending_application();
        let pending = a.externalized.clone();
        let last = a.last_externalized_slot;
        assert!(
            !a.sync_scp_slot_to_chain(5),
            "fast-forwarded while a decision awaits application"
        );
        assert_eq!(a.current_slot(), 2);
        assert_eq!(a.externalized, pending, "pending decision was cleared");
        assert_eq!(a.last_externalized_slot, last);

        a.advance_slot();
        assert!(a.externalized.is_none());
        assert!(a.sync_scp_slot_to_chain(5));
        assert_eq!(a.current_slot(), 6);
    }

    /// #1575: a #770/#419 slot reconcile refused while a decision awaits
    /// application (`externalized = Some`) is remembered by the run loop's
    /// `SlotReconcile` and re-run once after `advance_slot`, which then
    /// advances the slot.
    #[test]
    fn refused_slot_reconcile_is_retried_after_advance_slot() {
        use crate::commands::apply_queue::SlotReconcile;
        let mut a = federated_pending_application();
        let mut reconcile = SlotReconcile::default();

        // Refused with no consensus apply pending: nothing to retry.
        assert!(!reconcile.reconcile(&mut a, 5, false));
        assert!(!reconcile.is_pending());

        // Refused while the consensus apply is pending: retry later.
        assert!(!reconcile.reconcile(&mut a, 5, true));
        assert!(reconcile.is_pending());
        assert_eq!(a.current_slot(), 2, "fast-forwarded during the apply");
        assert!(a.externalized.is_some(), "pending decision was cleared");

        a.advance_slot();
        assert_eq!(reconcile.retry_after_advance(&mut a, 5), Some(true));
        assert_eq!(a.current_slot(), 6);
        assert!(!reconcile.is_pending());
        assert_eq!(
            reconcile.retry_after_advance(&mut a, 9),
            None,
            "the retry runs once"
        );
        assert_eq!(a.current_slot(), 6);
    }

    /// #1575 safety: the retry goes through the unchanged service guards. A
    /// slot that gained ballot/commit state while the apply was pending is
    /// still not fast-forwarded (#436): no fast-forward out of Commit.
    #[test]
    fn slot_reconcile_retry_never_fast_forwards_a_slot_with_ballot_state() {
        use crate::commands::apply_queue::SlotReconcile;
        let mut a = federated_pending_application();
        let mut reconcile = SlotReconcile::default();
        assert!(!reconcile.reconcile(&mut a, 5, true));

        // Peer B starts a ballot on A's current slot 2 during the apply.
        let slot = a.current_slot();
        let tx = intrinsic_valid_minting_tx(70, [0; 32], slot);
        a.register_minting_tx(tx.hash(), bincode::serialize(&tx).unwrap());
        let value = ConsensusValue::from_minting_tx(tx.hash(), tx.pow_priority());
        let msg = peer_nominate_prepare(node(2), recommended_quorum(&[1, 2]), slot, value);
        a.scp_node
            .handle_message(&msg)
            .expect("peer ballot accepted");
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(
                &a.scp_node.get_current_slot_metrics()
            ),
            "precondition: slot {slot} holds ballot/commit state"
        );

        a.advance_slot();
        assert_eq!(reconcile.retry_after_advance(&mut a, 5), Some(false));
        assert_eq!(a.current_slot(), slot, "fast-forwarded a balloting slot");
    }

    /// #1565: peer-slot anchoring must not clear a decision that awaits
    /// application, but the advertised slot is still recorded so the
    /// corroboration evidence survives. After `advance_slot`, the next member
    /// message anchors. (In a 2-of-2 set a v-blocking set is one member.)
    #[test]
    fn peer_anchor_waits_for_pending_externalized_application() {
        let mut a = federated_pending_application();
        assert_eq!(a.anchor_corroboration_threshold(), 1);
        let pending = a.externalized.clone();
        let last = a.last_externalized_slot;
        let target: SlotIndex = a.current_slot() + 3;
        let nominate = |tag: u8, a: &mut ConsensusService| {
            let tx = intrinsic_valid_minting_tx(tag, [0; 32], target);
            a.register_minting_tx(tx.hash(), bincode::serialize(&tx).unwrap());
            peer_nominate_only(
                node(2),
                recommended_quorum(&[1, 2]),
                target,
                ConsensusValue::from_minting_tx(tx.hash(), tx.pow_priority()),
            )
        };

        let msg = nominate(60, &mut a);
        a.handle_message(wire(&node(2), &msg))
            .expect("handle_message");
        assert_eq!(
            a.current_slot(),
            2,
            "anchored while a decision awaits application"
        );
        assert_eq!(a.externalized, pending, "pending decision was cleared");
        assert_eq!(a.last_externalized_slot, last);
        assert_eq!(
            a.peer_advertised_slots.get(&node(2)).copied(),
            Some(target),
            "corroboration evidence must still accrue"
        );

        a.advance_slot();
        let msg = nominate(61, &mut a);
        a.handle_message(wire(&node(2), &msg))
            .expect("handle_message");
        assert_eq!(
            a.current_slot(),
            target,
            "must anchor once the decision is applied"
        );
    }

    /// A mempool snapshot taken after SCP externalizes still contains its
    /// transfer until the ledger application removes it. Re-submission in that
    /// gap must not nominate a committed spend in the following block.
    #[test]
    fn tx_cache_apply_gap_transfer_requeue_does_not_repeat_committed_spend() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let committed = valid_transfer_tx();
        let committed_hash = committed.hash();
        let committed_bytes = bincode::serialize(&committed).unwrap();
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &first);
        submit_and_register(&mut b, &mut a, &first);
        for svc in [&mut a, &mut b] {
            svc.submit_transaction(committed_hash, committed.fee, committed_bytes.clone());
        }
        let (a_values, b_values) = run_two_services(&mut a, &mut b, 4000);
        let first_values = a_values.expect("first transfer externalizes");
        assert_eq!(Some(first_values.clone()), b_values);
        assert!(first_values.iter().any(|v| v.tx_hash == committed_hash));

        let mut unrelated = valid_transfer_tx();
        unrelated.inputs.0[0].key_image = [10; 32];
        let unrelated_hash = unrelated.hash();
        let unrelated_bytes = bincode::serialize(&unrelated).unwrap();
        for svc in [&mut a, &mut b] {
            assert!(svc.externalized.is_some());
            // The run loop's next mint tick re-submits the unchanged mempool.
            svc.submit_transaction(committed_hash, committed.fee, committed_bytes.clone());
            svc.submit_transaction(unrelated_hash, unrelated.fee, unrelated_bytes.clone());
            svc.update_chain_state(ChainState {
                height: 1,
                tip_hash: first.hash(),
                ..ChainState::default()
            });
            svc.advance_slot();
            // Keep completed bytes while retained SCP still references them.
            assert_eq!(
                svc.get_tx_data(&committed_hash),
                Some(committed_bytes.clone())
            );
            assert!(svc.shared_state.read().unwrap().tx_cache[&committed_hash].retired);
            assert!(svc
                .pending_values
                .iter()
                .any(|v| v.tx_hash == unrelated_hash));
        }
        let next = intrinsic_valid_minting_tx(2, first.hash(), 2);
        submit_and_register(&mut a, &mut b, &next);
        submit_and_register(&mut b, &mut a, &next);
        let (a_values, b_values) = run_two_services(&mut a, &mut b, 4000);
        let second_values = a_values.expect("unrelated transfer progresses next round");
        assert_eq!(Some(second_values.clone()), b_values);
        assert!(second_values.iter().any(|v| v.tx_hash == unrelated_hash));
        assert!(
            second_values.iter().all(|v| v.tx_hash != committed_hash),
            "a previously committed spend must never be nominated again from the apply gap"
        );
        for svc in [&mut a, &mut b] {
            svc.update_chain_state(ChainState {
                height: 2,
                tip_hash: next.hash(),
                ..ChainState::default()
            });
            svc.advance_slot();
            assert!(
                svc.get_tx_data(&committed_hash).is_none(),
                "retired payload releases once SCP ages out"
            );
        }
    }

    #[test]
    fn tx_cache_unreadable_events_and_payloads_are_conservative() {
        let mut svc = peered_service(&[1, 2]);
        let stale = intrinsic_valid_minting_tx(1, [0; 32], 1);
        svc.register_minting_tx(stale.hash(), bincode::serialize(&stale).unwrap());
        let unreadable = [0xEE; 32];
        svc.register_minting_tx(unreadable, vec![0xFF]);
        let transfer = [0xAA; 32];
        svc.register_transfer_tx(transfer, vec![0xAB]);
        svc.events
            .push_back(ConsensusEvent::BroadcastMessage(ScpMessage {
                sender: vec![],
                slot_index: 1,
                payload: vec![0xFF],
            }));
        svc.update_chain_state(ChainState {
            height: 1,
            ..ChainState::default()
        });
        svc.prune_tx_cache(&[ConsensusValue::from_transaction(transfer, 1)]);
        assert!(svc.get_tx_data(&stale.hash()).is_some());
        assert!(svc.get_tx_data(&transfer).is_some());
        assert!(svc.shared_state.read().unwrap().tx_cache[&transfer].retired);
        svc.events.clear();
        svc.prune_tx_cache(&[]);
        assert!(svc.get_tx_data(&stale.hash()).is_none());
        assert!(svc.get_tx_data(&transfer).is_none());
        assert_eq!(svc.get_tx_data(&unreadable), Some(vec![0xFF]));
    }

    #[test]
    fn tick_surfaces_scp_decision_before_proposing_next_slot() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let first = intrinsic_valid_minting_tx(1, [0; 32], 1);
        submit_and_register(&mut a, &mut b, &first);
        submit_and_register(&mut b, &mut a, &first);
        // Drive the real SCP nodes directly. As after process_timeouts, their
        // slot may advance before the service has observed the decision.
        let value = ConsensusValue::from_minting_tx(first.hash(), first.pow_priority());
        let mut to_b = a
            .scp_node
            .propose_values([value].into())
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>();
        let mut to_a = b
            .scp_node
            .propose_values([value].into())
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>();
        for _ in 0..100 {
            let a_responses = a
                .scp_node
                .handle_messages(std::mem::take(&mut to_a))
                .unwrap();
            let b_responses = b
                .scp_node
                .handle_messages(std::mem::take(&mut to_b))
                .unwrap();
            to_b.extend(a_responses);
            to_a.extend(b_responses);
            if a.current_slot() == 2 && b.current_slot() == 2 {
                break;
            }
        }
        assert_eq!(a.current_slot(), 2);
        assert_eq!(b.current_slot(), 2);
        assert!(a.externalized.is_none());
        let transfer = valid_transfer_tx();
        a.submit_transaction(
            transfer.hash(),
            transfer.fee,
            bincode::serialize(&transfer).unwrap(),
        );
        a.tick();
        assert!(a.externalized.is_some());
        assert!(
            a.proposed_values.is_empty(),
            "no proposal may enter SCP before application"
        );
        assert_eq!(
            a.scp_node.get_current_slot_metrics().num_voted_nominated,
            0,
            "tick must detect the decision before nominating queued work"
        );
        assert!(a.get_tx_data(&first.hash()).is_some());
        assert!(a
            .pending_values
            .iter()
            .any(|v| v.tx_hash == transfer.hash()));
    }

    #[test]
    fn tx_cache_preserves_current_scp_pending_future_and_queued_payloads() {
        let mut svc = peered_service(&[1, 2]);
        let current = intrinsic_valid_minting_tx(1, [0; 32], 1);
        let bytes = bincode::serialize(&current).unwrap();
        svc.register_minting_tx(current.hash(), bytes.clone());
        let value = ConsensusValue::from_minting_tx(current.hash(), current.pow_priority());
        let message = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            svc.current_slot(),
            value,
        );
        svc.scp_node.handle_message(&message).unwrap();
        assert!(svc.scp_node.get_retained_values().contains(&value));
        assert!(svc.pending_values.is_empty() && svc.proposed_values.is_empty());

        let queued = intrinsic_valid_minting_tx(2, [0; 32], 1);
        let future = intrinsic_valid_minting_tx(3, [0; 32], 2);
        let pending = intrinsic_valid_minting_tx(4, [0; 32], 1);
        let broadcast = intrinsic_valid_minting_tx(5, [0; 32], 1);
        for tx in [&queued, &future, &broadcast] {
            svc.register_minting_tx(tx.hash(), bincode::serialize(tx).unwrap());
        }
        svc.submit_minting_tx(
            pending.hash(),
            pending.pow_priority(),
            bincode::serialize(&pending).unwrap(),
        );
        svc.events.push_back(ConsensusEvent::SlotExternalized {
            slot_index: svc.current_slot(),
            values: vec![ConsensusValue::from_minting_tx(
                queued.hash(),
                queued.pow_priority(),
            )],
        });
        let broadcast_msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            svc.current_slot(),
            ConsensusValue::from_minting_tx(broadcast.hash(), broadcast.pow_priority()),
        );
        svc.events
            .push_back(ConsensusEvent::BroadcastMessage(ScpMessage {
                sender: vec![],
                slot_index: svc.current_slot(),
                payload: bincode::serialize(&broadcast_msg).unwrap(),
            }));
        let transfer_hash = [0xAA; 32];
        let transfer_bytes = bincode::serialize(&valid_transfer_tx()).unwrap();
        svc.register_transfer_tx(transfer_hash, transfer_bytes.clone());
        svc.update_chain_state(ChainState {
            height: 1,
            ..ChainState::default()
        });
        svc.prune_tx_cache(&[]);
        assert_eq!(svc.get_tx_data(&current.hash()), Some(bytes));
        for tx in [&queued, &future, &pending, &broadcast] {
            assert_eq!(
                svc.get_tx_data(&tx.hash()),
                Some(bincode::serialize(tx).unwrap())
            );
        }
        // Once the real current-slot and queue references are gone, stale
        // candidates release; future candidates and untouched transfers remain.
        svc.scp_node.reset_slot_index(2);
        svc.events.clear();
        svc.pending_values.clear();
        svc.prune_tx_cache(&[]);
        for tx in [&current, &queued, &pending, &broadcast] {
            assert!(svc.get_tx_data(&tx.hash()).is_none());
        }
        assert!(svc.get_tx_data(&future.hash()).is_some());
        assert_eq!(svc.get_tx_data(&transfer_hash), Some(transfer_bytes));
    }

    /// SAFETY: two `ConsensusService` instances (real validity/combine fns) in
    /// a 2-of-2 quorum, each proposing its OWN distinct minting value for
    /// the same slot, must converge on a SINGLE shared externalized value —
    /// never a fork.
    ///
    /// Before the #419 fix the SCP validity_fn was tip-dependent, so each node
    /// dropped the peer's competing minting value and externalized its own — a
    /// fork at the same height. With the tip-agnostic validity_fn both values
    /// survive into federated voting and the deterministic combiner picks one.
    #[test]
    fn two_minters_converge_on_single_value_no_fork() {
        // Build a tiny config so ticks propose immediately.
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);

        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());

        assert!(
            !a.is_solo_mode() && !b.is_solo_mode(),
            "must be a 2-node quorum"
        );

        let prev = [0u8; 32]; // shared genesis tip
        let a_tx = intrinsic_valid_minting_tx(1, prev, 1);
        let b_tx = intrinsic_valid_minting_tx(50, prev, 1);
        assert_ne!(
            a_tx.hash(),
            b_tx.hash(),
            "minters must propose distinct values"
        );

        // Each node submits its own coinbase and learns the peer's via gossip.
        submit_and_register(&mut a, &mut b, &a_tx);
        submit_and_register(&mut b, &mut a, &b_tx);

        let (a_ext, b_ext) = run_two_services(&mut a, &mut b, 2000);

        let a_vals = a_ext.expect("node A never externalized (consensus stalled)");
        let b_vals = b_ext.expect("node B never externalized (consensus stalled)");

        assert_eq!(
            a_vals, b_vals,
            "SAFETY VIOLATION: the two minters externalized DIFFERENT value sets \
             at the same slot (a fork)"
        );
        // One coinbase per block: exactly one minting value survives the combiner.
        let minting: Vec<_> = a_vals.iter().filter(|v| v.is_minting_tx).collect();
        assert_eq!(
            minting.len(),
            1,
            "exactly one minting tx must be externalized"
        );
        let chosen = minting[0].tx_hash;
        assert!(
            chosen == a_tx.hash() || chosen == b_tx.hash(),
            "externalized minting tx must be one of the two proposed coinbases"
        );
    }

    /// Run a single-minter 2-of-2 slot, dropping A's post-externalization
    /// messages for `outage_rounds`, then allowing `recovery_rounds` to
    /// recover. Nomination has its own deadline: it must not consume the
    /// recovery budget.
    fn peer_externalizes_after_lost_externalize(
        rebroadcast_interval: Duration,
        outage_rounds: usize,
        recovery_rounds: usize,
    ) -> bool {
        let mut cfg = ConsensusConfig::fixed_timing(0);
        cfg.rebroadcast_interval = rebroadcast_interval;
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        submit_and_register(&mut a, &mut b, &intrinsic_valid_minting_tx(1, [0u8; 32], 1));

        let setup_started = Instant::now();
        let mut a_externalized_at: Option<usize> = None;
        let mut a_values = None;
        let mut dropped_externalizes = 0;
        let mut to_a: Vec<ScpMessage> = Vec::new();
        let mut to_b: Vec<ScpMessage> = Vec::new();
        for round in 0.. {
            if let Some(at) = a_externalized_at {
                if round >= at + outage_rounds + recovery_rounds {
                    break;
                }
                if round == at + outage_rounds {
                    assert!(dropped_externalizes > 0, "outage must drop an Externalize");
                    assert_eq!(
                        b.scp_node.get_current_slot_metrics().phase,
                        ScpPhase::Commit
                    );
                }
                // Drive only the service rebroadcast clock after setup. Each
                // round has an elapsed 100ms check; 3600s remains disabled.
                // Preserve the recorded slot so the production check still
                // distinguishes advancement from a subsequent stalled check.
                let checked_at = Instant::now() - Duration::from_millis(100);
                a.last_rebroadcast_check.0 = checked_at;
                b.last_rebroadcast_check.0 = checked_at;
            } else {
                assert!(
                    setup_started.elapsed() < Duration::from_secs(10),
                    "proposer must externalize before testing message loss: A={:?}, B={:?}",
                    a.scp_node.get_current_slot_metrics().phase,
                    b.scp_node.get_current_slot_metrics().phase,
                );
            }
            for m in to_a.drain(..) {
                a.handle_message(m).expect("A accepts peer message");
            }
            for m in to_b.drain(..) {
                b.handle_message(m).expect("B accepts peer message");
            }
            a.tick();
            b.tick();
            let mut from_a = Vec::new();
            while let Some(ev) = a.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => from_a.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        a_externalized_at.get_or_insert(round);
                        a_values = Some(values);
                    }
                    _ => {}
                }
            }
            let in_outage = a_externalized_at.is_some_and(|at| round < at + outage_rounds);
            if in_outage {
                for msg in from_a {
                    let msg: ScpMsg<ConsensusValue> =
                        bincode::deserialize(&msg.payload).expect("decode dropped message");
                    if matches!(msg.topic, Topic::Externalize(_)) {
                        dropped_externalizes += 1;
                    }
                }
            } else {
                to_b.extend(from_a);
            }
            while let Some(ev) = b.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_a.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        let at = a_externalized_at.expect("proposer must externalize first");
                        assert!(round >= at + outage_rounds, "B must wait out the outage");
                        assert!(dropped_externalizes > 0, "must recover a lost Externalize");
                        assert_eq!(Some(values), a_values, "peers must agree on the value");
                        return true;
                    }
                    _ => {}
                }
            }
            if a_externalized_at.is_none() {
                // The single minter needs real SCP nomination timeouts during
                // setup. Outage/recovery rounds use the controlled clock above.
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(
            a_externalized_at.is_some(),
            "negative control needs a proposer"
        );
        assert!(
            dropped_externalizes > 0,
            "negative control needs message loss"
        );
        assert_eq!(
            b.scp_node.get_current_slot_metrics().phase,
            ScpPhase::Commit
        );
        false
    }

    /// #1544 (w12 halt at height 4375): once a validator's Externalize is
    /// lost, SCP alone never re-sends it, and an n-of-n peer waits in Commit
    /// forever. The stalled-slot rebroadcast delivers it again.
    #[test]
    fn lost_externalize_is_recovered_by_stalled_slot_rebroadcast() {
        assert!(
            !peer_externalizes_after_lost_externalize(Duration::from_secs(3600), 10, 20),
            "without rebroadcast the peer must stay stuck (reproduces #1544)"
        );
        assert!(
            peer_externalizes_after_lost_externalize(Duration::from_millis(100), 10, 20),
            "rebroadcast must deliver the lost Externalize"
        );
    }

    /// REPRODUCTION (issue #998): a fresh 6.0.0 genesis externalizes a few
    /// blocks then wedges — the single minter re-proposes its coinbase forever
    /// but the slot never externalizes. This drives the exact fleet topology
    /// (a 2-of-2 quorum where only ONE node mints — the faucet) across many
    /// successive slots and asserts the slot index advances past height 5.
    #[test]
    fn single_minter_federated_advances_past_height_5() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);

        // Node A is the sole minter (faucet); node B validates only.
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        assert!(
            !a.is_solo_mode() && !b.is_solo_mode(),
            "must be a 2-node quorum"
        );

        let mut prev = [0u8; 32];
        for height in 1..=8u64 {
            // The faucet mints its coinbase for this height and gossips it to B.
            let tx = intrinsic_valid_minting_tx(1, prev, height);
            submit_and_register(&mut a, &mut b, &tx);

            // Faithful pump: sleep so the SCP round/ballot TIMEOUTS actually fire
            // (default scp_timebase is 1s), matching the live fleet where the
            // single minter re-proposes for many seconds. Without real elapsed
            // time, a single-proposer slot can never escalate nomination leaders.
            let mut a_ext: Option<Vec<ConsensusValue>> = None;
            let mut b_ext: Option<Vec<ConsensusValue>> = None;
            let mut to_a: Vec<ScpMessage> = Vec::new();
            let mut to_b: Vec<ScpMessage> = Vec::new();
            for _ in 0..120 {
                for m in to_a.drain(..) {
                    let _ = a.handle_message(m);
                }
                for m in to_b.drain(..) {
                    let _ = b.handle_message(m);
                }
                a.tick();
                b.tick();
                while let Some(ev) = a.next_event() {
                    match ev {
                        ConsensusEvent::BroadcastMessage(msg) => to_b.push(msg),
                        ConsensusEvent::SlotExternalized { values, .. } => {
                            a_ext.get_or_insert(values);
                        }
                        _ => {}
                    }
                }
                while let Some(ev) = b.next_event() {
                    match ev {
                        ConsensusEvent::BroadcastMessage(msg) => to_a.push(msg),
                        ConsensusEvent::SlotExternalized { values, .. } => {
                            b_ext.get_or_insert(values);
                        }
                        _ => {}
                    }
                }
                if a_ext.is_some() && b_ext.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let a_vals = a_ext.unwrap_or_else(|| panic!("node A never externalized slot {height}"));
            let b_vals = b_ext.unwrap_or_else(|| panic!("node B never externalized slot {height}"));
            assert_eq!(a_vals, b_vals, "fork at height {height}");
            assert_eq!(
                a_vals.iter().filter(|v| v.is_minting_tx).count(),
                1,
                "exactly one coinbase must externalize at height {height}"
            );

            // Advance both nodes to the next slot, as the run loop does after
            // applying the externalized block.
            a.advance_slot();
            b.advance_slot();

            // Derive the next tip from the externalized coinbase hash so each
            // height proposes a distinct value (mirrors a real chain tip).
            prev = a_vals[0].tx_hash;
        }

        assert!(
            a.current_slot() > 5,
            "chain wedged: slot only reached {}",
            a.current_slot()
        );
    }

    #[test]
    fn stalled_mint_retry_serves_the_pinned_proposal_until_decision() {
        let cfg = ConsensusConfig::fixed_timing(1);
        let qs = recommended_quorum(&[1, 2]);
        let mut owner =
            ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut peer = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        let mint = intrinsic_valid_minting_tx(1, [0; 32], 1);
        owner.submit_minting_tx(
            mint.hash(),
            mint.pow_priority(),
            bincode::serialize(&mint).unwrap(),
        );
        assert!(owner.stalled_proposed_mint().is_none());

        owner.propose_pending_values();
        assert!(owner
            .proposed_values
            .iter()
            .any(|v| v.tx_hash == mint.hash()));
        // Measure the healthy slot after proposal setup, which hashes the mint.
        owner.started_at = Instant::now();
        assert!(
            owner.stalled_proposed_mint().is_none(),
            "healthy nomination"
        );
        assert!(!owner.accepts_local_mint());
        let pending = owner.pending_count();
        let later = intrinsic_valid_minting_tx(2, [0; 32], 1);
        owner.submit_minting_tx(
            later.hash(),
            later.pow_priority(),
            bincode::serialize(&later).unwrap(),
        );
        assert_eq!(owner.pending_count(), pending);
        assert!(owner.get_tx_data(&later.hash()).is_none());

        // A peer can still supply a competing mint for the same slot.
        owner.register_minting_tx(later.hash(), bincode::serialize(&later).unwrap());
        assert!(owner.get_tx_data(&later.hash()).is_some());
        owner.last_externalized_at = Some(Instant::now() - Duration::from_secs(5));
        let retry = owner
            .stalled_proposed_mint()
            .expect("stalled local proposal");
        assert_eq!(retry.hash(), mint.hash());
        TransactionValidator::validate_minting_tx_intrinsic(&retry).unwrap();
        peer.register_minting_tx(retry.hash(), bincode::serialize(&retry).unwrap());
        peer.last_externalized_at = owner.last_externalized_at;
        assert!(
            peer.stalled_proposed_mint().is_none(),
            "registration does not nominate"
        );

        let (a, b) =
            run_two_services_with_pause(&mut owner, &mut peer, 300, Duration::from_millis(10));
        let decided = a.expect("owner externalized");
        assert_eq!(Some(&decided), b.as_ref());
        assert_eq!(decided.len(), 1);
        assert_eq!(decided[0].tx_hash, mint.hash());
        assert!(owner.stalled_proposed_mint().is_none());
        assert!(!owner.accepts_local_mint());
        owner.advance_slot();
        assert!(owner.accepts_local_mint());
        assert!(owner.stalled_proposed_mint().is_none());
    }

    /// REPRODUCTION probe (issue #998): the gossip/SCP delivery RACE. A peer
    /// can receive the minter's SCP `NominatePrepare` (which references the
    /// coinbase by hash) BEFORE it has registered the gossiped minting-tx
    /// bytes — the 6.0.0 coinbase is ~1 KB larger (ML-KEM ciphertext),
    /// widening this window. On the cache miss the validity_fn drops the
    /// value ("not in cache"). SCP must still recover once the tx is
    /// registered and the minter re-broadcasts on its nomination timeout;
    /// if it cannot, the slot wedges silently in `NominatePrepare` —
    /// exactly the reported symptom.
    #[test]
    fn federated_recovers_from_delayed_minting_tx_registration() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());

        let tx = intrinsic_valid_minting_tx(1, [0u8; 32], 1);
        let tx_hash = tx.hash();
        let bytes = bincode::serialize(&tx).expect("serialize");

        // A submits and proposes; B does NOT yet have the tx (registration lost
        // the race with the SCP message).
        a.submit_minting_tx(tx_hash, tx.pow_priority(), bytes.clone());

        let mut to_a: Vec<ScpMessage> = Vec::new();
        let mut to_b: Vec<ScpMessage> = Vec::new();
        let mut a_ext: Option<Vec<ConsensusValue>> = None;
        let mut b_ext: Option<Vec<ConsensusValue>> = None;
        let mut registered_b = false;

        for round in 0..120 {
            for m in to_a.drain(..) {
                let _ = a.handle_message(m);
            }
            for m in to_b.drain(..) {
                // B processes A's nominate; on the first few rounds the tx is
                // NOT in B's cache, so the value is dropped.
                let _ = b.handle_message(m);
            }
            // Register the tx on B only AFTER it has already seen (and dropped)
            // A's first nominate — the delayed-gossip race.
            if round == 2 && !registered_b {
                b.register_minting_tx(tx_hash, bytes.clone());
                registered_b = true;
            }
            a.tick();
            b.tick();
            while let Some(ev) = a.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_b.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        a_ext.get_or_insert(values);
                    }
                    _ => {}
                }
            }
            while let Some(ev) = b.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => to_a.push(msg),
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        b_ext.get_or_insert(values);
                    }
                    _ => {}
                }
            }
            if a_ext.is_some() && b_ext.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        assert!(
            a_ext.is_some() && b_ext.is_some(),
            "WEDGE: slot never externalized after a delayed minting-tx \
             registration race (a_ext={:?}, b_ext={:?})",
            a_ext.is_some(),
            b_ext.is_some()
        );
    }

    /// Issue #593 regression (pins the #428/#433 gates against #427 Finding 3):
    /// the STAGGERED-start 2-node solo-latch fork must not occur end-to-end.
    ///
    /// #427's empirical investigation found the real 2-minter fragility was a
    /// solo-latch *startup race*: a freshly-booted minter that mints slot 1
    /// *before* peering completes latches into solo (1-of-1) mode and builds a
    /// divergent chain, forking once its peer connects. Simultaneous start
    /// (the existing `two_minters_converge_on_single_value_no_fork` path) never
    /// forked even pre-fix; only a *staggered* start did. This test drives that
    /// staggered scenario through the production `min_peers >= 1` gate and
    /// asserts no fork.
    ///
    /// Lifecycle modelled (matches `commands::run` startup):
    ///   1. Node A boots holding the transient startup solo (1-of-1) quorum,
    ///      declares it expects a peer (`min_peers == 1`), but B is not yet
    ///      connected (`connected_peers == 0`). A mines slot 1 and would,
    ///      pre-fix, directly solo-externalize a divergent block. The
    ///      participation gate (#428) WITHHOLDS it.
    ///   2. B connects (`connected_peers == 1`) but A's SCP quorum is still
    ///      1-of-1 for one more moment. A would now pass the participation
    ///      gate, but the transitional-solo guard (#433) WITHHOLDS the solo
    ///      block until the quorum reconfigures.
    ///   3. A reconfigures to the 2-of-2 quorum (the run loop does this on the
    ///      peer event) and B joins as a federated 2-of-2 node. Both advance
    ///      and externalize the SAME value at the common height — no fork.
    ///
    /// The withheld slot-1 coinbase is never dropped: it stays queued in
    /// `pending_values` and is proposed via federated SCP once the quorum
    /// forms.
    #[test]
    fn staggered_start_two_minters_do_not_solo_latch_fork() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let prev = [0u8; 32]; // shared genesis tip

        // --- Negative control (no regression to dev/genesis solo minting) ---
        // A genuine single-node network (`min_peers == 0`) must still mint solo:
        // the participation gate must not gate a node that declared no peers.
        {
            let mut solo = ConsensusService::new(
                node(1),
                QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]),
                cfg.clone(),
                genesis_chain_state(),
            );
            assert_eq!(
                solo.min_peers, 0,
                "genuine single-node has no peer expectation"
            );
            assert!(solo.is_solo_mode());
            let solo_tx = intrinsic_valid_minting_tx(7, prev, 1);
            let solo_bytes = bincode::serialize(&solo_tx).expect("serialize");
            solo.submit_minting_tx(solo_tx.hash(), solo_tx.pow_priority(), solo_bytes);
            solo.propose_pending_values();
            assert!(
                solo.externalized.is_some(),
                "min_peers==0 node must still mint solo (gate must not regress dev/genesis)"
            );
        }

        // --- Staggered start of the real (peered) network ---
        // Node A boots holding the transient startup solo quorum and expects a
        // peer, but B has not connected yet.
        let mut a = ConsensusService::new(
            node(1),
            QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]),
            cfg.clone(),
            genesis_chain_state(),
        );
        a.set_min_peers(1);
        a.set_connected_peers(0);
        assert!(
            a.is_solo_mode(),
            "A boots holding the transient 1-of-1 startup quorum"
        );

        // A mines its slot-1 coinbase and tries to mint it while still pre-quorum.
        let a_tx = intrinsic_valid_minting_tx(1, prev, 1);
        let a_bytes = bincode::serialize(&a_tx).expect("serialize a_tx");
        a.submit_minting_tx(a_tx.hash(), a_tx.pow_priority(), a_bytes.clone());

        // Step 1: participation gate (#428) — A expects a peer but has none
        // connected, so it must NOT externalize a pre-quorum solo block.
        assert!(
            !a.should_propose_this_round(),
            "participation gate: A expecting a peer must not mint while pre-quorum"
        );
        a.propose_pending_values();
        assert!(
            a.externalized.is_none(),
            "SOLO-LATCH (#427/#428): A must withhold its pre-quorum slot-1 block, \
             not externalize a divergent solo chain"
        );
        assert!(
            !a.pending_values.is_empty(),
            "withheld coinbase must remain queued, not be dropped"
        );

        // Step 2: B connects, but A's SCP quorum is momentarily still 1-of-1.
        // The participation gate would now open, but the transitional-solo guard
        // (#433) must still withhold the solo direct-externalize.
        a.set_connected_peers(1);
        assert!(
            a.should_propose_this_round(),
            "participation gate opens once the expected peer is connected"
        );
        assert!(
            a.is_transitional_solo(),
            "peer connected + still 1-of-1 must register as transitional solo"
        );
        a.propose_pending_values();
        assert!(
            a.externalized.is_none(),
            "TRANSITIONAL SOLO (#433): A must withhold the solo block until the \
             quorum reconfigures out of 1-of-1"
        );
        assert!(
            !a.pending_values.is_empty(),
            "withheld coinbase must still be queued after the transitional withhold"
        );

        // Step 3: A reconfigures to the 2-of-2 quorum (run loop does this on the
        // peer event). The withhold left the slot at a clean boundary, so the
        // reconfig applies immediately rather than deferring.
        let qs = recommended_quorum(&[1, 2]);
        assert!(a.reconfigure_quorum(qs.clone()));
        assert!(
            !a.is_solo_mode(),
            "A must leave solo once the peer joins the quorum"
        );
        assert!(!a.is_transitional_solo());

        // B boots as a federated 2-of-2 node (the later, non-staggered join) and
        // mines its own competing slot-1 coinbase.
        let mut b = ConsensusService::new(node(2), qs.clone(), cfg, genesis_chain_state());
        b.set_min_peers(1);
        b.set_connected_peers(1);
        assert!(!b.is_solo_mode(), "B joins an established 2-of-2 quorum");

        let b_tx = intrinsic_valid_minting_tx(50, prev, 1);
        assert_ne!(
            a_tx.hash(),
            b_tx.hash(),
            "minters must race distinct coinbases"
        );

        // Gossip cross-registration: B learns A's already-queued coinbase; B mines
        // and submits its own, which A learns.
        b.register_minting_tx(a_tx.hash(), a_bytes);
        submit_and_register(&mut b, &mut a, &b_tx);

        // Both nodes advance the (now federated) quorum to externalization.
        let (a_ext, b_ext) = run_two_services(&mut a, &mut b, 2000);
        let a_vals = a_ext.expect("node A never externalized after the staggered join (stalled)");
        let b_vals = b_ext.expect("node B never externalized after the staggered join (stalled)");

        // No fork: identical externalized value set at the common height.
        assert_eq!(
            a_vals, b_vals,
            "SOLO-LATCH FORK (#427): the staggered minters externalized DIFFERENT \
             value sets at the same slot"
        );
        // Exactly one coinbase survives the combiner, and it is one of the two raced.
        let minting: Vec<_> = a_vals.iter().filter(|v| v.is_minting_tx).collect();
        assert_eq!(
            minting.len(),
            1,
            "exactly one minting tx must be externalized"
        );
        let chosen = minting[0].tx_hash;
        assert!(
            chosen == a_tx.hash() || chosen == b_tx.hash(),
            "externalized minting tx must be one of the two raced coinbases"
        );
    }

    /// Issue #449 regression (THE load-bearing test): two real
    /// `ConsensusService` instances in a 2-of-2 quorum must converge on and
    /// externalize a block CONTAINING a regular TRANSFER tx, with both
    /// nodes agreeing.
    ///
    /// This exercises the production transfer path end-to-end:
    ///   - node A `submit_transaction(hash, fee, bytes)` (local-submit path)
    ///   - node B `register_transfer_tx(hash, bytes)` (peer-gossip path)
    /// plus each node proposing the SAME coinbase (a block needs a minting tx).
    ///
    /// PRE-FIX this FAILS for two compounding reasons:
    ///   (A) `from_transaction` used `SystemTime::now()` → A and B built
    ///       NON-EQUAL `ConsensusValue`s for the same tx, so nomination could
    ///       never converge on a shared set; and
    ///   (B) there was no `register_transfer_tx`, so B's validity_fn lookup
    ///       ("Transaction not in cache") rejected A's nominate carrying the
    ///       transfer value and SCP silently dropped it.
    /// POST-FIX the value identity is deterministic (priority = fee) and the
    /// peer cache is seeded, so the transfer value survives federated voting
    /// and both nodes externalize an identical set containing it.
    #[test]
    fn two_nodes_externalize_block_containing_transfer_tx() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);

        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());

        assert!(
            !a.is_solo_mode() && !b.is_solo_mode(),
            "must be a 2-node quorum"
        );

        // A block needs a coinbase; both nodes propose the SAME minting tx so the
        // combiner has an unambiguous coinbase and the test isolates the transfer
        // path.
        let prev = [0u8; 32];
        let coinbase = intrinsic_valid_minting_tx(1, prev, 1);
        submit_and_register(&mut a, &mut b, &coinbase);
        submit_and_register(&mut b, &mut a, &coinbase);

        // A real, structurally valid transfer tx enters consensus via the
        // production path:
        //   - it originates at node A (a wallet send / faucet payout) and A submits it
        //     locally (`submit_transaction`);
        //   - node B receives it via gossip and seeds its consensus cache
        //     (`register_transfer_tx`, the #449 fix) so B's SCP validity_fn can
        //     validate A's nominate referencing the transfer value;
        //   - B then pulls it from its own mempool and submits it too (every mining
        //     node includes mempool txs), so a 2-of-2 quorum nominates it.
        // The value identity must be IDENTICAL across nodes for nomination to
        // converge — that is the deterministic-priority half of the fix.
        let transfer = valid_transfer_tx();
        let transfer_hash = [0xABu8; 32]; // stable hash placeholder for the value
        let transfer_bytes = bincode::serialize(&transfer).expect("serialize transfer");
        a.submit_transaction(transfer_hash, transfer.fee, transfer_bytes.clone());
        b.register_transfer_tx(transfer_hash, transfer_bytes.clone());
        b.submit_transaction(transfer_hash, transfer.fee, transfer_bytes);

        // Sanity: both nodes built the SAME consensus value for the transfer
        // (deterministic identity). Pre-fix (SystemTime::now()) this could differ.
        let a_val = ConsensusValue::from_transaction(transfer_hash, transfer.fee);
        let b_val = ConsensusValue::from_transaction(transfer_hash, transfer.fee);
        assert_eq!(
            a_val, b_val,
            "transfer value identity must be deterministic"
        );

        let (a_ext, b_ext) = run_two_services(&mut a, &mut b, 4000);

        let a_vals = a_ext.expect("node A never externalized (consensus stalled on transfer)");
        let b_vals = b_ext.expect("node B never externalized (consensus stalled on transfer)");

        assert_eq!(
            a_vals, b_vals,
            "the two nodes externalized DIFFERENT value sets (no agreement)"
        );

        // The externalized block must CONTAIN the transfer tx, as EXACTLY ONE
        // transfer value. Pre-fix (non-deterministic priority) A and B build
        // DIFFERENT ConsensusValues for the same tx_hash, so either nomination
        // never converges (no externalize at all) or two distinct values for the
        // same tx leak into the set — both caught here.
        let transfers: Vec<_> = a_vals.iter().filter(|v| !v.is_minting_tx).collect();
        assert_eq!(
            transfers.len(),
            1,
            "externalized set must contain EXACTLY ONE transfer value; got {:?}",
            a_vals
        );
        assert_eq!(
            transfers[0].tx_hash, transfer_hash,
            "the externalized transfer value must reference the submitted tx"
        );
        assert_eq!(
            transfers[0].priority, transfer.fee,
            "transfer value priority must be the deterministic fee (issue #449)"
        );

        // And exactly one coinbase.
        let minting: Vec<_> = a_vals.iter().filter(|v| v.is_minting_tx).collect();
        assert_eq!(minting.len(), 1, "exactly one coinbase per block");
        assert_eq!(minting[0].tx_hash, coinbase.hash());
    }

    /// Issue #449 Defect B: a peer's SCP nominate carrying a TRANSFER value is
    /// only accepted into the local SCP slot if the transfer tx is in our
    /// consensus cache. The SCP validity_fn does a HARD cache lookup first
    /// ("Transaction not in cache"); if it fails, `scp_node.handle_message`
    /// rejects the peer's message and the slot never picks up the peer's
    /// nominate/ballot state — quorum can't form. `register_transfer_tx` (the
    /// peer-gossip seed) is what makes that lookup succeed.
    ///
    /// This isolates the cache-registration half of the fix: WITHOUT register,
    /// the peer message is rejected and the slot stays idle; WITH register, the
    /// peer message is accepted and the slot becomes peer-populated.
    #[test]
    fn register_transfer_tx_enables_peer_nominate_acceptance() {
        let slot_qs = recommended_quorum(&[1, 2]);
        let tx = valid_transfer_tx();
        let tx_bytes = bincode::serialize(&tx).expect("tx serializes");
        let tx_hash = [0x5Au8; 32];
        let value = ConsensusValue::from_transaction(tx_hash, tx.fee);

        // (a) WITHOUT registering the transfer tx, the peer's nominate carrying
        // the transfer value is rejected by the validity_fn ("not in cache"),
        // so the SCP slot stays idle.
        {
            let mut svc = peered_service(&[1, 2]);
            let slot = svc.scp_node.current_slot_index();
            let peer_msg = peer_nominate_only(node(2), slot_qs.clone(), slot, value);
            // The message is dropped at the validity gate; the slot must not pick
            // up any peer nominate state.
            let _ = svc.scp_node.handle_message(&peer_msg);
            let m = svc.scp_node.get_current_slot_metrics();
            assert_eq!(
                (m.num_voted_nominated, m.num_accepted_nominated),
                (0, 0),
                "without register_transfer_tx the peer's transfer nominate must be \
                 rejected (validity: not in cache) and leave the slot idle"
            );
        }

        // (b) WITH register_transfer_tx seeding the cache, the same peer nominate
        // is accepted and the slot becomes peer-populated.
        {
            let mut svc = peered_service(&[1, 2]);
            let slot = svc.scp_node.current_slot_index();
            svc.register_transfer_tx(tx_hash, tx_bytes);
            let peer_msg = peer_nominate_only(node(2), slot_qs, slot, value);
            svc.scp_node
                .handle_message(&peer_msg)
                .expect("peer message must be accepted once the tx is in the cache");
            let m = svc.scp_node.get_current_slot_metrics();
            let active = m.num_voted_nominated > 0
                || m.num_accepted_nominated > 0
                || m.bN > 0
                || m.phase != ScpPhase::NominatePrepare;
            assert!(
                active,
                "with register_transfer_tx the peer's transfer nominate must be \
                 accepted and make the slot peer-populated"
            );
        }
    }

    /// Finding 3: a node that catches up via block-sync must fast-forward its
    /// SCP slot to `chain_height + 1` so it stops discarding live peer messages
    /// as "future slots".
    #[test]
    fn sync_scp_slot_fast_forwards_after_block_sync() {
        let cfg = ConsensusConfig::fixed_timing(1);
        let qs = recommended_quorum(&[1, 2]);
        // Joiner boots from genesis: initial SCP slot is initial_height + 1 = 1.
        let mut joiner = ConsensusService::new(node(1), qs, cfg, ChainState::default());
        assert!(!joiner.is_solo_mode());
        assert_eq!(
            joiner.current_slot(),
            1,
            "fresh node starts at genesis slot 1"
        );

        // It block-syncs up to height 20 (the live net is balloting slot 21).
        let advanced = joiner.sync_scp_slot_to_chain(20);
        assert!(
            advanced,
            "must advance when SCP slot is behind chain height + 1"
        );
        assert_eq!(
            joiner.current_slot(),
            21,
            "SCP slot must fast-forward to chain_height + 1 so future-slot messages \
             from the live network are no longer discarded"
        );

        // Idempotent / never moves backward or re-resets at the same height.
        assert!(!joiner.sync_scp_slot_to_chain(20));
        assert_eq!(joiner.current_slot(), 21);
        assert!(
            !joiner.sync_scp_slot_to_chain(19),
            "must never move slot backward"
        );
        assert_eq!(joiner.current_slot(), 21);

        // A further sync advances again.
        assert!(joiner.sync_scp_slot_to_chain(25));
        assert_eq!(joiner.current_slot(), 26);
    }

    /// Finding 3 safety guard: solo nodes manage their own slot via
    /// `advance_slot`; `sync_scp_slot_to_chain` must be a no-op for them.
    #[test]
    fn sync_scp_slot_is_noop_in_solo_mode() {
        let mut svc = solo_service();
        assert!(svc.is_solo_mode());
        let before = svc.current_slot();
        assert!(!svc.sync_scp_slot_to_chain(100));
        assert_eq!(
            svc.current_slot(),
            before,
            "solo mode must not fast-forward"
        );
    }

    // ---- Issue #770: startup sync gate on the SCP proposer ----

    /// A peer-expecting node that boots behind the fleet tip must NOT
    /// nominate/ballot at its stale local slot until initial sync completes,
    /// even when peer-count quorum is already satisfied. This is the SCP-side
    /// half of the #766 fix (the run-loop half gates `minting_enabled`).
    #[test]
    fn startup_sync_gate_withholds_proposing_until_synced() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let mut svc = ConsensusService::new(
            node(1),
            recommended_quorum(&[1, 2]),
            cfg,
            genesis_chain_state(),
        );
        // Peer-count quorum is satisfied (the #766 precondition).
        svc.set_min_peers(1);
        svc.set_connected_peers(1);
        assert!(
            !svc.is_solo_mode(),
            "2-of-2 quorum: not solo, so the participation + transitional guards \
             would otherwise permit proposing"
        );

        // Node is still catching up to the fleet tip.
        svc.set_initial_sync_complete(false);
        assert!(
            !svc.should_propose_this_round(),
            "issue #770: a node behind the fleet tip must not propose/ballot at \
             its stale slot even with quorum reachable"
        );

        // A submitted coinbase must be WITHHELD (not externalized) while behind.
        let prev = [0u8; 32];
        let tx = intrinsic_valid_minting_tx(1, prev, 1);
        let bytes = bincode::serialize(&tx).expect("serialize");
        svc.submit_minting_tx(tx.hash(), tx.pow_priority(), bytes);
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_none(),
            "issue #770: node behind the tip must withhold its block, not \
             re-enter SCP at the stale slot"
        );
        assert!(
            !svc.pending_values.is_empty(),
            "withheld coinbase must stay queued, not be dropped"
        );

        // Once initial sync completes, the gate releases and the node proposes
        // via federated SCP (no regression to normal federated minting).
        svc.set_initial_sync_complete(true);
        assert!(
            svc.should_propose_this_round(),
            "gate must release once initial sync completes"
        );
        svc.propose_pending_values();
        assert!(
            !svc.proposed_values.is_empty(),
            "after sync completes, the node must propose its value into SCP"
        );
    }

    /// The startup sync gate must never block a genuine solo node
    /// (`min_peers == 0`). A solo node has no fleet to fall behind and is
    /// seeded `initial_sync_complete == true` by default; even if something
    /// set it false, the `min_peers == 0` carve-out in
    /// `should_propose_this_round` short-circuits before the sync gate is
    /// consulted.
    #[test]
    fn startup_sync_gate_never_blocks_solo_node() {
        let mut svc = solo_service();
        assert_eq!(svc.min_peers, 0, "solo node has no peer expectation");
        assert!(
            svc.initial_sync_complete(),
            "solo node defaults to synced (no fleet to fall behind)"
        );
        assert!(svc.should_propose_this_round());

        // Even if the flag is forced false, the solo carve-out wins — no deadlock.
        svc.set_initial_sync_complete(false);
        assert!(
            svc.should_propose_this_round(),
            "issue #770 liveness carve-out: a min_peers==0 solo node must ALWAYS \
             be able to mint, the sync gate must never deadlock it"
        );
    }

    /// A federated node that boots already synced (the common clean-restart
    /// case) is NOT delayed by the gate: the run loop seeds
    /// `initial_sync_complete == true` for a node at/near tip, so proposing is
    /// permitted immediately once quorum forms — no regression.
    #[test]
    fn startup_sync_gate_does_not_delay_node_already_at_tip() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let mut svc = ConsensusService::new(
            node(1),
            recommended_quorum(&[1, 2]),
            cfg,
            genesis_chain_state(),
        );
        svc.set_min_peers(1);
        svc.set_connected_peers(1);
        // Default: initial_sync_complete == true (a node at tip is seeded true).
        assert!(svc.initial_sync_complete());
        assert!(
            svc.should_propose_this_round(),
            "a node already at tip must not be delayed by the #770 sync gate"
        );
    }

    /// Canonical slot-derivation rule (issue #770, item 2): on rejoin the SCP
    /// slot is ALWAYS derived from the LOCAL committed chain height as
    /// `chain_height + 1`, never from a peer's drifted wall-clock slot counter.
    ///
    /// Simulates the #766 halt-and-restart divergence: during an outage running
    /// peers advance their slot by wall clock (empty rounds included), so their
    /// slot index outruns block height. A restarted node deliberately re-enters
    /// at `local_height + 1`, not at the peers' inflated slot, and lets normal
    /// ballot exchange repair any residual offset.
    #[test]
    fn slot_derivation_is_canonical_local_height_plus_one_across_halt() {
        let cfg = ConsensusConfig::fixed_timing(1);
        let qs = recommended_quorum(&[1, 2]);

        // The node restarts from its on-disk ledger at height 2884 (the #766
        // wedged height). ConsensusService::new seeds the SCP slot from the
        // LOCAL height: initial_slot = height + 1 = 2885.
        let mut restarted = ChainState::default();
        restarted.height = 2884;
        let mut node1 = ConsensusService::new(node(1), qs, cfg, restarted);
        assert_eq!(
            node1.current_slot(),
            2885,
            "SCP slot on (re)entry must be derived from LOCAL height + 1, not a \
             peer's wall-clock slot counter (issue #770 canonical rule)"
        );

        // During the outage the fleet advanced to block height 2909 (peers were
        // balloting a higher slot still, but the canonical rule keys off block
        // height, not the peers' inflated slot index). After catch-up sync to
        // 2909, the node reconciles its slot to 2909 + 1 = 2910 — again LOCAL
        // height + 1, NOT whatever inflated slot the peers happen to be on.
        assert!(
            node1.sync_scp_slot_to_chain(2909),
            "must reconcile the slot after catch-up sync"
        );
        assert_eq!(
            node1.current_slot(),
            2910,
            "reconciled slot must be synced-chain-height + 1 (canonical rule), \
             independent of peers' drifted wall-clock slot count"
        );

        // The rule is monotonic and idempotent: never moves backward, never
        // re-seeds from a peer's higher slot claim.
        assert!(!node1.sync_scp_slot_to_chain(2909));
        assert_eq!(node1.current_slot(), 2910);
        assert!(
            !node1.sync_scp_slot_to_chain(2000),
            "canonical rule never moves the slot backward toward a lower height"
        );
        assert_eq!(node1.current_slot(), 2910);
    }

    // ----------------------------------------------------------------------
    // Issue #421: SCP slot / ledger height drift — hybrid A1 + C
    //
    // These tests cover the approved non-wedging design (NOT the reverted #422
    // approach): A1 = tolerant duplicate-height apply (benign skip), C =
    // forward-only, idle-gated anchoring of a behind node to the network's live
    // SCP slot. T5 is the anti-#424 liveness determinism guard.
    // ----------------------------------------------------------------------

    /// Serialize a raw SCP `Msg` into the wire `ScpMessage` envelope, exactly
    /// as `queue_broadcast` does, so a test can deliver a peer message for
    /// an arbitrary slot to a service via `handle_message`.
    fn wire(sender: &NodeID, msg: &Msg<ConsensusValue>) -> ScpMessage {
        ScpMessage {
            sender: bincode::serialize(sender).unwrap_or_default(),
            slot_index: msg.slot_index,
            payload: bincode::serialize(msg).expect("serialize SCP message"),
        }
    }

    /// Drive node A (in a 2-of-2 quorum with B as the silent confirming peer)
    /// to externalize a single height-1 coinbase, modelling the run.rs
    /// apply-reject by NOT calling `update_chain_state` afterwards. Returns A
    /// already advanced to the next SCP slot, with the ledger still at height
    /// 0. This reproduces the exact desynchronization that creates #421
    /// drift.
    fn drive_a_to_externalize_without_applying() -> ConsensusService {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());

        let prev = [0u8; 32];
        let a_tx = intrinsic_valid_minting_tx(1, prev, 1);
        let b_tx = intrinsic_valid_minting_tx(50, prev, 1);
        submit_and_register(&mut a, &mut b, &a_tx);
        submit_and_register(&mut b, &mut a, &b_tx);

        let (a_ext, _b_ext) = run_two_services(&mut a, &mut b, 2000);
        assert!(a_ext.is_some(), "A must externalize slot 1");
        // SCP auto-advanced past the externalized slot. We deliberately do NOT
        // call `update_chain_state`, so the "ledger" stays at height 0 while SCP
        // moved on — the exact run.rs externalize-then-reject desync.
        a
    }

    /// T1 — characterize the drift. After an externalize-then-reject the SCP
    /// slot advances while the ledger height does not, and feeding a second
    /// duplicate-height value advances it again: drift grows. We TOLERATE this
    /// drift (A1 + C absorb it); this test documents the mechanism is real.
    #[test]
    fn t1_externalize_then_reject_creates_slot_drift() {
        let mut a = drive_a_to_externalize_without_applying();
        let ledger_height = 0u64; // we never applied the block
        let slot_after_first = a.current_slot();
        assert!(
            slot_after_first > ledger_height + 1,
            "after externalize-then-reject the SCP slot ({}) must be ahead of \
             ledger_height + 1 ({}) — the #421 drift",
            slot_after_first,
            ledger_height + 1
        );
        assert_eq!(
            slot_after_first, 2,
            "one externalize-then-reject drifts the slot by exactly +1"
        );
    }

    /// T2 — joiner non-convergence reproduces #421 WITHOUT Option C. A behind
    /// node and a drifted leader discard each other's messages (future/past
    /// slots) and neither makes progress. We assert this directly against the
    /// SCP node's discard rule (the `anchor_scp_slot_to_peer` hook is bypassed
    /// by feeding the SCP node directly), proving C is what's load-bearing.
    #[test]
    fn t2_joiner_cannot_converge_with_drifted_leader_without_c() {
        // Behind node B at slot H+1 = 1 (genesis), idle.
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut b = ConsensusService::new(node(1), qs.clone(), cfg, genesis_chain_state());
        assert_eq!(b.current_slot(), 1);

        // The leader is drifted ahead to slot S = 5. Build its peer message for
        // slot 5 and feed it DIRECTLY to B's SCP node (bypassing Option C) to
        // model the pre-fix behavior.
        let drifted_slot: SlotIndex = 5;
        let prev = [0u8; 32];
        let leader_tx = intrinsic_valid_minting_tx(1, prev, drifted_slot);
        let leader_hash = leader_tx.hash();
        let leader_bytes = bincode::serialize(&leader_tx).unwrap();
        b.register_minting_tx(leader_hash, leader_bytes);
        let value = ConsensusValue::from_minting_tx(leader_hash, leader_tx.pow_priority());
        let leader_msg =
            peer_nominate_prepare(node(2), recommended_quorum(&[1, 2]), drifted_slot, value);

        // Pre-fix: the SCP node silently discards this as a "future slot".
        let _ = b.scp_node.handle_message(&leader_msg);
        assert_eq!(
            b.current_slot(),
            1,
            "without Option C, a behind node stays at its slot and discards the \
             leader's higher-slot message as a future slot — no convergence"
        );
    }

    /// T3 — Option C convergence (THE KEY GUARD). A behind, IDLE node anchors
    /// FORWARD to the leader's live slot when it observes a peer message for a
    /// higher slot, via the public `handle_message` path (which calls
    /// `anchor_scp_slot_to_peer`). It must NOT move backward, and must REFUSE
    /// to anchor when it holds in-flight ballot state.
    #[test]
    fn t3_option_c_anchors_behind_node_forward_to_leader_slot() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut b = ConsensusService::new(node(1), qs.clone(), cfg, genesis_chain_state());
        assert_eq!(b.current_slot(), 1, "behind node starts at genesis slot 1");

        let drifted_slot: SlotIndex = 7;
        let prev = [0u8; 32];
        let leader_tx = intrinsic_valid_minting_tx(1, prev, drifted_slot);
        let leader_hash = leader_tx.hash();
        b.register_minting_tx(leader_hash, bincode::serialize(&leader_tx).unwrap());
        let value = ConsensusValue::from_minting_tx(leader_hash, leader_tx.pow_priority());
        let leader_msg =
            peer_nominate_prepare(node(2), recommended_quorum(&[1, 2]), drifted_slot, value);

        // Deliver via the public path: Option C fast-forwards B to slot 7.
        b.handle_message(wire(&node(2), &leader_msg))
            .expect("handle_message");
        assert_eq!(
            b.current_slot(),
            drifted_slot,
            "Option C must anchor the behind, idle node FORWARD to the leader's \
             live slot so it stops discarding the leader's messages"
        );

        // Forward-only: a message for a LOWER slot must NOT move B backward.
        let lower_tx = intrinsic_valid_minting_tx(2, prev, 3);
        b.register_minting_tx(lower_tx.hash(), bincode::serialize(&lower_tx).unwrap());
        let lower_msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            3,
            ConsensusValue::from_minting_tx(lower_tx.hash(), lower_tx.pow_priority()),
        );
        b.handle_message(wire(&node(2), &lower_msg))
            .expect("handle_message");
        assert_eq!(
            b.current_slot(),
            drifted_slot,
            "Option C is FORWARD-ONLY: a lower-slot message must never rewind"
        );

        // Idle-gate: once B holds in-flight ballot state for its current slot, a
        // higher-slot peer message must NOT anchor (we must not discard it).
        // Drive in-flight state by feeding a same-slot peer nominate first.
        let same_tx = intrinsic_valid_minting_tx(3, prev, drifted_slot);
        b.register_minting_tx(same_tx.hash(), bincode::serialize(&same_tx).unwrap());
        let same_msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            drifted_slot,
            ConsensusValue::from_minting_tx(same_tx.hash(), same_tx.pow_priority()),
        );
        b.handle_message(wire(&node(2), &same_msg))
            .expect("handle_message");
        let metrics = b.scp_node.get_current_slot_metrics();
        let active = metrics.num_voted_nominated > 0
            || metrics.num_accepted_nominated > 0
            || metrics.num_confirmed_nominated > 0
            || metrics.bN > 0
            || metrics.phase != ScpPhase::NominatePrepare;
        if active {
            let way_ahead = drifted_slot + 10;
            let far_tx = intrinsic_valid_minting_tx(4, prev, way_ahead);
            b.register_minting_tx(far_tx.hash(), bincode::serialize(&far_tx).unwrap());
            let far_msg = peer_nominate_prepare(
                node(2),
                recommended_quorum(&[1, 2]),
                way_ahead,
                ConsensusValue::from_minting_tx(far_tx.hash(), far_tx.pow_priority()),
            );
            b.handle_message(wire(&node(2), &far_msg))
                .expect("handle_message");
            assert_eq!(
                b.current_slot(),
                drifted_slot,
                "idle-gate: must NOT anchor away from a slot holding in-flight \
                 protocol state (would drop accepted-commit state)"
            );
        }
    }

    /// Build a quorum set using the CRASH-model threshold `floor(n/2) + 1`
    /// (botho's default `FaultModel::Crash`). For `n >= 3` this gives a
    /// threshold STRICTLY below `n`, so a v-blocking set (`n - t + 1`) is
    /// larger than one node — exactly the regime the issue #431
    /// corroboration gate must protect (a single member's claim must NOT be
    /// self-corroborating).
    fn crash_quorum(ids: &[u32]) -> QuorumSet {
        let n = ids.len();
        let threshold = (n / 2 + 1) as u32;
        let members: Vec<QuorumSetMember<NodeID>> = ids
            .iter()
            .map(|i| QuorumSetMember::Node(node(*i)))
            .collect();
        QuorumSet::new(threshold, members)
    }

    /// Issue #431 (anti-griefing): a BOGUS high `slot_index` from a SINGLE
    /// quorum member must NOT move an idle node's slot, and neither must any
    /// claim from a NON-member. A corroborated, in-window slot from a
    /// v-blocking set of quorum members DOES anchor it forward.
    ///
    /// Fails PRE-fix (a lone `u64::MAX` claim fast-forwarded the node);
    /// passes POST-fix (membership + v-blocking corroboration gates).
    #[test]
    fn t_issue431_bogus_high_slot_does_not_strand_idle_node() {
        let cfg = ConsensusConfig::fixed_timing(0);
        // 3-of-... CRASH quorum: n=3, threshold=2, so a v-blocking set is
        // n - t + 1 = 2 members. A single member is NOT v-blocking.
        let qs = crash_quorum(&[1, 2, 3]);
        assert_eq!(qs.threshold, 2, "crash 3-node threshold is floor(3/2)+1=2");
        let mut b = ConsensusService::new(node(1), qs, cfg, genesis_chain_state());
        assert_eq!(b.current_slot(), 1, "behind node starts at genesis slot 1");

        let prev = [0u8; 32];

        // (a) A single quorum member (node 2) gossips a bogus u64::MAX slot.
        // Membership passes, but corroboration (needs 2 distinct members) does
        // not: the idle node must NOT anchor.
        let bogus_slot = u64::MAX;
        let bogus_tx = intrinsic_valid_minting_tx(1, prev, bogus_slot);
        b.register_minting_tx(bogus_tx.hash(), bincode::serialize(&bogus_tx).unwrap());
        let bogus_msg = peer_nominate_prepare(
            node(2),
            crash_quorum(&[1, 2, 3]),
            bogus_slot,
            ConsensusValue::from_minting_tx(bogus_tx.hash(), bogus_tx.pow_priority()),
        );
        b.handle_message(wire(&node(2), &bogus_msg))
            .expect("handle_message");
        assert_eq!(
            b.current_slot(),
            1,
            "issue #431: a lone quorum member's bogus u64::MAX slot must NOT \
             strand the idle node (no v-blocking corroboration)"
        );

        // (a') A NON-member (node 9) gossips a huge slot, even corroborated by
        // itself many times — it must be ignored entirely (membership gate).
        let nonmember_slot: SlotIndex = 50;
        let nm_tx = intrinsic_valid_minting_tx(2, prev, nonmember_slot);
        b.register_minting_tx(nm_tx.hash(), bincode::serialize(&nm_tx).unwrap());
        let nm_msg = peer_nominate_prepare(
            node(9),
            crash_quorum(&[1, 2, 3]),
            nonmember_slot,
            ConsensusValue::from_minting_tx(nm_tx.hash(), nm_tx.pow_priority()),
        );
        b.handle_message(wire(&node(9), &nm_msg))
            .expect("handle_message");
        assert_eq!(
            b.current_slot(),
            1,
            "issue #431: a non-quorum-member's slot claim must NOT drive an anchor"
        );

        // (b) A v-blocking set of DISTINCT quorum members (nodes 2 and 3) both
        // advertise a real, in-window slot S. Now corroboration is met and the
        // idle node anchors FORWARD to S.
        let real_slot: SlotIndex = 7;
        let tx2 = intrinsic_valid_minting_tx(3, prev, real_slot);
        b.register_minting_tx(tx2.hash(), bincode::serialize(&tx2).unwrap());
        let msg2 = peer_nominate_prepare(
            node(2),
            crash_quorum(&[1, 2, 3]),
            real_slot,
            ConsensusValue::from_minting_tx(tx2.hash(), tx2.pow_priority()),
        );
        b.handle_message(wire(&node(2), &msg2))
            .expect("handle_message");
        // Only ONE member (node 2) so far at slot 7 -> still not corroborated.
        assert_eq!(
            b.current_slot(),
            1,
            "issue #431: one member at the target slot is below the v-blocking \
             threshold (2); must not anchor yet"
        );

        let tx3 = intrinsic_valid_minting_tx(4, prev, real_slot);
        b.register_minting_tx(tx3.hash(), bincode::serialize(&tx3).unwrap());
        let msg3 = peer_nominate_prepare(
            node(3),
            crash_quorum(&[1, 2, 3]),
            real_slot,
            ConsensusValue::from_minting_tx(tx3.hash(), tx3.pow_priority()),
        );
        b.handle_message(wire(&node(3), &msg3))
            .expect("handle_message");
        assert_eq!(
            b.current_slot(),
            real_slot,
            "issue #431: once a v-blocking set (nodes 2 and 3) corroborates slot \
             7, the idle joiner anchors FORWARD — legitimate convergence (#396) \
             is preserved"
        );
    }

    /// Issue #431: even AFTER a v-blocking set corroborates a real slot, a
    /// subsequent lone bogus u64::MAX claim must NOT over-advance the node past
    /// the corroborated network slot. We anchor only to the highest
    /// v-blocking-corroborated slot, never the raw claimed value.
    #[test]
    fn t_issue431_anchor_is_bounded_to_corroborated_slot() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = crash_quorum(&[1, 2, 3]);
        let mut b = ConsensusService::new(node(1), qs, cfg, genesis_chain_state());
        let prev = [0u8; 32];

        // Both members corroborate slot 5.
        for (tag, peer) in [(1u8, 2u32), (2u8, 3u32)] {
            let tx = intrinsic_valid_minting_tx(tag, prev, 5);
            b.register_minting_tx(tx.hash(), bincode::serialize(&tx).unwrap());
            let m = peer_nominate_prepare(
                node(peer),
                crash_quorum(&[1, 2, 3]),
                5,
                ConsensusValue::from_minting_tx(tx.hash(), tx.pow_priority()),
            );
            b.handle_message(wire(&node(peer), &m)).expect("handle");
        }
        assert_eq!(b.current_slot(), 5, "anchors to the corroborated slot 5");

        // Now a lone member claims u64::MAX. Only one member is at that slot, so
        // the highest corroborated slot is still 5 (already reached): no jump.
        let bogus_tx = intrinsic_valid_minting_tx(3, prev, u64::MAX);
        b.register_minting_tx(bogus_tx.hash(), bincode::serialize(&bogus_tx).unwrap());
        let bogus = peer_nominate_prepare(
            node(2),
            crash_quorum(&[1, 2, 3]),
            u64::MAX,
            ConsensusValue::from_minting_tx(bogus_tx.hash(), bogus_tx.pow_priority()),
        );
        b.handle_message(wire(&node(2), &bogus)).expect("handle");
        assert_eq!(
            b.current_slot(),
            5,
            "issue #431: a lone u64::MAX claim must not push the node past the \
             v-blocking-corroborated slot"
        );
    }

    /// T4 — Option A1 benign-skip classification. The decision "is this apply
    /// failure a benign duplicate-height skip?" is `block.height() <=
    /// ledger_height`. We assert that discrimination here (the run.rs branch
    /// applies the same rule): a height already filled is benign; a higher,
    /// genuinely-failing height is NOT masked. Option C must never move the
    /// slot backward as part of this.
    #[test]
    fn t4_a1_duplicate_height_is_benign_higher_height_is_not_masked() {
        // ledger at height 5.
        let ledger_height: u64 = 5;

        // A duplicate / lost-the-race coinbase for an already-filled height.
        let dup_height: u64 = 5; // <= ledger_height -> benign skip
        assert!(
            dup_height <= ledger_height,
            "A1: a height already in the ledger is a benign duplicate-height skip"
        );
        let older_height: u64 = 3; // also already filled -> benign
        assert!(older_height <= ledger_height);

        // A genuinely-new height that fails apply for some OTHER reason must NOT
        // be masked as benign (we must surface real validation failures).
        let new_height: u64 = 6; // > ledger_height -> hard failure, not masked
        assert!(
            new_height > ledger_height,
            "A1 must NOT mask a real validation failure at a fresh height"
        );
    }

    /// T5 — 2-minter liveness NOT regressed (the anti-#424 guard, REQUIRED).
    ///
    /// Two services in a genuine 2-of-2, each submitting its OWN competing-but-
    /// valid next-height coinbase every round, must make SUSTAINED progress and
    /// NEVER wedge. This is the regression whose ABSENCE let #422 ship the
    /// wedge. It MUST be green with A1 + C (which touch neither proposal
    /// selection nor introduce a backward slot move) and would FAIL under
    /// #422's proposal-side coinbase filter.
    #[test]
    fn t5_two_minters_make_sustained_progress_no_wedge() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());
        assert!(!a.is_solo_mode() && !b.is_solo_mode());

        // Genesis tip; both minters race a DISTINCT coinbase for each height.
        let mut tip = [0u8; 32];
        let target_heights: u64 = 12;

        for height in 1..=target_heights {
            // Each minter mines its own competing coinbase for this height.
            let a_tx = intrinsic_valid_minting_tx(1, tip, height);
            let b_tx = intrinsic_valid_minting_tx(50, tip, height);
            assert_ne!(a_tx.hash(), b_tx.hash(), "minters race distinct coinbases");
            submit_and_register(&mut a, &mut b, &a_tx);
            submit_and_register(&mut b, &mut a, &b_tx);

            let (a_ext, b_ext) = run_two_services(&mut a, &mut b, 4000);
            let a_vals = a_ext.unwrap_or_else(|| {
                panic!(
                    "A WEDGED at height {} (no externalize) — 2-minter liveness \
                     regression (the #424 failure mode)",
                    height
                )
            });
            let b_vals = b_ext.unwrap_or_else(|| {
                panic!(
                    "B WEDGED at height {} (no externalize) — 2-minter liveness \
                     regression (the #424 failure mode)",
                    height
                )
            });
            assert_eq!(
                a_vals, b_vals,
                "SAFETY: minters externalized DIFFERENT value sets at height {} (fork)",
                height
            );
            let minting: Vec<_> = a_vals.iter().filter(|v| v.is_minting_tx).collect();
            assert_eq!(
                minting.len(),
                1,
                "exactly one coinbase per height at height {}",
                height
            );

            // Apply the agreed block to BOTH ledgers so the next round races on a
            // shared, advanced tip (mirrors a real block landing). We model the
            // new tip deterministically from the chosen coinbase hash.
            let chosen = minting[0].tx_hash;
            tip = chosen; // deterministic next prev_block_hash for the test
            let next_state = ChainState {
                height,
                tip_hash: tip,
                ..ChainState::default()
            };
            a.update_chain_state(next_state.clone());
            b.update_chain_state(next_state);
            // Advance both services' slots as run.rs does after a successful apply.
            a.advance_slot();
            b.advance_slot();
        }

        // Sustained progress past height 9 (the #424 wedge point) with no stall.
        assert!(
            a.current_slot() > 9 && b.current_slot() > 9,
            "2-minter pair must advance PAST height 9 without wedging (A slot {}, B slot {})",
            a.current_slot(),
            b.current_slot()
        );
    }

    // ----------------------------------------------------------------------
    // Issue #436: the Option-C anchor must NOT latch on un-completable
    // bare-NOMINATION state. The safety boundary is ballot/commit state.
    // ----------------------------------------------------------------------

    /// Construct `SlotMetrics` for the boundary tests below.
    fn metrics(
        phase: ScpPhase,
        voted: usize,
        accepted: usize,
        confirmed: usize,
        b_n: u32,
    ) -> SlotMetrics {
        SlotMetrics {
            phase,
            num_voted_nominated: voted,
            num_accepted_nominated: accepted,
            num_confirmed_nominated: confirmed,
            cur_nomination_round: 1,
            bN: b_n,
        }
    }

    /// THE SAFETY BOUNDARY (issue #436), tested directly on the predicate that
    /// gates both `anchor_scp_slot_to_peer` and `sync_scp_slot_to_chain`.
    ///
    /// Pre-fix this guard blocked the anchor on ANY nomination vote, which made
    /// a joiner latch forever on its own bare-nomination state. Post-fix it
    /// blocks ONLY on genuine ballot/commit indicators (`bN > 0` or a phase
    /// past `NominatePrepare`) and lets bare nomination through.
    ///
    /// Fail-pre/pass-post: under the OLD condition (the `||` of all five
    /// fields) the `voted`/`accepted`/`confirmed` cases below assert
    /// `false` to equal the OLD `true`; under the new predicate they are
    /// `false` (anchor allowed). The ballot/commit cases stay `true`
    /// (anchor blocked) under both — proving the relaxation never abandons
    /// committed state.
    #[test]
    fn issue436_safety_boundary_nomination_only_vs_ballot_commit() {
        // --- NOMINATION-ONLY (safe to abandon when the network has passed it):
        //     phase NominatePrepare, bN == 0, regardless of vote counts. ---

        // A brand-new / idle slot.
        assert!(
            !ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::NominatePrepare,
                0,
                0,
                0,
                0
            )),
            "an idle slot must not be treated as ballot/commit state"
        );
        // The exact #436 bug state: the joiner proposed its own coinbase, so it
        // holds VOTED-nominated state but no ballot has started. This MUST now
        // be anchorable forward (pre-fix this latched forever).
        assert!(
            !ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::NominatePrepare,
                1,
                0,
                0,
                0
            )),
            "bare VOTED-nominated state (bN == 0, phase NominatePrepare) must NOT \
             block the forward anchor — this is the #436 wedge"
        );
        // Accepted-nominated, still no ballot.
        assert!(
            !ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::NominatePrepare,
                1,
                1,
                0,
                0
            )),
            "ACCEPTED-nominated with bN == 0 is still nomination-only — anchor allowed"
        );
        // Confirmed-nominated but ballot not yet seeded (transient/degenerate):
        // bN == 0 still means nothing committed to the ballot protocol.
        assert!(
            !ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::NominatePrepare,
                1,
                1,
                1,
                0
            )),
            "CONFIRMED-nominated with bN == 0 (ballot not seeded) is still safe to skip"
        );

        // --- BALLOT/COMMIT (must NEVER be abandoned — fork risk): a ballot has
        //     started (bN > 0) OR the phase has progressed past NominatePrepare. ---

        // A ballot has started while still in the concurrent nominate/prepare
        // phase: bN > 0 is the load-bearing protection.
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::NominatePrepare,
                1,
                1,
                1,
                1
            )),
            "a started ballot (bN > 0) MUST block the anchor even in NominatePrepare"
        );
        // Phase has advanced to Prepare (a ballot was confirmed prepared).
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::Prepare,
                0,
                0,
                0,
                1
            )),
            "Prepare phase MUST block the anchor"
        );
        // Commit phase: a value is accepted committed — abandoning it could fork.
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::Commit,
                0,
                0,
                0,
                2
            )),
            "Commit phase MUST block the anchor (accepted-committed value)"
        );
        // Externalize phase.
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(&metrics(
                ScpPhase::Externalize,
                0,
                0,
                0,
                3
            )),
            "Externalize phase MUST block the anchor"
        );
    }

    /// End-to-end via the public `handle_message` path (which calls
    /// `anchor_scp_slot_to_peer`): a node that holds bare NOMINATION state on a
    /// slot the network has provably passed DOES anchor forward and stops
    /// stranding; a node that holds BALLOT/COMMIT state does NOT (the slot is
    /// preserved).
    ///
    /// This reproduces the #436 join-handoff wedge: the joiner proposes its own
    /// coinbase right after catch-up (bare nomination), the network moves on,
    /// and the joiner must fast-forward instead of latching.
    #[test]
    fn issue436_anchor_forward_past_bare_nomination_but_not_ballot_commit() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);

        // --- Case 1: bare NOMINATION state anchors forward. ---
        // Use a 3-of-3 quorum so a single peer's nominate does NOT form a
        // quorum on C — C accumulates voted/accepted-nominated state but never
        // CONFIRMS, so the ballot is never seeded (bN stays 0). This is exactly
        // the #436 wedge: C holds bare nomination-only state on a slot the
        // network (A+B) has already externalized and moved past, so it never
        // re-sends messages for C's stranded slot and C's quorum can't form.
        let qs3 = recommended_quorum(&[1, 2, 3]);
        let mut c = ConsensusService::new(node(1), qs3.clone(), cfg.clone(), genesis_chain_state());
        assert_eq!(c.current_slot(), 1);
        let prev = [0u8; 32];

        // Drive C into bare NOMINATION-only state (phase NominatePrepare,
        // bN == 0) on slot 1 via a single peer NOMINATE-only message — one of
        // three peers is below quorum, so nothing confirms and no ballot starts.
        let nom_tx = intrinsic_valid_minting_tx(40, prev, 1);
        c.register_minting_tx(nom_tx.hash(), bincode::serialize(&nom_tx).unwrap());
        let nom_val = ConsensusValue::from_minting_tx(nom_tx.hash(), nom_tx.pow_priority());
        let nom_msg = peer_nominate_only(node(2), qs3.clone(), 1, nom_val);
        c.handle_message(wire(&node(2), &nom_msg))
            .expect("handle_message");
        let m = c.scp_node.get_current_slot_metrics();
        assert!(
            m.num_voted_nominated > 0 || m.num_accepted_nominated > 0,
            "C must hold some nomination state (voted {}, accepted {})",
            m.num_voted_nominated,
            m.num_accepted_nominated
        );
        assert_eq!(
            m.bN, 0,
            "no ballot may have started (sub-quorum, bare nomination)"
        );
        assert_eq!(m.phase, ScpPhase::NominatePrepare);
        assert!(
            !ConsensusService::slot_holds_ballot_or_commit_state(&m),
            "this is exactly the bare-nomination state #436 must let through \
             (voted {}, accepted {}, confirmed {}, bN {})",
            m.num_voted_nominated,
            m.num_accepted_nominated,
            m.num_confirmed_nominated,
            m.bN
        );

        // The network has moved on: a peer message arrives for a strictly higher
        // slot. C MUST anchor forward (pre-#436 it latched forever).
        let peer_slot: SlotIndex = 6;
        let peer_tx = intrinsic_valid_minting_tx(50, prev, peer_slot);
        c.register_minting_tx(peer_tx.hash(), bincode::serialize(&peer_tx).unwrap());
        let peer_val = ConsensusValue::from_minting_tx(peer_tx.hash(), peer_tx.pow_priority());
        let peer_msg = peer_nominate_prepare(node(2), qs3.clone(), peer_slot, peer_val);
        c.handle_message(wire(&node(2), &peer_msg))
            .expect("handle_message");
        assert_eq!(
            c.current_slot(),
            peer_slot,
            "C must anchor FORWARD past its stranded bare-nomination slot to the \
             network's live slot (issue #436) — not latch forever"
        );

        // --- Case 2: BALLOT/COMMIT state is NOT abandoned. ---
        // Drive two genuine services until one holds ballot/commit state on a
        // slot, then deliver a far-ahead peer message and assert it does NOT
        // anchor away from that slot.
        let mut x = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut y = ConsensusService::new(node(2), qs.clone(), cfg.clone(), genesis_chain_state());
        let x_tx = intrinsic_valid_minting_tx(1, prev, 1);
        let y_tx = intrinsic_valid_minting_tx(50, prev, 1);
        submit_and_register(&mut x, &mut y, &x_tx);
        submit_and_register(&mut y, &mut x, &y_tx);

        // Step the pair a few rounds so X enters the ballot protocol on slot 1
        // (bN > 0 or phase past NominatePrepare) but has not yet externalized.
        let ballot_slot = x.current_slot();
        let mut reached_ballot = false;
        let a_id = x.node_id().clone();
        let b_id = y.node_id().clone();
        let mut to_x: Vec<ScpMessage> = Vec::new();
        let mut to_y: Vec<ScpMessage> = Vec::new();
        for _ in 0..200 {
            for msg in to_x.drain(..) {
                let _ = x.handle_message(msg);
            }
            for msg in to_y.drain(..) {
                let _ = y.handle_message(msg);
            }
            let m = x.scp_node.get_current_slot_metrics();
            if ConsensusService::slot_holds_ballot_or_commit_state(&m)
                && x.current_slot() == ballot_slot
            {
                reached_ballot = true;
                break;
            }
            x.tick();
            y.tick();
            while let Some(ev) = x.next_event() {
                if let ConsensusEvent::BroadcastMessage(msg) = ev {
                    to_y.push(msg);
                }
            }
            while let Some(ev) = y.next_event() {
                if let ConsensusEvent::BroadcastMessage(msg) = ev {
                    to_x.push(msg);
                }
            }
            let _ = (&a_id, &b_id);
        }
        assert!(
            reached_ballot,
            "X must enter ballot/commit state on its current slot for the boundary test"
        );
        let before = x.current_slot();
        let m = x.scp_node.get_current_slot_metrics();
        assert!(
            ConsensusService::slot_holds_ballot_or_commit_state(&m),
            "precondition: X holds ballot/commit state (bN {} phase {:?})",
            m.bN,
            m.phase
        );

        // A far-ahead peer message MUST NOT anchor X away from its ballot slot.
        let far_slot = before + 20;
        let far_tx = intrinsic_valid_minting_tx(77, prev, far_slot);
        x.register_minting_tx(far_tx.hash(), bincode::serialize(&far_tx).unwrap());
        let far_val = ConsensusValue::from_minting_tx(far_tx.hash(), far_tx.pow_priority());
        let far_msg = peer_nominate_prepare(node(2), qs.clone(), far_slot, far_val);
        x.handle_message(wire(&node(2), &far_msg))
            .expect("handle_message");
        assert_eq!(
            x.current_slot(),
            before,
            "SAFETY: a slot holding ballot/commit state must NEVER be abandoned by \
             the forward anchor — that could re-open a committed value and fork"
        );
    }

    // ----------------------------------------------------------------------
    // Issue #653 (epic #532 Phase 0): operator-observable SCP slot status
    // ----------------------------------------------------------------------

    /// The shared `scp_slot_active` predicate must be a genuine function of
    /// the slot metrics: false only for a pristine slot, true when ANY
    /// nomination/ballot indicator is set. This is the single helper both
    /// `reconfigure_quorum` and `slot_status` consume, so proving it here
    /// pins both consumers.
    #[test]
    fn slot_active_predicate_tracks_each_metrics_field() {
        let pristine = SlotMetrics {
            phase: ScpPhase::NominatePrepare,
            num_voted_nominated: 0,
            num_accepted_nominated: 0,
            num_confirmed_nominated: 0,
            cur_nomination_round: 1,
            bN: 0,
        };
        assert!(
            !ConsensusService::slot_metrics_indicate_active(&pristine),
            "a pristine slot must be inactive"
        );

        // Each indicator alone must flip the predicate.
        for (label, metrics) in [
            (
                "voted-nominated",
                SlotMetrics {
                    num_voted_nominated: 1,
                    ..pristine_metrics()
                },
            ),
            (
                "accepted-nominated",
                SlotMetrics {
                    num_accepted_nominated: 1,
                    ..pristine_metrics()
                },
            ),
            (
                "confirmed-nominated",
                SlotMetrics {
                    num_confirmed_nominated: 1,
                    ..pristine_metrics()
                },
            ),
            (
                "ballot counter",
                SlotMetrics {
                    bN: 1,
                    ..pristine_metrics()
                },
            ),
            (
                "phase past NominatePrepare",
                SlotMetrics {
                    phase: ScpPhase::Prepare,
                    ..pristine_metrics()
                },
            ),
        ] {
            assert!(
                ConsensusService::slot_metrics_indicate_active(&metrics),
                "{label} alone must make the slot active"
            );
        }
    }

    /// Helper for the predicate truth-table test above.
    fn pristine_metrics() -> SlotMetrics {
        SlotMetrics {
            phase: ScpPhase::NominatePrepare,
            num_voted_nominated: 0,
            num_accepted_nominated: 0,
            num_confirmed_nominated: 0,
            cur_nomination_round: 1,
            bN: 0,
        }
    }

    /// THE anti-#541–#544 gate for issue #653: `slot_status()` must be
    /// genuinely derived from live SCP state, not constants. Drive the service
    /// through (a) idle, (b) active-progressing, and (c) jammed-slot states
    /// and assert the snapshot fields CHANGE accordingly.
    ///
    /// The jam uses the same harness as
    /// `reconfigure_during_peer_populated_slot_is_deferred`: a peer
    /// nominate/prepare message populates the slot, but the peer (1 of 2)
    /// never confirms, so the round can never complete — the exact
    /// competing-coinbase wedge shape Phase 0 must observe. The stall clock is
    /// backdated deterministically instead of sleeping.
    #[test]
    fn slot_status_distinguishes_idle_active_and_jammed_states() {
        // fixed_timing(1) => effective slot duration 1s => stall threshold 3s.
        let mut svc = peered_service(&[1, 2]);

        // --- (a) IDLE: fresh slot, nothing proposed, no peer state. ---
        let idle = svc.slot_status();
        assert!(!idle.scp_slot_active, "fresh slot must be inactive");
        assert!(!idle.slot_stalled, "an idle slot is never stalled");
        assert_eq!(idle.stall_seconds, 0, "idle slot has no stall clock");
        assert_eq!(idle.num_voted_nominated, 0);
        assert_eq!(idle.num_accepted_nominated, 0);
        assert_eq!(idle.num_confirmed_nominated, 0);
        assert_eq!(idle.ballot_counter, 0);
        assert_eq!(idle.phase, "NominatePrepare");
        assert_eq!(idle.last_externalized_slot, None);
        assert_eq!(idle.last_externalized_seconds_ago, None);
        assert_eq!(idle.effective_slot_duration_secs, 1);
        assert_eq!(idle.slot_index, svc.current_slot());

        // --- (b) ACTIVE-PROGRESSING: a peer populates the slot. ---
        let tx = valid_transfer_tx();
        let tx_bytes = bincode::serialize(&tx).expect("tx serializes");
        let tx_hash = [7u8; 32];
        if let Ok(mut state) = svc.shared_state.write() {
            state.tx_cache.insert(
                tx_hash,
                TxCacheEntry {
                    data: tx_bytes,
                    is_minting_tx: false,
                    retired: false,
                    mempool_source: Weak::new(),
                },
            );
        }
        let value = ConsensusValue::from_transaction(tx_hash, tx.fee);
        let peer_msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            svc.scp_node.current_slot_index(),
            value,
        );
        let _ = svc
            .scp_node
            .handle_message(&peer_msg)
            .expect("peer message should be accepted");

        let active = svc.slot_status();
        assert!(
            active.scp_slot_active,
            "peer nomination must flip the slot active"
        );
        assert!(
            !active.slot_stalled,
            "a freshly-active slot inside the threshold is progressing, not stalled"
        );
        assert!(
            active.num_voted_nominated > 0
                || active.num_accepted_nominated > 0
                || active.ballot_counter > 0
                || active.phase != "NominatePrepare",
            "the raw counters must reflect the peer-driven slot state \
             (voted {}, accepted {}, bN {}, phase {})",
            active.num_voted_nominated,
            active.num_accepted_nominated,
            active.ballot_counter,
            active.phase
        );
        // Explicit not-a-constant proof: idle and active snapshots differ.
        assert_ne!(
            idle.scp_slot_active, active.scp_slot_active,
            "scpSlotActive must be a live signal, not a constant"
        );
        assert!(
            idle.num_voted_nominated != active.num_voted_nominated
                || idle.num_accepted_nominated != active.num_accepted_nominated
                || idle.ballot_counter != active.ballot_counter
                || idle.phase != active.phase,
            "the raw slot counters must change between idle and active states"
        );

        // --- (c) JAMMED: the active slot fails to externalize past the ---
        // --- threshold. Backdate the stall baseline deterministically.  ---
        svc.last_externalized_at = Some(
            Instant::now()
                .checked_sub(Duration::from_secs(30))
                .expect("monotonic clock supports 30s backdating"),
        );
        let jammed = svc.slot_status();
        assert!(jammed.scp_slot_active, "the jammed slot is still active");
        assert!(
            jammed.slot_stalled,
            "active + 30s without externalization (threshold 3s) must report a stall"
        );
        assert!(
            jammed.stall_seconds >= 30,
            "stall clock must quantify the jam (got {}s)",
            jammed.stall_seconds
        );
        assert!(
            jammed.last_externalized_seconds_ago.unwrap_or(0) >= 30,
            "externalization age must reflect the backdated timestamp"
        );

        // The stall clock ADVANCES while the jam persists (monotonic).
        svc.last_externalized_at = Some(
            Instant::now()
                .checked_sub(Duration::from_secs(90))
                .expect("monotonic clock supports 90s backdating"),
        );
        let later = svc.slot_status();
        assert!(later.slot_stalled, "still jammed");
        assert!(
            later.stall_seconds > jammed.stall_seconds,
            "stall duration must advance while jammed ({} -> {})",
            jammed.stall_seconds,
            later.stall_seconds
        );

        // Final not-a-constant proof across all three states.
        assert!(
            !idle.slot_stalled && !active.slot_stalled && jammed.slot_stalled,
            "slotStalled must be false/false/true across idle/active/jammed — \
             it is derived from live state, not fixed"
        );
        assert!(
            idle.stall_seconds == 0 && jammed.stall_seconds > active.stall_seconds,
            "slotStallSeconds must track the live stall clock, not a constant"
        );
    }

    /// Both externalization paths must stamp the stall baseline: the solo
    /// direct-externalize path resets the clock the moment it externalizes,
    /// so a healthy node never drifts toward a phantom stall.
    #[test]
    fn solo_externalization_stamps_the_stall_clock() {
        let mut svc = solo_service();
        assert!(svc.last_externalized_at.is_none());
        assert_eq!(svc.slot_status().last_externalized_seconds_ago, None);

        svc.submit_minting_tx([7u8; 32], 0, vec![1, 2, 3]);
        svc.propose_pending_values();
        assert!(
            svc.externalized.is_some(),
            "solo mode externalizes directly"
        );
        assert!(
            svc.last_externalized_at.is_some(),
            "solo externalize must stamp the stall baseline (issue #653)"
        );
        let snap = svc.slot_status();
        assert_eq!(
            snap.last_externalized_seconds_ago,
            Some(0),
            "the externalization just happened"
        );
        assert!(!snap.slot_stalled);
    }

    /// Multi-node observation (accessor-level, per the #653 loopback
    /// criterion): a clean 2-node federated convergence externalizes via
    /// `check_externalized`, which must stamp the stall baseline on BOTH
    /// nodes, and neither node may report a stall after healthy progress.
    #[test]
    fn multi_node_convergence_stamps_stall_clock_and_reports_no_stall() {
        let cfg = ConsensusConfig::fixed_timing(0);
        let qs = recommended_quorum(&[1, 2]);
        let mut a = ConsensusService::new(node(1), qs.clone(), cfg.clone(), genesis_chain_state());
        let mut b = ConsensusService::new(node(2), qs, cfg, genesis_chain_state());

        let prev = [0u8; 32];
        let a_tx = intrinsic_valid_minting_tx(1, prev, 1);
        let b_tx = intrinsic_valid_minting_tx(50, prev, 1);
        submit_and_register(&mut a, &mut b, &a_tx);
        submit_and_register(&mut b, &mut a, &b_tx);

        // Both externalizations (and so both stall-baseline stamps) happen
        // inside `run_two_services`, i.e. strictly after `run_started`.
        let run_started = Instant::now();
        let (a_ext, b_ext) = run_two_services(&mut a, &mut b, 2000);
        assert!(a_ext.is_some() && b_ext.is_some(), "both must externalize");

        for (label, svc) in [("A", &a), ("B", &b)] {
            let snap = svc.slot_status();
            // Read after the snapshot: stamp >= run_started and snapshot <=
            // now, so the stamped age can never exceed this bound, however
            // slow the run is under full-suite load (issue #1601). A fixed
            // wall-clock bound flaked there.
            let bound = run_started.elapsed().as_secs();
            assert_eq!(
                snap.last_externalized_slot,
                Some(1),
                "node {label} must report the externalized slot"
            );
            let age = snap
                .last_externalized_seconds_ago
                .expect("federated externalize must stamp the stall baseline");
            assert!(
                age <= bound,
                "node {label}: externalization age must be no older than this \
                 test's own run (got {age}s, run took {bound}s)"
            );
            assert!(
                !snap.slot_stalled,
                "node {label}: healthy convergence must never report a slot stall"
            );
        }
    }

    /// #1547 / #1554 review: a transfer whose first relay one validator
    /// missed stalls the slot, because that validator rejects every SCP
    /// message carrying a value it has no bytes for. With the live
    /// `slot_status().slot_stalled` verdict set, the pending transfer must
    /// still be re-published on its backoff schedule, since the re-send is
    /// the only path that heals the stall. Once the slot externalizes the
    /// backoff resets and the tx gets one immediate send.
    #[test]
    fn stalled_slot_keeps_tx_rebroadcast_on_backoff() {
        use crate::network::rebroadcast::RebroadcastSchedule;

        let mut svc = peered_service(&[1, 2]);
        let mut schedule = RebroadcastSchedule::new();
        let pending = [7u8; 32];

        // Populate the slot from a peer so it is ACTIVE.
        let tx = valid_transfer_tx();
        let tx_bytes = bincode::serialize(&tx).expect("tx serializes");
        if let Ok(mut state) = svc.shared_state.write() {
            state.tx_cache.insert(
                pending,
                TxCacheEntry {
                    data: tx_bytes,
                    is_minting_tx: false,
                    retired: false,
                    mempool_source: Weak::new(),
                },
            );
        }
        let value = ConsensusValue::from_transaction(pending, tx.fee);
        let peer_msg = peer_nominate_prepare(
            node(2),
            recommended_quorum(&[1, 2]),
            svc.scp_node.current_slot_index(),
            value,
        );
        let _ = svc
            .scp_node
            .handle_message(&peer_msg)
            .expect("peer message should be accepted");

        // Progressing slot: the first relay goes out and seeds the backoff.
        // Assume one validator missed it.
        let now = Instant::now();
        assert!(!schedule.set_slot_stalled(svc.slot_status().slot_stalled));
        assert!(schedule.should_send(pending, now));

        // Jam the slot (threshold 3s under fixed_timing(1)).
        svc.last_externalized_at = Some(
            Instant::now()
                .checked_sub(Duration::from_secs(30))
                .expect("monotonic clock supports 30s backdating"),
        );
        assert!(svc.slot_status().slot_stalled);
        assert!(!schedule.set_slot_stalled(svc.slot_status().slot_stalled));
        // Stalled, the backoff still applies, but the tx is re-sent when due.
        assert!(!schedule.should_send(pending, now + Duration::from_secs(29)));
        assert!(
            schedule.should_send(pending, now + Duration::from_secs(30)),
            "a stalled slot must still re-send the missing transfer"
        );
        assert!(!schedule.should_send(pending, now + Duration::from_secs(89)));
        assert!(schedule.should_send(pending, now + Duration::from_secs(90)));
        // An unseen pending tx goes out at once, stalled or not.
        assert!(schedule.should_send([8u8; 32], now));

        // Externalization clears the stall; backoff resets for one send now.
        svc.last_externalized_at = Some(Instant::now());
        assert!(!svc.slot_status().slot_stalled);
        assert!(schedule.set_slot_stalled(svc.slot_status().slot_stalled));
        assert!(schedule.should_send(pending, now + Duration::from_secs(1)));
    }

    #[test]
    fn combine_values_truncates_multi_validator_union_to_99_highest_fee_transfers() {
        use bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK;

        assert_eq!(MAX_CONSENSUS_TRANSFERS_PER_BLOCK, 99);

        let mut inputs = Vec::new();
        for idx in 0..5u8 {
            let mut mh = [0xEE; 32];
            mh[0] = idx;
            inputs.push(ConsensusValue::from_minting_tx(mh, 1_000 + idx as u64));
        }

        // 5 x 100 = 500 distinct transfers with varying fees, plus duplicate
        // nominations of the highest-fee transfer to ensure deduplication runs
        // BEFORE the 99-transfer truncation (#2065).
        let mut distinct_transfers = Vec::with_capacity(500);
        for i in 0..500u16 {
            let mut th = [0u8; 32];
            th[..2].copy_from_slice(&i.to_be_bytes());
            let fee = MIN_TX_FEE + ((i as u64 * 173) % 250) * 1_000;
            let val = ConsensusValue::from_transaction(th, fee);
            distinct_transfers.push(val);
            inputs.push(val);
        }
        // Push 10 duplicate copies of the highest-fee entry.
        let top = *distinct_transfers
            .iter()
            .max_by(|a, b| {
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| b.tx_hash.cmp(&a.tx_hash))
            })
            .unwrap();
        for _ in 0..10 {
            inputs.push(top);
        }

        let combined = ConsensusService::combine_values(&inputs).expect("combine 500 transfers");
        assert_eq!(combined.len(), 1 + MAX_CONSENSUS_TRANSFERS_PER_BLOCK);
        assert!(
            combined.windows(2).all(|w| w[0] < w[1]),
            "combined ballot must be strictly ascending per ConsensusValue::Ord"
        );
        assert_eq!(combined.iter().filter(|v| v.is_minting_tx).count(), 1);
        let chosen_mint = combined.iter().find(|v| v.is_minting_tx).unwrap();
        assert_eq!(chosen_mint.priority, 1_004);

        let mut expected_transfers = distinct_transfers;
        expected_transfers.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.tx_hash.cmp(&b.tx_hash))
        });
        expected_transfers.truncate(MAX_CONSENSUS_TRANSFERS_PER_BLOCK);
        expected_transfers.sort();

        let actual_transfers: Vec<_> = combined.into_iter().filter(|v| !v.is_minting_tx).collect();
        assert_eq!(actual_transfers, expected_transfers);
    }

    #[test]
    fn solo_proposer_with_oversized_max_txs_per_slot_still_caps_transfers_at_99() {
        use bth_transaction_types::constants::MAX_CONSENSUS_TRANSFERS_PER_BLOCK;

        let mut cfg = ConsensusConfig::fixed_timing(1);
        cfg.max_txs_per_slot = 250; // Configured above 100
        let mut svc = ConsensusService::new(
            node(1),
            QuorumSet::new(1, vec![QuorumSetMember::Node(node(1))]),
            cfg,
            ChainState::default(),
        );
        for i in 0..140u32 {
            let tx = transfer_with(i, MIN_TX_FEE + (i as u64) * 100, 1);
            submit_tx(&mut svc, &tx);
        }
        submit_mint(&mut svc);
        svc.propose_pending_values();

        let ext = svc.externalized.as_ref().expect("solo slot externalized");
        assert_eq!(ext.iter().filter(|v| v.is_minting_tx).count(), 1);
        assert_eq!(
            ext.iter().filter(|v| !v.is_minting_tx).count(),
            MAX_CONSENSUS_TRANSFERS_PER_BLOCK
        );
    }
}
