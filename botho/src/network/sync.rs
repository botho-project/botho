// Copyright (c) 2024 Botho Foundation

//! Chain synchronization protocol for downloading historical blocks from peers.
//!
//! Uses libp2p request-response pattern with DDoS protections:
//! - Message size limits prevent memory exhaustion
//! - Per-peer rate limiting prevents request flooding
//! - Request count caps prevent abuse

mod blocks;
mod peer_memory;

use self::peer_memory::{PeerMemoryCache, DISCREDITED_HEIGHT_TTL, OVERSIZED_PENALTY_THRESHOLD};

use futures::prelude::*;
use libp2p::{
    request_response::{self, Codec, ProtocolSupport},
    PeerId, StreamProtocol,
};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};

use super::{discovery::NetworkStats, reputation::ReputationManager};
use crate::block::Block;

// ============================================================================
// DDoS Protection Constants
// ============================================================================

/// Maximum size of incoming request messages (1 KB)
pub const MAX_REQUEST_SIZE: u64 = 1024;

/// Responses on sync/1 must be strictly smaller than this many bytes.
pub const MAX_RESPONSE_SIZE: u64 = 10 * 1024 * 1024;

/// Fixed `bincode` envelope of `SyncResponse::Blocks { blocks, has_more }`:
/// 4 B enum variant tag (`u32`) + 8 B `Vec<Block>` length (`u64`) + 1 B
/// `has_more` (`bool`).
pub const SYNC1_BLOCKS_ENVELOPE_BYTES: u64 = 4 + 8 + 1;

const _: () = assert!(
    bth_transaction_types::constants::MAX_SYNC1_SINGLE_BLOCK_BYTES
        == MAX_RESPONSE_SIZE - 1 - SYNC1_BLOCKS_ENVELOPE_BYTES
);

#[derive(Debug, thiserror::Error)]
#[error("Response too large")]
pub(super) struct ResponseTooLarge;

/// Maximum requests per peer per minute
pub const MAX_REQUESTS_PER_MINUTE: u32 = 60;

/// Rate limit window duration
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);

/// Number of blocks to request per batch
pub const BLOCKS_PER_REQUEST: u32 = 100;

/// Request timeout duration
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a `Discovery` round waits for outstanding `GetStatus` replies
/// after its most recent status request (or, if it sent none, after it
/// started) before treating the peers still outstanding as unresponsive for
/// that round (#1813).
///
/// Without this deadline one silent peer held a round open for the full
/// [`REQUEST_TIMEOUT`] (30s) before the transport reported the failure
/// (#1723). Peers past the deadline go through the same path as an explicit
/// status failure ([`ChainSyncManager::on_request_failed`]): one reputation
/// failure, excluded for the rest of the round, asked again next round.
///
/// Why 10s:
/// - `GetStatus` is a tiny request answered from in-memory chain state. A
///   healthy peer answers in well under a second, even between continents (the
///   testnet spans us/eu/ap). 10s leaves an order of magnitude of margin for a
///   busy peer or a slow connection setup. (The deadline only excludes a peer
///   from the round; it never records a reputation failure, see
///   `expire_discovery_status_requests`.)
/// - It must stay well below [`REQUEST_TIMEOUT`] or it never fires before the
///   transport does. 10s cuts the delay a silent peer imposes from 30s to about
///   10-12s (the deadline is checked on the ~2s sync tick).
/// - It must exceed the ~2s sync tick by a wide margin. `tick` sends at most
///   one status request per call, so peers are asked one per tick. Measuring
///   the deadline from the round's *latest* request means the round never
///   expires while a peer is still waiting to be asked, and every peer gets at
///   least the full deadline to answer.
pub const DISCOVERY_STATUS_DEADLINE: Duration = Duration::from_secs(10);

/// Blocks behind threshold before a *Synced* node re-enters catch-up.
///
/// This is hysteresis for the `Synced -> Downloading` transition only: when a
/// node is already caught up and falls a *few* blocks behind near the tip, the
/// gap is normally closed by gossip of contiguous blocks, so we don't want to
/// thrash into a redundant historical download for every 1-2 block lag. It is
/// deliberately NOT used to gate the *initial* catch-up download — see
/// [`SYNC_INITIAL_GAP`].
pub const SYNC_BEHIND_THRESHOLD: u64 = 10;

/// Gap that a *gossiped* tip block must exceed before it triggers catch-up
/// (see [`ChainSyncManager::note_gossiped_tip`]).
///
/// Gossip can only ever deliver the *next contiguous* block (`local_height +
/// 1`), so a gossiped block at `local_height + 1` is applied by gossip itself
/// and must not start a download. A gossiped block further ahead (a gap of >=
/// 2) can never be applied contiguously and does trigger catch-up, even from
/// `Synced`.
///
/// This constant does NOT gate the initial or recovery catch-up decision. In
/// `Discovery` and `Failed` the node downloads on *any* gap to the best-known
/// peer (`peer_height > local_height`), including a gap of one (#1579). A node
/// that has just restarted, or just failed a sync, is not following the tip,
/// and the block it is missing was gossiped while it was down: it will never be
/// re-gossiped. Leaving a one-block lag to gossip there made a node restarted
/// one block behind report `Synced` at once and wait on a stale tip until the
/// *next* block happened to arrive. The steady-state `Synced` tolerance is the
/// separate hysteresis [`SYNC_BEHIND_THRESHOLD`] (plus the #766 guard).
pub const SYNC_INITIAL_GAP: u64 = 1;

/// How often a synced node re-polls peers for their chain status.
///
/// While `Synced`, the manager has no other way to learn that a peer has
/// advanced (status is request/response, not gossiped). Periodically
/// re-requesting status lets a long-running node detect that the chain grew
/// and re-enter catch-up, instead of relying solely on gossiped tip blocks.
pub const STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// Initial retry backoff after a sync failure.
///
/// The delay before a `Failed` node re-enters `Discovery` starts here and grows
/// exponentially (see [`MAX_RETRY_BACKOFF`]) on each consecutive failure, so a
/// peer that keeps serving unusable responses is not hammered in a tight loop
/// (#641). Reset to this value on the first successful batch application.
pub const INITIAL_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// Upper bound on the retry backoff after repeated sync failures (#641).
///
/// Exponential growth is capped here so recovery latency stays bounded once the
/// network heals, while still throttling a persistently failing peer.
pub const MAX_RETRY_BACKOFF: Duration = Duration::from_secs(60);

/// Consecutive pure-overlap (zero-progress) responses tolerated from one peer
/// before a soft failure is applied (#644).
///
/// A response batch that contains no novel blocks — every block is at or below
/// our committed height — makes no forward progress. The overlap-tolerance path
/// (#643) correctly refuses to hard-fail on such a batch, so a genuinely
/// misbehaving peer that keeps re-serving a range we already hold would
/// otherwise spin the ~2s sync tick indefinitely with no backoff and no
/// reputation consequence. Past this many *consecutive* zero-progress responses
/// from the same peer, [`ChainSyncManager::on_zero_progress`] dings reputation
/// and rotates the download peer (or engages backoff when no alternative
/// exists). Three balances responsiveness against false positives from benign
/// batch-boundary transients: one or two overlaps can be coincidental; three
/// consecutive from the same peer indicates persistent misbehaviour.
pub const OVERLAP_THRESHOLD: u32 = 3;

/// Consecutive empty replies to block requests tolerated from one peer before
/// its recorded height is discarded (#2136). Counted apart
/// from [`OVERLAP_THRESHOLD`], which is about blocks we already hold.
pub const EMPTY_REPLY_THRESHOLD: u32 = 3;

/// Minimum time between two `warn!`s about the all-banned floor turning on or
/// off (#1832).
///
/// The floor follows the connected set, so a peer set that keeps connecting
/// and disconnecting could flip it on every ~2s sync tick. Every transition
/// is still tracked (and logged at `debug`); only the operator-facing warning
/// is limited to one per interval.
pub const BAN_FLOOR_WARN_INTERVAL: Duration = Duration::from_secs(60);

// ============================================================================
// Protocol Messages
// ============================================================================

/// Protocol name for chain sync
pub const SYNC_PROTOCOL: &str = "/botho/sync/1.0.0";

/// Requests for chain synchronization
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SyncRequest {
    /// Request the peer's current chain status
    GetStatus,
    /// Request blocks starting from a height
    GetBlocks { start_height: u64, count: u32 },
}

/// Responses to sync requests
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SyncResponse {
    /// Current chain status
    Status { height: u64, tip_hash: [u8; 32] },
    /// Requested blocks
    Blocks { blocks: Vec<Block>, has_more: bool },
    /// Error response
    Error(String),
}

impl SyncResponse {
    /// Build a size-bounded `SyncResponse::Blocks` batch (`<
    /// MAX_RESPONSE_SIZE`) starting at `start` for up to `count` blocks
    /// from `ledger`.
    pub fn from_ledger_blocks(ledger: &crate::ledger::Ledger, start: u64, count: u32) -> Self {
        Self::blocks_from_ledger(ledger, start, count)
    }
}

// ============================================================================
// Rate Limiter
// ============================================================================

/// Per-peer rate limiter to prevent request flooding
#[derive(Debug)]
pub struct SyncRateLimiter {
    /// Request timestamps per peer (sliding window)
    peer_requests: HashMap<PeerId, Vec<Instant>>,
    /// Maximum requests per window
    max_requests: u32,
    /// Window duration
    window: Duration,
}

impl Default for SyncRateLimiter {
    fn default() -> Self {
        Self::new(MAX_REQUESTS_PER_MINUTE, RATE_LIMIT_WINDOW)
    }
}

impl SyncRateLimiter {
    /// Create a new rate limiter
    pub fn new(max_requests: u32, window: Duration) -> Self {
        Self {
            peer_requests: HashMap::new(),
            max_requests,
            window,
        }
    }

    /// Check if a request from a peer should be allowed
    pub fn check_and_record(&mut self, peer: &PeerId) -> bool {
        let now = Instant::now();
        let window_start = now - self.window;

        let requests = self.peer_requests.entry(*peer).or_default();

        // Remove old requests outside the window
        requests.retain(|&t| t > window_start);

        // Check if under limit
        if requests.len() >= self.max_requests as usize {
            warn!(%peer, "Rate limit exceeded");
            return false;
        }

        // Record this request
        requests.push(now);
        true
    }

    /// Get current request count for a peer
    pub fn request_count(&self, peer: &PeerId) -> usize {
        self.peer_requests.get(peer).map(|v| v.len()).unwrap_or(0)
    }

    /// Clean up old entries (call periodically)
    pub fn cleanup(&mut self) {
        let now = Instant::now();
        let window_start = now - self.window;

        self.peer_requests.retain(|_, requests| {
            requests.retain(|&t| t > window_start);
            !requests.is_empty()
        });
    }
}

// ============================================================================
// Sync Codec (with bounded reads)
// ============================================================================

/// Codec for serializing/deserializing sync messages with size limits.
///
/// Optionally carries a shared [`NetworkStats`] handle so that the
/// request/response payload bytes that cross this codec are counted toward the
/// node-wide `bytesSent` / `bytesReceived` totals surfaced by `network_getInfo`
/// (#549). The codec is the natural accounting point: it is exactly where each
/// message is (de)serialized, so the serialized length is already in hand and
/// no extra serialization pass is added on the hot path.
///
/// The handle is an `Option<Arc<_>>` so the codec stays `Default` (used by the
/// libp2p `Behaviour::new` path and by unit tests that don't care about stats);
/// when present, the `Arc` clone made on every per-substream codec clone is
/// cheap and all clones share the same atomics.
#[derive(Debug, Clone, Default)]
pub struct SyncCodec {
    /// Shared live traffic counters (#542/#549). `None` disables accounting.
    stats: Option<Arc<NetworkStats>>,
}

impl SyncCodec {
    /// Create a codec that records request/response payload bytes into the
    /// given shared [`NetworkStats`] (#549).
    pub fn with_stats(stats: Arc<NetworkStats>) -> Self {
        Self { stats: Some(stats) }
    }

    /// Record `n` payload bytes sent over the sync protocol, if a stats handle
    /// is attached.
    fn record_sent(&self, n: u64) {
        if let Some(stats) = &self.stats {
            stats.record_sent(n);
        }
    }

    /// Record `n` payload bytes received over the sync protocol, if a stats
    /// handle is attached.
    fn record_received(&self, n: u64) {
        if let Some(stats) = &self.stats {
            stats.record_received(n);
        }
    }
}

impl Codec for SyncCodec {
    type Protocol = StreamProtocol;
    type Request = SyncRequest;
    type Response = SyncResponse;

    async fn read_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        // Bounded incremental read: avoids upfront buffer allocation while
        // reading at most `MAX_REQUEST_SIZE` bytes from `io` (#2065).
        let mut buf = Vec::new();
        let total_read = (&mut *io)
            .take(MAX_REQUEST_SIZE)
            .read_to_end(&mut buf)
            .await?;
        if total_read >= MAX_REQUEST_SIZE as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Request too large",
            ));
        }

        // Account for the received request payload (#549). The bytes have
        // already crossed the wire, so they count regardless of whether
        // deserialization below succeeds.
        self.record_received(total_read as u64);
        bincode::deserialize(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    async fn read_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
    ) -> io::Result<Self::Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        // Bounded incremental read: grows `buf` only to the actual reply size
        // (avoiding an eager 10 MiB allocation on ~40-byte `Status` replies)
        // while reading at most `MAX_RESPONSE_SIZE` bytes from `io` (#2065).
        let mut buf = Vec::new();
        let total_read = (&mut *io)
            .take(MAX_RESPONSE_SIZE)
            .read_to_end(&mut buf)
            .await?;
        if total_read >= MAX_RESPONSE_SIZE as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidData, ResponseTooLarge));
        }

        // Account for the received response payload (#549); see the note in
        // `read_request`.
        self.record_received(total_read as u64);
        bincode::deserialize(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    async fn write_request<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        req: Self::Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        let bytes =
            bincode::serialize(&req).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        // Account for the sent request payload (#549); the serialized length
        // is already in hand here, so no extra serialization pass is added.
        self.record_sent(bytes.len() as u64);
        io.write_all(&bytes).await?;
        // NOTE: do NOT call `io.close()` here. Under libp2p 0.56's
        // request-response handler, the *handler* (not the codec) is
        // responsible for half-closing the substream after the codec
        // returns (it calls `stream.close()` right after
        // `write_request`/`write_response`). Closing inside the codec
        // races with libp2p's optimistic multistream-select negotiation:
        // tearing the substream down before the remote confirms the
        // protocol surfaces as "Stream closed. Confirmation from remote
        // for optimistic protocol negotiation still pending." On loopback
        // this cascades into the whole connection being dropped and
        // redialed (issue #411). The peer's read side still observes EOF
        // because the handler half-closes the write direction once we
        // return.
        Ok(())
    }

    async fn write_response<T>(
        &mut self,
        _protocol: &Self::Protocol,
        io: &mut T,
        resp: Self::Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        let bytes =
            bincode::serialize(&resp).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        // Account for the sent response payload (#549); see `write_request`.
        self.record_sent(bytes.len() as u64);
        io.write_all(&bytes).await?;
        // See the note in `write_request`: the libp2p request-response
        // handler half-closes the substream after this returns, so the
        // codec must not call `io.close()` itself (it races with
        // optimistic protocol negotiation and destabilizes the
        // connection — issue #411).
        Ok(())
    }
}

// ============================================================================
// Sync State Machine
// ============================================================================

/// Current sync state
#[derive(Debug, Clone, PartialEq)]
pub enum SyncState {
    /// Discovering peer chain heights
    Discovery,
    /// Downloading blocks from best peer
    Downloading { peer: PeerId, target_height: u64 },
    /// Fully synced with network
    Synced,
    /// Sync failed, waiting to retry
    Failed { reason: String, retry_at: Instant },
}

/// Peer chain status
#[derive(Debug, Clone)]
pub struct PeerStatus {
    pub height: u64,
    pub tip_hash: [u8; 32],
    pub last_updated: Instant,
}

/// Cheap, owned snapshot of sync progress for surfacing over the RPC layer
/// (#541). The event loop owns the live [`ChainSyncManager`] without a lock; it
/// publishes one of these into a shared `Arc<RwLock<_>>` on each sync tick so
/// `node_getStatus` can report honest sync state instead of a hardcoded
/// "always synced". All fields are plain values so reading is allocation-free
/// apart from the status string.
#[derive(Debug, Clone)]
pub struct SyncStatusSnapshot {
    /// True iff the sync state machine is in [`SyncState::Synced`].
    pub synced: bool,
    /// Coarse status string derived from [`SyncState`]: one of
    /// "discovering", "syncing", "synced", "stalled".
    pub status: &'static str,
    /// Our current local chain height.
    pub local_height: u64,
    /// Best-known network tip height, if any peer status / download target is
    /// known. `None` when we have no peer information yet (Discovery with no
    /// responses), in which case a true progress percentage cannot be computed.
    pub target_height: Option<u64>,
}

impl SyncStatusSnapshot {
    /// Progress toward the best-known tip as a percentage clamped to `0..=100`.
    ///
    /// Returns `Some(100.0)` when synced. Returns `None` when no target tip is
    /// known (so callers can avoid fabricating a number). Otherwise computes
    /// `local_height / target_height * 100`.
    pub fn progress_percent(&self) -> Option<f64> {
        if self.synced {
            return Some(100.0);
        }
        let target = self.target_height?;
        if target == 0 {
            // Nothing to sync to; treat as fully caught up.
            return Some(100.0);
        }
        let pct = (self.local_height as f64 / target as f64) * 100.0;
        Some(pct.clamp(0.0, 100.0))
    }
}

/// How a block batch handed out by [`ChainSyncManager::on_blocks`] fared when
/// the node applied it (#1832). Reported back through
/// [`ChainSyncManager::on_blocks_applied`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchApplyOutcome {
    /// Every novel block in the batch was validated and committed. Credits
    /// the serving peer with a reputation success.
    Applied,
    /// A block in the batch failed validation: the peer served an invalid
    /// block (or a block that does not extend our chain). Records a
    /// reputation failure against the peer and fails the download with
    /// backoff. Blocks committed before the invalid one stay committed but
    /// earn no credit.
    Rejected(String),
    /// The batch could not be applied for a reason on this node's side (its
    /// own storage, a poisoned lock, a block it already holds). The peer is
    /// not charged; the download still backs off.
    LocalFailure(String),
    /// Every block was at or below our tip, so nothing was applied and nothing
    /// failed. Neutral for reputation, but counted toward the #644
    /// persistent-overlap penalty ([`ChainSyncManager::on_zero_progress`]).
    NoProgress,
}

/// Action to take based on sync state
#[derive(Debug)]
pub enum SyncAction {
    /// Send status request to peer
    RequestStatus(PeerId),
    /// Send blocks request to peer
    RequestBlocks {
        peer: PeerId,
        start_height: u64,
        count: u32,
    },
    /// Add blocks to ledger
    AddBlocks(Vec<Block>),
    /// Transition to synced state
    Synced,
    /// Wait before retrying
    Wait(Duration),
}

/// What an outbound sync request asked for, recorded when it is sent so a
/// later failure can be attributed to the right request (#1431).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncRequestKind {
    /// A `GetStatus` request.
    Status,
    /// A `GetBlocks` request anchored at `start_height`.
    Blocks { start_height: u64 },
}

/// Opaque handle for one outbound sync request (#1431).
///
/// Issued by [`ChainSyncManager::on_request_dispatched`]. The run loop maps the
/// transport's `OutboundRequestId` to this token and hands it back on the
/// matching response ([`ChainSyncManager::accept_reply`]) or failure
/// ([`ChainSyncManager::on_request_failed`]). Keeping the correlation in the
/// manager makes it testable without a live swarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyncRequestToken(u64);

/// Unvalidated chain-tip rumor observed on gossip (#423, #2136).
///
/// Kept separate from `peer_statuses` so an unvalidated compact block never
/// overwrites the heights peers reported for themselves.
#[derive(Debug, Clone)]
struct GossipHint {
    height: u64,
    candidates: Vec<PeerId>,
}

/// Manager for chain synchronization
#[derive(Debug)]
pub struct ChainSyncManager {
    /// Current sync state
    state: SyncState,
    /// Known peer statuses
    peer_statuses: HashMap<PeerId, PeerStatus>,
    /// The height each peer last reported about itself (#2136). Unlike
    /// `peer_statuses` it never holds a height inferred from gossip or from
    /// our own decision, so a peer is judged only by its own claim.
    reported_heights: HashMap<PeerId, u64>,
    /// Bounded per-peer sync history retained across disconnects (#2132,
    /// #2136): tracks unsubstantiated replies, discredited height ceilings,
    /// adaptive batch limits, and uncompensated oversized replies.
    peer_memory: PeerMemoryCache,
    /// Unvalidated gossip height hint and its eligible probe candidates
    /// (#423, #2136).
    gossip_hint: Option<GossipHint>,
    /// `(local_height, when)` of the last speculative gossip-hint round in
    /// which no candidate had `local_height + 1` (#2136). Suppresses repeated
    /// bogus compact blocks at the same height without blocking real progress.
    gossip_exhausted_at: Option<(u64, Instant)>,
    /// Our current chain height
    local_height: u64,
    /// `start_height` of the `GetBlocks` request currently in flight, if any
    /// (#641).
    ///
    /// The sync tick fires on a fixed interval (every ~2s in the node event
    /// loop). Without this guard, `tick()` would re-issue a `GetBlocks` request
    /// for the same range on every tick while the prior response was still in
    /// flight — producing duplicate, overlapping batches that the requester
    /// then hard-failed on, driving a tight retry loop near a batch boundary.
    /// While `pending_request.is_some()`, `tick()` issues no new block request;
    /// it is cleared when a response arrives ([`on_blocks`]), on failure
    /// ([`on_failure`]), or when the download peer disconnects
    /// ([`on_peer_disconnected`]).
    pending_request: Option<u64>,
    /// `count` of the `GetBlocks` request currently in flight, paired with
    /// `pending_request` (#2136).
    pending_request_count: Option<u32>,
    /// Rate limiter
    rate_limiter: SyncRateLimiter,
    /// Current retry backoff duration.
    ///
    /// Starts at [`INITIAL_RETRY_BACKOFF`], doubles on each consecutive
    /// [`on_failure`] (capped at [`MAX_RETRY_BACKOFF`]), and resets on the
    /// first successful batch application ([`on_blocks_added`]) (#641).
    retry_backoff: Duration,
    /// Peer reputation tracking for sync selection
    reputation: ReputationManager,
    /// Last time we re-polled peers for status while synced
    last_status_refresh: Instant,
    /// Consecutive pure-overlap (zero-progress) response counts per peer
    /// (#644).
    ///
    /// Incremented by [`on_zero_progress`] each time a peer's response batch
    /// applied no novel blocks. Past [`OVERLAP_THRESHOLD`] the peer is treated
    /// as persistently misbehaving (soft failure). Cleared entirely on any real
    /// forward progress ([`on_blocks_added`]) and the peer's entry is removed
    /// on disconnect ([`on_peer_disconnected`]), so a peer is never
    /// penalised for a stale overlap after it resumes normal service or
    /// reconnects.
    peer_overlap_counts: HashMap<PeerId, u32>,
    /// Local height at which a small (below-hysteresis) peer-ahead gap was
    /// first observed while `Synced` (#766).
    ///
    /// The near-tip hysteresis ([`SYNC_BEHIND_THRESHOLD`]) assumes a small gap
    /// is transient — gossip of the next contiguous block will close it — so it
    /// deliberately does NOT re-enter catch-up for a 1..=9 block lag. That
    /// assumption fails catastrophically for the *sole minter*: if it falls one
    /// block behind, the block it needs is never gossiped to it (it is busy
    /// minting a competing block on the stale parent), so the gap never closes
    /// and the chain halts permanently (the #766 live-testnet incident).
    ///
    /// To break that deadlock without reintroducing thrash, we require a small
    /// gap to *persist*: if we observe a peer still strictly ahead of us at the
    /// *same* local height across a second status observation — i.e. gossip had
    /// a full [`STATUS_REFRESH_INTERVAL`] to deliver the next block and did not
    /// advance us at all — the "gossip will close it" assumption is disproven
    /// and we re-enter catch-up via the sync state machine. This field records
    /// the local height of the first such observation; it is cleared whenever
    /// our height advances (gossip *did* make progress) or the gap closes.
    small_gap_since_height: Option<u64>,
    /// Peers known to be consensus-incompatible (protocol major mismatch).
    ///
    /// The node disconnects such peers, but their chain-height advertisement
    /// (a `GetStatus` round-trip or a gossiped tip) can land *before* the
    /// disconnect completes. A stale old-protocol node advertising a higher
    /// (old-chain) height would then be picked as `best_peer()`, driving the
    /// sync state machine into `Downloading` and never reaching `Synced` — so
    /// `initial_sync_complete` (and therefore the propose-gate) stays closed
    /// and a freshly-reset chain cannot produce blocks until the zombies
    /// are firewalled off (the #998 6.0.0-reset incident, #1000).
    ///
    /// Once a `PeerId` is recorded here it is treated as incompatible for the
    /// lifetime of the manager: protocol-major compatibility is a stable
    /// property of a peer's cryptographic identity, so a reconnecting zombie
    /// must not be able to re-inject its height and churn sync/quorum on every
    /// connect. Height advertisements from these peers are ignored
    /// ([`Self::on_status`], [`Self::note_gossiped_tip`]) and they are excluded
    /// from peer selection ([`Self::best_peer`]).
    incompatible_peers: HashSet<PeerId>,
    /// Outbound requests still awaiting a response or failure, by token
    /// (#1431).
    ///
    /// The transport delivers a timeout up to [`REQUEST_TIMEOUT`] after the
    /// send. By then the node may have caught up by gossip, or moved on to a
    /// newer download. Without this record every late failure ran the
    /// global [`Self::on_failure`] path. That demoted a `Synced` node to
    /// `Failed` and pushed its retry deadline out again on each burst.
    /// Entries are removed on response, on failure, and when their peer
    /// disconnects.
    outstanding_requests: HashMap<SyncRequestToken, (PeerId, SyncRequestKind)>,
    /// Token of the most recent `GetBlocks` dispatch. While `pending_request`
    /// still names its start height it is the request the in-flight guard is
    /// waiting on (see [`Self::awaits_blocks_request`]); it is the active
    /// download request when its peer is also the download peer (see
    /// [`Self::is_active_blocks_request`]).
    active_blocks_request: Option<SyncRequestToken>,
    /// Next token value to issue.
    next_request_token: u64,
    /// Peers with a `GetStatus` request in flight (#1431).
    ///
    /// The status-side counterpart of `pending_request`. The tick runs every
    /// ~2s against a 30s transport timeout. Without this guard Discovery
    /// re-sent `GetStatus` to a silent peer on every tick and piled up
    /// overlapping requests. Cleared by the peer's status response, the
    /// matching failure, or its disconnect.
    status_in_flight: HashSet<PeerId>,
    /// Peers whose `GetStatus` failed (timeout, connection closed, error)
    /// during the current Discovery round (#1723).
    ///
    /// Discovery used to wait until every compatible connected peer had
    /// answered, and a status failure in Discovery ran [`Self::on_failure`].
    /// One connected but silent peer therefore kept the node cycling
    /// `Discovery -> Failed -> Discovery` even when every other peer had
    /// answered. Peers in this set count as resolved for the round, so it
    /// concludes from the peers that did answer, and they are not asked again
    /// within the round. A round in which no compatible peer answered at all
    /// still goes to `Failed` (an isolated node never reports synced).
    ///
    /// A peer leaves the set when it answers ([`Self::on_status`]) or
    /// disconnects, and the whole set is cleared when the round ends (any
    /// transition out of `Discovery`), so the next round asks it again.
    discovery_unresponsive: HashSet<PeerId>,
    /// Reference time for the current Discovery round's deadline (#1813):
    /// when the round's most recent `GetStatus` was sent, or when the round
    /// started if it has sent none yet. Once [`DISCOVERY_STATUS_DEADLINE`]
    /// has passed since then, peers whose status requests are still
    /// outstanding are excluded from the round (with no reputation charge).
    /// `None` outside a round; reset whenever the round ends.
    discovery_round_clock: Option<Instant>,
    /// Peers connected at the most recent [`Self::tick`], plus peers that
    /// connected since ([`Self::on_peer_connected`], #1832), minus peers
    /// that disconnected since (#1819). Used only to decide whether every
    /// connected compatible peer is banned (see [`Self::ban_floor_active`]).
    connected_peers: HashSet<PeerId>,
    /// Whether the all-banned floor was active at the last [`Self::tick`]
    /// (#1819). Only used to log each transition once.
    ban_floor_logged: bool,
    /// When the last floor `warn!` was emitted (#1832); transitions within
    /// [`BAN_FLOOR_WARN_INTERVAL`] of it are logged at `debug` only.
    ban_floor_last_warn: Option<Instant>,
    /// Latency of each peer's block response that is still being applied
    /// (#1832). Measured when the response arrives ([`Self::on_blocks`]) and
    /// credited only once the batch applied ([`Self::on_blocks_applied`]).
    awaiting_apply: HashMap<PeerId, Duration>,
    /// Peers whose currently-applying batch exposed a false height claim in
    /// [`Self::on_blocks`] (#2136), so [`Self::on_blocks_applied`] does not
    /// credit a reputation success that would offset the false-claim penalty.
    discredited_apply: HashSet<PeerId>,
}

impl ChainSyncManager {
    /// Create a new sync manager
    pub fn new(local_height: u64) -> Self {
        Self {
            state: SyncState::Discovery,
            peer_statuses: HashMap::new(),
            reported_heights: HashMap::new(),
            peer_memory: PeerMemoryCache::default(),
            gossip_hint: None,
            gossip_exhausted_at: None,
            local_height,
            pending_request: None,
            pending_request_count: None,
            rate_limiter: SyncRateLimiter::default(),
            retry_backoff: INITIAL_RETRY_BACKOFF,
            reputation: ReputationManager::new(),
            last_status_refresh: Instant::now(),
            peer_overlap_counts: HashMap::new(),
            small_gap_since_height: None,
            incompatible_peers: HashSet::new(),
            outstanding_requests: HashMap::new(),
            active_blocks_request: None,
            next_request_token: 0,
            status_in_flight: HashSet::new(),
            discovery_unresponsive: HashSet::new(),
            discovery_round_clock: None,
            connected_peers: HashSet::new(),
            ban_floor_logged: false,
            ban_floor_last_warn: None,
            awaiting_apply: HashMap::new(),
            discredited_apply: HashSet::new(),
        }
    }

    /// Whether every connected compatible peer is banned (#1819).
    ///
    /// "Connected" is the set seen at the last tick plus every peer with a
    /// known status (statuses are dropped on disconnect), so a peer that
    /// answered before the first tick still counts. Consensus-incompatible
    /// peers are never sync sources and do not count either way.
    ///
    /// While this holds, peer selection ignores bans ([`Self::is_selectable`]).
    /// A ban says "prefer another peer"; when there is no other peer, the
    /// alternative is never downloading again, and Discovery concluding
    /// Synced (through the genesis branch) at a height the banned peers are
    /// ahead of. Bans also expire on their own ([`ReputationManager`]); the
    /// floor covers the time until they do.
    ///
    /// The floor does not apply while any connected compatible peer is not
    /// banned, even one that has not answered (yet): then the ban keeps its
    /// meaning, and a banned peer's answer alone does not conclude a Discovery
    /// round (#1813).
    fn ban_floor_active(&self) -> bool {
        let mut compatible = self
            .connected_peers
            .iter()
            .chain(self.peer_statuses.keys())
            .filter(|p| !self.incompatible_peers.contains(p))
            .peekable();
        compatible.peek().is_some() && compatible.all(|p| self.reputation.is_banned(p))
    }

    /// Whether `peer` may be selected as a sync source or counted as a usable
    /// Discovery answer: it is consensus-compatible, and it is not banned or
    /// every connected compatible peer is banned ([`Self::ban_floor_active`]).
    fn is_selectable(&self, peer: &PeerId) -> bool {
        !self.incompatible_peers.contains(peer)
            && (!self.reputation.is_banned(peer) || self.ban_floor_active())
    }

    /// Lift expired reputation bans (#1819), resetting those peers' counters.
    fn expire_reputation_bans(&mut self) {
        for peer in self.reputation.expire_bans() {
            info!(%peer, "Sync reputation ban expired; peer is selectable again");
        }
    }

    /// Log each change of the all-banned floor once (#1819), as a `warn!`
    /// at most once per [`BAN_FLOOR_WARN_INTERVAL`] and otherwise at `debug`
    /// (#1832). Returns `true` if a transition was logged as a warning.
    fn log_ban_floor_transition_at(&mut self, now: Instant) -> bool {
        let active = self.ban_floor_active();
        if active == self.ban_floor_logged {
            return false;
        }
        self.ban_floor_logged = active;
        let warn_due = self
            .ban_floor_last_warn
            .is_none_or(|last| now.saturating_duration_since(last) >= BAN_FLOOR_WARN_INTERVAL);
        let peers = self.connected_peers.len();
        match (active, warn_due) {
            (true, true) => warn!(
                peers,
                "Every connected compatible peer is banned; ignoring bans for sync peer selection"
            ),
            (false, true) => warn!(
                "No longer every connected peer is banned; sync peer selection honors bans again"
            ),
            (_, false) => debug!(
                active,
                peers, "All-banned sync floor changed (warning rate-limited)"
            ),
        }
        if warn_due {
            self.ban_floor_last_warn = Some(now);
        }
        warn_due
    }

    /// End the current Discovery round's bookkeeping (#1723, #1813): forget
    /// its exclusions and its deadline, so the next round asks every peer
    /// again with a fresh deadline.
    fn end_discovery_round(&mut self) {
        self.discovery_unresponsive.clear();
        self.discovery_round_clock = None;
    }

    /// Exclude every peer whose status request is still outstanding at the
    /// Discovery round deadline from the rest of the round (#1813): the
    /// in-flight guard and the correlation record are dropped and the peer
    /// joins `discovery_unresponsive`, so the round concludes from the peers
    /// that answered. Dropping the record means the transport's own timeout
    /// for the request, when it arrives later, is ignored as unknown. A late
    /// *answer* still counts ([`Self::on_status`]).
    ///
    /// The deadline is reputation-neutral: no reputation failure is recorded.
    /// It is a scheduling decision, not evidence against the peer. It is
    /// measured on the local clock in `tick`, so a stall in this node's own
    /// event loop (replies sitting unread in the swarm while `sync_tick`
    /// fires first) would otherwise be charged to every peer. A peer that
    /// was never downloaded from has no successes, so three such charges
    /// ban it for the life of the process; `best_peer()` ignores banned
    /// peers, and a node whose peers are all banned never downloads again.
    /// Charging here would add nothing: a peer that never answers has no
    /// status and is never selected anyway, and a real 30s transport timeout
    /// outside the deadline path is still charged as before. Bans now expire
    /// and an all-banned peer set is never locked out (#1819), but charging
    /// local stalls to peers would still ban good peers for minutes.
    ///
    /// Peers that already answered, and consensus-incompatible peers (never
    /// waited on), are left alone.
    fn expire_discovery_status_requests(&mut self) {
        let mut expired: Vec<SyncRequestToken> = self
            .outstanding_requests
            .iter()
            .filter(|(_, (peer, kind))| {
                matches!(kind, SyncRequestKind::Status)
                    && !self.peer_statuses.contains_key(peer)
                    && !self.incompatible_peers.contains(peer)
            })
            .map(|(token, _)| *token)
            .collect();
        // Deterministic order (dispatch order) for logs and tests.
        expired.sort_by_key(|token| token.0);
        for token in expired {
            // Deliberately NOT routed through `on_request_failed`: that would
            // charge `reputation.request_failed`. See the doc comment above.
            if let Some((peer, _)) = self.outstanding_requests.remove(&token) {
                self.status_in_flight.remove(&peer);
                self.discovery_unresponsive.insert(peer);
                warn!(
                    %peer,
                    "Discovery status deadline exceeded; excluding peer from this round"
                );
            }
        }
    }

    /// Get access to the reputation manager
    pub fn reputation_mut(&mut self) -> &mut ReputationManager {
        &mut self.reputation
    }

    /// Record that a request was sent to a peer (for latency tracking)
    pub fn on_request_sent(&mut self, peer: PeerId) {
        self.reputation.request_sent(peer);
    }

    /// Record that a sync request of `kind` was sent to `peer` and return the
    /// token that identifies it (#1431).
    ///
    /// Also records latency tracking (as [`Self::on_request_sent`]). A
    /// `Status` dispatch sets the peer's status in-flight guard. A `Blocks`
    /// dispatch becomes the active download request.
    pub fn on_request_dispatched(
        &mut self,
        peer: PeerId,
        kind: SyncRequestKind,
    ) -> SyncRequestToken {
        self.on_request_sent(peer);
        let token = SyncRequestToken(self.next_request_token);
        self.next_request_token = self.next_request_token.wrapping_add(1);
        self.outstanding_requests.insert(token, (peer, kind));
        match kind {
            SyncRequestKind::Status => {
                self.status_in_flight.insert(peer);
            }
            SyncRequestKind::Blocks { .. } => {
                self.active_blocks_request = Some(token);
            }
        }
        token
    }

    /// Forget a request whose response arrived (#1431). The response itself
    /// is still processed by [`Self::on_status`] / [`Self::on_blocks`]. This
    /// only drops the correlation record and the status in-flight guard.
    pub fn on_request_resolved(&mut self, token: SyncRequestToken) {
        if let Some((peer, SyncRequestKind::Status)) = self.outstanding_requests.remove(&token) {
            self.status_in_flight.remove(&peer);
        }
    }

    /// Match a reply to the request it answers (#2139). Returns whether the
    /// caller should process `response`.
    ///
    /// A status reply to a block request, or blocks in reply to a status
    /// request, counts as a failure of that request. Otherwise a status reply
    /// would resolve the block request without releasing `pending_request`,
    /// and nothing would ever ask for blocks again. An error reply is left to
    /// [`Self::on_request_failed`]. A reply to a request we no longer track
    /// (its peer disconnected, or its deadline passed) is still processed.
    pub fn accept_reply(
        &mut self,
        token: Option<SyncRequestToken>,
        response: &SyncResponse,
    ) -> bool {
        let Some(token) = token else {
            return true;
        };
        let kind = self.outstanding_requests.get(&token).map(|(_, kind)| *kind);
        match (kind, response) {
            (_, SyncResponse::Error(_)) => true,
            (Some(SyncRequestKind::Blocks { .. }), SyncResponse::Status { .. })
            | (Some(SyncRequestKind::Status), SyncResponse::Blocks { .. }) => {
                self.on_request_failed(
                    Some(token),
                    "reply does not match the request type".to_string(),
                );
                false
            }
            _ => {
                self.on_request_resolved(token);
                true
            }
        }
    }

    /// Whether `token` is the `GetBlocks` request the in-flight guard
    /// (`pending_request`) is waiting on: the latest blocks dispatch, with its
    /// start height still pending. The peer may differ from the current
    /// download peer after a retarget (#1579).
    fn awaits_blocks_request(&self, token: SyncRequestToken, start_height: u64) -> bool {
        self.active_blocks_request == Some(token) && self.pending_request == Some(start_height)
    }

    /// Release the in-flight guard held by the awaited `GetBlocks` request,
    /// so the next `tick()` re-requests from the current download peer.
    fn release_blocks_guard(&mut self) {
        self.pending_request = None;
        self.pending_request_count = None;
        self.active_blocks_request = None;
    }

    /// Whether `token` is the `GetBlocks` request the current download is
    /// waiting on: the awaited blocks request (see
    /// [`Self::awaits_blocks_request`]) and its peer still the download peer.
    fn is_active_blocks_request(
        &self,
        token: SyncRequestToken,
        peer: &PeerId,
        start_height: u64,
    ) -> bool {
        self.awaits_blocks_request(token, start_height)
            && matches!(
                &self.state,
                SyncState::Downloading { peer: download_peer, .. } if download_peer == peer
            )
    }

    fn block_request_count(&self, peer: &PeerId) -> u32 {
        self.peer_memory
            .get(peer)
            .map_or(BLOCKS_PER_REQUEST, |mem| mem.batch_limit)
    }

    fn retry_smaller_batch(&mut self, peer: PeerId, start: u64) -> bool {
        let count = self.block_request_count(&peer);
        if count <= 1 {
            return false;
        }
        // A previous archive may have fewer than `count` blocks left. Halve
        // the known remaining range to avoid asking for the same tail again.
        let known_count = self
            .peer_statuses
            .get(&peer)
            .map_or(u64::from(count), |status| {
                status
                    .height
                    .saturating_sub(start)
                    .saturating_add(1)
                    .min(u64::from(count))
            })
            .max(1);
        let next = (known_count as u32 / 2).max(1);
        let uncompensated = {
            let mem = self.peer_memory.get_or_insert(peer, &self.connected_peers);
            mem.batch_limit = next;
            mem.uncompensated_oversized = mem.uncompensated_oversized.saturating_add(1);
            mem.uncompensated_oversized
        };
        self.release_blocks_guard();
        info!(
            %peer,
            start,
            count,
            next,
            uncompensated,
            "Retrying historical sync with a smaller batch"
        );

        // Bound uncharged oversized downloads from one peer (#2132): after
        // `OVERSIZED_PENALTY_THRESHOLD` consecutive oversized replies without a
        // validated committed block, charge reputation (deferring when
        // `next == 1` so a lone honest dense archive stepping `100 -> .. -> 1`
        // takes at most one penalty before its single-block request runs) and
        // rotate to an alternative selectable peer if one is ahead.
        if uncompensated >= OVERSIZED_PENALTY_THRESHOLD {
            if next > 1 {
                self.peer_memory
                    .get_or_insert(peer, &self.connected_peers)
                    .uncompensated_oversized = 0;
                self.reputation.request_failed(&peer);
            }
            if let Some((alt_peer, target)) = self.next_download_target() {
                if alt_peer != peer {
                    info!(
                        from = %peer,
                        to = %alt_peer,
                        "Rotating sync download away from peer after repeated oversized responses"
                    );
                    self.state = SyncState::Downloading {
                        peer: alt_peer,
                        target_height: target,
                    };
                }
            }
        }
        true
    }

    /// A previous archive may send a full count-sized batch. Only a local
    /// codec size error for our current request justifies retrying it smaller.
    pub fn on_response_too_large(&mut self, token: Option<SyncRequestToken>) {
        self.handle_request_failure(token, ResponseTooLarge.to_string(), true);
    }

    /// Handle a failed outbound sync request (#1431).
    ///
    /// `token` is the value [`Self::on_request_dispatched`] returned for the
    /// request, or `None` when the run loop has no record of it. Only a
    /// failure of the request the state machine is actually waiting on runs
    /// the global [`Self::on_failure`] path (reputation, `Failed`, backoff):
    ///
    /// - unknown or already-resolved token: ignored;
    /// - `Status` failure: clears that peer's status in-flight guard and
    ///   records a reputation failure. It never runs `on_failure` directly. In
    ///   `Discovery`, while that peer's status is still missing, the peer is
    ///   excluded from the rest of the round (#1723): the round concludes from
    ///   the peers that answered, and [`Self::tick`] enters `Failed` only when
    ///   no compatible peer answered at all. In `Synced`, `Downloading` and
    ///   `Failed` state, deadline and backoff are left alone. Before #1431, a
    ///   late timeout from an old status request demoted a caught-up node to
    ///   `stalled`;
    /// - `Blocks` failure: runs `on_failure` only for the active download
    ///   request (see [`Self::is_active_blocks_request`]). If the failed
    ///   request is the one the in-flight guard awaits but the download has
    ///   since been retargeted to another peer (#1579), the guard is released
    ///   so the next tick re-requests from the new peer, without demoting
    ///   state. A failure from any other superseded request leaves the current
    ///   download intact.
    ///
    /// Returns `true` when the failure was applied through `on_failure`.
    pub fn on_request_failed(&mut self, token: Option<SyncRequestToken>, reason: String) -> bool {
        self.handle_request_failure(token, reason, false)
    }

    fn handle_request_failure(
        &mut self,
        token: Option<SyncRequestToken>,
        mut reason: String,
        response_too_large: bool,
    ) -> bool {
        let Some((token, (peer, kind))) =
            token.and_then(|t| self.outstanding_requests.remove(&t).map(|entry| (t, entry)))
        else {
            debug!(?token, %reason, "Ignoring failure of unknown or already-resolved sync request");
            return false;
        };

        match kind {
            SyncRequestKind::Status => {
                self.status_in_flight.remove(&peer);
                self.reputation.request_failed(&peer);
                if matches!(self.state, SyncState::Discovery)
                    && !self.peer_statuses.contains_key(&peer)
                {
                    // Exclude the peer from this round instead of failing the
                    // whole round (#1723). `tick` decides from the peers that
                    // answered, or enters `Failed` if none did.
                    self.discovery_unresponsive.insert(peer);
                    warn!(
                        %peer,
                        %reason,
                        "Status request failed in Discovery; excluding peer from this round"
                    );
                    false
                } else {
                    debug!(
                        %peer,
                        %reason,
                        state = ?self.state,
                        "Status request failed outside Discovery; not demoting sync state"
                    );
                    false
                }
            }
            SyncRequestKind::Blocks { start_height } => {
                if self.is_active_blocks_request(token, &peer, start_height) {
                    if response_too_large {
                        if self.retry_smaller_batch(peer, start_height) {
                            return false;
                        }
                        reason = format!("Block at height {start_height} does not fit in a single sync/1 response");
                    }
                    self.on_failure(Some(&peer), reason);
                    true
                } else if self.awaits_blocks_request(token, start_height) {
                    // The guard is waiting on this request, but the download
                    // was retargeted to another peer meanwhile (#1579).
                    // Ignoring the failure would leave the guard set forever
                    // and stall the download; release it instead so the next
                    // tick asks the current download peer.
                    self.reputation.request_failed(&peer);
                    self.release_blocks_guard();
                    debug!(
                        %peer,
                        start_height,
                        %reason,
                        state = ?self.state,
                        "Awaited block request failed after retarget; releasing in-flight guard"
                    );
                    false
                } else {
                    debug!(
                        %peer,
                        start_height,
                        %reason,
                        state = ?self.state,
                        "Ignoring failure of superseded block request"
                    );
                    false
                }
            }
        }
    }

    /// Get current state
    pub fn state(&self) -> &SyncState {
        &self.state
    }

    /// Check if we're synced
    pub fn is_synced(&self) -> bool {
        matches!(self.state, SyncState::Synced)
    }

    /// Produce a cheap, owned [`SyncStatusSnapshot`] for the RPC layer (#541).
    ///
    /// `target_height` is the best honest estimate of the network tip:
    /// - while `Downloading`, the download `target_height`;
    /// - otherwise, the max height across known (non-banned) peers. `None` when
    ///   no peer status is known yet, so callers can avoid reporting a
    ///   fabricated progress percentage.
    pub fn status_snapshot(&self) -> SyncStatusSnapshot {
        let status = match &self.state {
            SyncState::Discovery => "discovering",
            SyncState::Downloading { .. } => "syncing",
            SyncState::Synced => "synced",
            SyncState::Failed { .. } => "stalled",
        };

        // Best-known network tip. Prefer the active download target; otherwise
        // fall back to the highest known peer height.
        let target_height = match &self.state {
            SyncState::Downloading { target_height, .. } => Some(*target_height),
            _ => self.best_peer().map(|(_, status)| status.height),
        };

        SyncStatusSnapshot {
            synced: matches!(self.state, SyncState::Synced),
            status,
            local_height: self.local_height,
            target_height,
        }
    }

    /// Update local chain height.
    ///
    /// This is called on every sync tick to keep the manager's view of the
    /// committed chain height current. It is the single source of truth for the
    /// download cursor: `tick()` anchors the next `GetBlocks` request at
    /// `local_height + 1`, so a request in flight is unaffected by this call
    /// (#641). Previously a separate `download_height` cursor was also reset
    /// here, which — combined with a fixed-interval tick — re-anchored
    /// duplicate requests at the same start height and drove a retry loop.
    pub fn set_local_height(&mut self, height: u64) {
        // If our committed height advanced, gossip (or a download) is making
        // forward progress, so any previously observed "stuck" small gap is no
        // longer stuck — reset the #766 persistence tracker. Only a gap that
        // persists at the *same* local height across a status refresh proves
        // gossip cannot close it.
        if height > self.local_height {
            self.small_gap_since_height = None;
            if self
                .gossip_exhausted_at
                .is_some_and(|(exhausted_height, _)| height > exhausted_height)
            {
                self.gossip_exhausted_at = None;
            }
            if self
                .gossip_hint
                .as_ref()
                .is_some_and(|hint| hint.height <= height)
            {
                self.gossip_hint = None;
            }
        }
        self.local_height = height;
    }

    /// Get rate limiter for handling incoming requests
    pub fn rate_limiter_mut(&mut self) -> &mut SyncRateLimiter {
        &mut self.rate_limiter
    }

    /// Handle status response from a peer
    ///
    /// A status answer deliberately records no reputation success (#1819).
    /// Reputation ranks peers as *block sources*: a peer can answer the tiny,
    /// in-memory `GetStatus` every 30s while timing out or failing every
    /// `GetBlocks`, and counting those answers would keep its success rate
    /// above the ban threshold and mask its block-serving failures. Peers
    /// that only ever answer status are instead kept usable by ban expiry and
    /// the all-banned floor (see [`Self::ban_floor_active`]).
    pub fn on_status(&mut self, peer: PeerId, height: u64, tip_hash: [u8; 32]) {
        let now = Instant::now();
        self.expire_reputation_bans();
        // The peer answered, so its status request is no longer in flight
        // (#1431), whether or not the advertised height is used below.
        self.status_in_flight.remove(&peer);
        // A peer that answers is no longer unresponsive: it counts in this
        // Discovery round again (#1723).
        self.discovery_unresponsive.remove(&peer);

        // A consensus-incompatible peer's advertised height is an old-chain
        // height that must never influence sync-completion or peer selection.
        // Ignoring it here closes the race where a late in-flight status
        // response lands after the peer was marked incompatible but before its
        // disconnect completes (#998 / #1000).
        if self.incompatible_peers.contains(&peer) {
            debug!(%peer, height, "Ignoring status from consensus-incompatible peer");
            return;
        }

        // Reject heights above a peer's recently disproved height ceiling
        // (#2136): prevents a peer (or pair of reconnecting peers) from
        // repeatedly pulling a synced node back into `Downloading` with an
        // unsubstantiated height claim.
        if let Some(ceiling) = self
            .peer_memory
            .get_mut(&peer)
            .and_then(|mem| mem.active_height_ceiling(now))
        {
            if height > ceiling {
                warn!(
                    %peer,
                    height,
                    ceiling,
                    "Ignoring status above peer's discredited height ceiling"
                );
                self.reputation.request_failed(&peer);
                self.peer_statuses.remove(&peer);
                self.reported_heights.remove(&peer);
                if matches!(self.state, SyncState::Discovery) {
                    self.discovery_unresponsive.insert(peer);
                }
                return;
            }
        }

        if let Some(mem) = self.peer_memory.get_mut(&peer) {
            if mem
                .gossip_empty_height
                .is_some_and(|missing| height >= missing)
            {
                mem.gossip_empty_height = None;
            }
        }

        debug!(%peer, height, "Received peer status");
        self.reported_heights.insert(peer, height);

        self.peer_statuses.insert(
            peer,
            PeerStatus {
                height,
                tip_hash,
                last_updated: now,
            },
        );

        // If we are only probing an unvalidated gossip hint (the current
        // download peer has not itself reported a height above `local_height`)
        // and a peer reports an authoritative height ahead of us, prefer the
        // peer that actually reported it (#2136).
        if let SyncState::Downloading { peer: dp, .. } = self.state {
            let probing_unverified_gossip = self
                .peer_statuses
                .get(&dp)
                .is_none_or(|s| s.height <= self.local_height);
            if probing_unverified_gossip && height > self.local_height {
                if let Some((best_peer, status)) = self.best_peer() {
                    if status.height > self.local_height {
                        self.state = SyncState::Downloading {
                            peer: best_peer,
                            target_height: status.height,
                        };
                    }
                }
            }
        }

        // If we're not already downloading and a peer is ahead, (re)enter
        // catch-up. The required gap depends on our current state:
        //
        // - Initial join (Discovery) or recovery (Failed): ANY gap (`peer_height >
        //   local_height`). The node is not following the tip yet, so even the one
        //   block it is missing will not arrive by gossip: it was gossiped while the
        //   node was down and is never re-gossiped (#1579). This also covers the #423
        //   case: a fresh joiner at height 0 against a small tip (e.g. 9) enters
        //   Downloading instead of jumping to Synced.
        //
        // - Already Synced (learned via a status refresh that a peer advanced): use the
        //   hysteresis threshold (`SYNC_BEHIND_THRESHOLD`). An already-caught-up node
        //   that lags a few blocks near the tip normally has that gap closed by gossip,
        //   so we avoid thrashing into a redundant historical download for every small
        //   near-tip lag. The #766 guard handles a small gap gossip fails to close.
        if !matches!(self.state, SyncState::Downloading { .. }) {
            let trigger_gap = if matches!(self.state, SyncState::Synced) {
                SYNC_BEHIND_THRESHOLD
            } else {
                0
            };
            if let Some((best_peer, status)) = self.best_peer() {
                if status.height > self.local_height.saturating_add(trigger_gap) {
                    self.state = SyncState::Downloading {
                        peer: best_peer,
                        target_height: status.height,
                    };
                    self.pending_request = None;
                    self.pending_request_count = None;
                } else if matches!(self.state, SyncState::Discovery) {
                    // The best-known peer is not ahead of us during initial
                    // discovery: we are at the tip. Mark synced.
                    self.state = SyncState::Synced;
                }
            }
        }

        // An answer that concluded the Discovery round ends the round's
        // exclusions (#1723).
        if !matches!(self.state, SyncState::Discovery) {
            self.end_discovery_round();
        }
    }

    /// Evaluate the #766 persistent-small-gap guard while `Synced` and, if the
    /// gap has demonstrably failed to close via gossip, re-enter catch-up.
    ///
    /// The near-tip hysteresis leaves a small (1..=[`SYNC_BEHIND_THRESHOLD`])
    /// gap to gossip. That is correct while the chain is advancing normally,
    /// but deadlocks the *sole minter*: it falls one block behind, never
    /// receives that block by gossip (it is minting a competing block on
    /// the stale parent), and the gap never closes — a permanent halt.
    ///
    /// This guard requires such a small gap to *persist*: the first observation
    /// of a below-threshold peer-ahead gap records the current local height; a
    /// subsequent observation at the *same* local height (our tip has not moved
    /// since — gossip had its chance and delivered nothing) proves gossip
    /// cannot close it, so we download from the ahead peer instead.
    /// `set_local_height` resets the tracker the moment our height
    /// advances, so a gap that gossip *is* closing normally never trips
    /// this and there is no download thrash.
    ///
    /// Returns `true` if the state transitioned to `Downloading`.
    fn evaluate_persistent_small_gap(&mut self) -> bool {
        if !matches!(self.state, SyncState::Synced) {
            return false;
        }
        let Some((best_peer, height)) = self.best_peer().map(|(p, s)| (p, s.height)) else {
            // No peer status: clear tracker, nothing to catch up to.
            self.small_gap_since_height = None;
            return false;
        };

        // A gap at or above the hysteresis threshold is handled by the ordinary
        // `tick`/`on_status` path; a zero gap means we are at (or ahead of) the
        // tip. Only a *small* strictly-positive gap (1..=SYNC_BEHIND_THRESHOLD)
        // is the ambiguous case this guard resolves.
        let small_gap =
            height > self.local_height && height <= self.local_height + SYNC_BEHIND_THRESHOLD;
        if !small_gap {
            self.small_gap_since_height = None;
            return false;
        }

        match self.small_gap_since_height {
            // Second consecutive observation at the same local height: gossip
            // had a full refresh interval and did not advance us. Disprove the
            // "gossip will close it" assumption and re-enter catch-up.
            Some(since) if since == self.local_height => {
                debug!(
                    local_height = self.local_height,
                    peer_height = height,
                    "Persistent small gap did not close via gossip; re-entering catch-up (#766)"
                );
                self.state = SyncState::Downloading {
                    peer: best_peer,
                    target_height: height,
                };
                self.pending_request = None;
                self.pending_request_count = None;
                self.small_gap_since_height = None;
                true
            }
            // First observation (or a stale record from a since-advanced
            // height): arm the tracker and give gossip one interval to close it.
            _ => {
                self.small_gap_since_height = Some(self.local_height);
                false
            }
        }
    }

    /// React to a gossiped tip block we cannot apply because it is ahead of us
    /// by a gap gossip cannot bridge.
    ///
    /// Gossip only delivers the next contiguous block (`local_height + 1`).
    /// When a node receives a gossiped compact/full block at a height
    /// beyond that, it is behind by a gap that only the catch-up state
    /// machine can close. The run loop's only other sources of peer height
    /// are the Discovery `RequestStatus` round-trip and the 30s
    /// `STATUS_REFRESH_INTERVAL` re-poll; without this hint, a node that is
    /// gossiped a far-ahead tip while already `Synced` would wait up to 30s
    /// before re-entering catch-up.
    ///
    /// Because `run.rs` observes compact-block heights before reconstruction
    /// or validation, this hint is kept strictly separate from `peer_statuses`
    /// (#2136): it never overwrites heights peers reported for themselves, and
    /// once candidates fail to supply `local_height + 1`, repeated unvalidated
    /// gossip hints at the same height are ignored.
    pub fn note_gossiped_tip(
        &mut self,
        connected_peers: &[PeerId],
        height: u64,
        _tip_hash: [u8; 32],
    ) {
        if height <= self.local_height.saturating_add(SYNC_INITIAL_GAP) {
            return;
        }

        let now = Instant::now();
        if let Some((exhausted_height, since)) = self.gossip_exhausted_at {
            if self.local_height == exhausted_height
                && now.saturating_duration_since(since) < STATUS_REFRESH_INTERVAL
            {
                debug!(
                    height,
                    local_height = self.local_height,
                    "Ignoring unvalidated gossiped tip after recent empty probe round"
                );
                return;
            }
            self.gossip_exhausted_at = None;
        }

        let mut eligible = Vec::new();
        for peer in connected_peers {
            if !self.is_gossip_candidate_eligible_ignoring_connection(peer, now)
                || eligible.contains(peer)
            {
                continue;
            }
            eligible.push(*peer);
        }
        if eligible.is_empty() {
            return;
        }

        match &mut self.gossip_hint {
            Some(hint) => {
                hint.height = hint.height.max(height);
                for peer in eligible {
                    if !hint.candidates.contains(&peer) {
                        hint.candidates.push(peer);
                    }
                }
            }
            None => {
                self.gossip_hint = Some(GossipHint {
                    height,
                    candidates: eligible,
                });
            }
        }

        if !matches!(self.state, SyncState::Downloading { .. }) {
            if let Some((target_peer, target_height)) = self.next_download_target() {
                if target_height > self.local_height.saturating_add(SYNC_INITIAL_GAP)
                    || self
                        .peer_statuses
                        .get(&target_peer)
                        .is_some_and(|s| s.height > self.local_height)
                {
                    self.state = SyncState::Downloading {
                        peer: target_peer,
                        target_height,
                    };
                    self.pending_request = None;
                    self.pending_request_count = None;
                }
            }
        }
    }

    /// React to our own externalized decision at height H that cannot apply
    /// because its parent (H-1) is not committed yet (#1583).
    ///
    /// The quorum that externalized H decided on a minting tx that commits
    /// to `parent_hash` at `parent_height` = H-1, so every peer that took
    /// part already holds H-1. Record that height against the connected
    /// peers and enter `Downloading` towards it. Unlike
    /// [`Self::note_gossiped_tip`] this acts on a gap of ONE: the common
    /// case is H = tip+2, whose parent is exactly tip+1, and nothing will
    /// gossip it again.
    ///
    /// The target is the parent, not H: H may not be committed on peers
    /// yet, and asking for it risks a #644 zero-progress penalty. A peer
    /// status already known to be higher is kept, never lowered. A
    /// `Downloading` state is left alone (#1579 retargets it).
    pub fn note_decided_parent(
        &mut self,
        connected_peers: &[PeerId],
        parent_height: u64,
        parent_hash: [u8; 32],
    ) {
        if parent_height <= self.local_height {
            return;
        }

        let now = Instant::now();
        for peer in connected_peers {
            if self.incompatible_peers.contains(peer) {
                continue;
            }
            if self
                .peer_memory
                .get(peer)
                .and_then(|mem| mem.peek_height_ceiling(now))
                .is_some_and(|ceiling| ceiling < parent_height)
            {
                continue;
            }
            if self
                .peer_statuses
                .get(peer)
                .is_some_and(|status| status.height >= parent_height)
            {
                continue;
            }
            self.peer_statuses.insert(
                *peer,
                PeerStatus {
                    height: parent_height,
                    tip_hash: parent_hash,
                    last_updated: now,
                },
            );
        }

        if !matches!(self.state, SyncState::Downloading { .. }) {
            if let Some((best_peer, status)) = self.best_peer() {
                if status.height > self.local_height {
                    self.state = SyncState::Downloading {
                        peer: best_peer,
                        target_height: status.height,
                    };
                    self.pending_request = None;
                    self.pending_request_count = None;
                }
            }
        }
    }

    fn is_gossip_candidate_eligible_ignoring_connection(
        &self,
        peer: &PeerId,
        now: Instant,
    ) -> bool {
        if !self.is_selectable(peer) {
            return false;
        }
        let Some(mem) = self.peer_memory.get(peer) else {
            return true;
        };
        if mem
            .gossip_empty_height
            .is_some_and(|missing| missing > self.local_height)
        {
            return false;
        }
        if mem
            .peek_height_ceiling(now)
            .is_some_and(|ceiling| ceiling <= self.local_height)
        {
            return false;
        }
        true
    }

    /// Best download target from an unvalidated gossip hint when no peer's own
    /// credible status is ahead of `local_height` (#423, #2136).
    fn gossip_download_target(&self) -> Option<(PeerId, u64)> {
        let hint = self.gossip_hint.as_ref()?;
        if hint.height <= self.local_height {
            return None;
        }
        let now = Instant::now();
        let peer = hint
            .candidates
            .iter()
            .copied()
            .filter(|peer| {
                (self.connected_peers.is_empty()
                    || self.connected_peers.contains(peer)
                    || self.peer_statuses.contains_key(peer))
                    && self.is_gossip_candidate_eligible_ignoring_connection(peer, now)
            })
            .min_by(|a, b| {
                let height_a = self.peer_statuses.get(a).map_or(0, |s| s.height);
                let height_b = self.peer_statuses.get(b).map_or(0, |s| s.height);
                let height_cmp = height_b.cmp(&height_a);
                if height_cmp != std::cmp::Ordering::Equal {
                    return height_cmp;
                }
                let score_a = self.reputation.get(a).map_or(500.0, |r| r.score());
                let score_b = self.reputation.get(b).map_or(500.0, |r| r.score());
                score_a
                    .partial_cmp(&score_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })?;
        Some((peer, hint.height))
    }

    /// Next `(peer, target_height)` ahead of `local_height`: always prefers
    /// credible peer-reported heights (`best_peer()`) before falling back to an
    /// unvalidated gossip hint (#2136).
    fn next_download_target(&self) -> Option<(PeerId, u64)> {
        if let Some((peer, status)) = self.best_peer() {
            if status.height > self.local_height {
                return Some((peer, status.height));
            }
        }
        self.gossip_download_target()
    }

    fn remove_peer_from_gossip_hint(&mut self, peer: &PeerId) {
        if let Some(hint) = &mut self.gossip_hint {
            hint.candidates.retain(|p| p != peer);
            if hint.candidates.is_empty() {
                self.gossip_hint = None;
            }
        }
    }

    /// Discredit a peer's own reported height claim above `proved_tip`, charge
    /// one reputation failure, and retain the ceiling across disconnects
    /// (#2136).
    fn discredit_peer_claim(&mut self, peer: &PeerId, proved_tip: u64) {
        self.reported_heights.remove(peer);
        self.peer_statuses.remove(peer);
        self.reputation.request_failed(peer);
        let mem = self.peer_memory.get_or_insert(*peer, &self.connected_peers);
        mem.shortfall_replies = 0;
        mem.height_ceiling = Some((proved_tip, Instant::now() + DISCREDITED_HEIGHT_TTL));
        self.remove_peer_from_gossip_hint(peer);
    }

    /// Transition or retarget `self.state` after `peer` failed to substantiate
    /// a target height above `proved_tip` (#2136).
    ///
    /// - If another credible peer (or eligible gossip candidate) is ahead of
    ///   `proved_tip`, switch `Downloading` to it immediately.
    /// - Otherwise, if at least one credible peer status is known (`<=
    ///   proved_tip`), finish at `proved_tip` (`Synced` right away when
    ///   `proved_tip <= local_height`, or clamping `target_height` to
    ///   `proved_tip` while `blocks` finish applying).
    /// - Otherwise (no credible peer has confirmed our height), enter `Failed`
    ///   so an isolated node connected only to a liar never declares `Synced`.
    fn reconcile_after_unsubstantiated_target(
        &mut self,
        peer: PeerId,
        proved_tip: u64,
        failure_reason: &str,
    ) {
        if let Some((next_peer, next_height)) = self.next_download_target() {
            if next_height > proved_tip {
                self.state = SyncState::Downloading {
                    peer: next_peer,
                    target_height: next_height,
                };
                return;
            }
        }

        // No candidate has anything beyond `proved_tip`; any active gossip
        // rumor above `proved_tip` has been exhausted.
        if self
            .gossip_hint
            .as_ref()
            .is_some_and(|hint| hint.height > proved_tip)
        {
            self.gossip_hint = None;
            self.gossip_exhausted_at = Some((proved_tip, Instant::now()));
        }

        if self.best_peer().is_some() {
            if proved_tip > self.local_height {
                self.state = SyncState::Downloading {
                    peer,
                    target_height: proved_tip,
                };
            } else {
                self.state = SyncState::Synced;
                self.pending_request = None;
                self.pending_request_count = None;
            }
        } else {
            self.on_failure(None, failure_reason.to_string());
        }
    }

    /// Handle blocks response from a peer
    pub fn on_blocks(
        &mut self,
        peer: &PeerId,
        blocks: Vec<Block>,
        has_more: bool,
    ) -> Option<SyncAction> {
        // Measure the latency now, but credit the peer only once the batch
        // has been validated and applied (`on_blocks_applied`, #1832). An
        // empty batch carries no blocks to judge and stays neutral.
        let latency = self.reputation.take_latency(peer);
        if !blocks.is_empty() {
            self.awaiting_apply.insert(*peer, latency);
            self.discredited_apply.remove(peer);
        }

        // A response arrived, so the in-flight request (if any) is resolved:
        // clear the guard so `tick()` may issue the next batch request (#641).
        // Cleared unconditionally, including for an empty batch, so an empty
        // response does not wedge the state machine with a stuck guard.
        let requested = self.pending_request.take();
        let requested_count = self.pending_request_count.take();

        if blocks.is_empty() {
            self.on_empty_batch(peer, requested);
            return None;
        }

        let last_height = blocks.last().map(|b| b.height()).unwrap_or(0);
        debug!(
            count = blocks.len(),
            last_height,
            has_more,
            %peer,
            "Received blocks"
        );

        let active_target = match &self.state {
            SyncState::Downloading {
                peer: dp,
                target_height,
            } if dp == peer => Some(*target_height),
            _ => None,
        };

        if !has_more {
            // `has_more == false` means the peer's chain ends at `last_height`.
            if self
                .gossip_hint
                .as_ref()
                .is_some_and(|hint| hint.height > last_height)
            {
                self.remove_peer_from_gossip_hint(peer);
            }
            let false_claim = self
                .reported_heights
                .get(peer)
                .copied()
                .filter(|&claimed| claimed > last_height);
            if false_claim.is_some() {
                warn!(
                    %peer,
                    last_height,
                    ?false_claim,
                    "Peer chain ended (has_more=false) below its reported height; clamping height"
                );
                self.discredit_peer_claim(peer, last_height);
                self.discredited_apply.insert(*peer);
                if active_target.is_some() {
                    self.reconcile_after_unsubstantiated_target(
                        *peer,
                        last_height,
                        "peer chain ended below its advertised height",
                    );
                }
            } else {
                if let Some(mem) = self.peer_memory.get_mut(peer) {
                    mem.shortfall_replies = 0;
                }
                if let Some(status) = self.peer_statuses.get_mut(peer) {
                    status.height = status.height.min(last_height);
                }
                if active_target.is_some_and(|target| target > last_height) {
                    self.reconcile_after_unsubstantiated_target(
                        *peer,
                        last_height,
                        "no peer has blocks up to the gossiped height",
                    );
                }
            }
        } else if let (Some(target_height), Some(start_height)) = (active_target, requested) {
            let believed_height = self
                .peer_statuses
                .get(peer)
                .map_or(target_height, |s| s.height);
            let req_count = requested_count.unwrap_or_else(|| self.block_request_count(peer));
            let expected_count = u64::from(req_count).min(
                believed_height
                    .saturating_sub(start_height)
                    .saturating_add(1),
            ) as usize;
            let substantiated = blocks.len() >= expected_count
                || bincode::serialized_size(&blocks).unwrap_or(0) >= MAX_RESPONSE_SIZE / 2;
            if substantiated {
                if let Some(mem) = self.peer_memory.get_mut(peer) {
                    mem.shortfall_replies = 0;
                }
            } else {
                // Short sub-5-MiB trickle below the peer's claimed height:
                // an honest node running `bounded_blocks` emits at most one
                // such batch before a >=5 MiB batch, `has_more=false`, or an
                // error (#2136). Do not let single-block trickles reset empty
                // reply progress, and cap consecutive trickles at
                // `EMPTY_REPLY_THRESHOLD`.
                let count = {
                    let mem = self.peer_memory.get_or_insert(*peer, &self.connected_peers);
                    mem.shortfall_replies = mem.shortfall_replies.saturating_add(1);
                    mem.shortfall_replies
                };
                if count >= EMPTY_REPLY_THRESHOLD {
                    self.peer_memory
                        .get_or_insert(*peer, &self.connected_peers)
                        .shortfall_replies = 0;
                    let proved_tip = last_height.max(self.local_height);
                    let false_claim = self
                        .reported_heights
                        .get(peer)
                        .copied()
                        .filter(|&claimed| claimed > proved_tip);
                    warn!(
                        %peer,
                        proved_tip,
                        ?false_claim,
                        "Peer persistently trickled under-sized batches below its claimed height"
                    );
                    if false_claim.is_some() {
                        self.discredit_peer_claim(peer, proved_tip);
                        self.discredited_apply.insert(*peer);
                    } else {
                        self.peer_memory
                            .get_or_insert(*peer, &self.connected_peers)
                            .gossip_empty_height = Some(proved_tip.saturating_add(1));
                        self.remove_peer_from_gossip_hint(peer);
                        if let Some(status) = self.peer_statuses.get_mut(peer) {
                            status.height = status.height.min(proved_tip);
                        }
                    }
                    self.reconcile_after_unsubstantiated_target(
                        *peer,
                        proved_tip,
                        "peer failed to substantiate its advertised height",
                    );
                }
            }
        }

        // Return action to add blocks. The caller skips blocks it already has
        // (overlap tolerance) before applying the novel tail — see
        // `commands/run.rs`. The committed height is advanced via
        // `on_blocks_added`, which is also what anchors the next request.
        Some(SyncAction::AddBlocks(blocks))
    }

    /// Handle an empty reply to a `GetBlocks` request that started at
    /// `requested` (#2136).
    ///
    /// The peer did not have that block, whatever height is recorded for it.
    /// This holds even if we have gained the block since. Height outranks
    /// reputation in [`Self::best_peer`], so a false height would otherwise
    /// keep the download on this peer forever. Fewer than
    /// [`EMPTY_REPLY_THRESHOLD`] unsubstantiated replies are tolerated (tracked
    /// per peer across disconnects). After that the unsubstantiated claim is
    /// discarded and the node moves to a peer that is ahead, transitions to
    /// `Synced` when caught up to credible peers, or backs off if none exists.
    ///
    /// The peer loses reputation only if the height it last reported itself
    /// says it has the block. A height inferred from gossip was not its claim.
    fn on_empty_batch(&mut self, peer: &PeerId, requested: Option<u64>) {
        let is_download_peer = matches!(
            &self.state,
            SyncState::Downloading { peer: dp, .. } if dp == peer
        );
        let Some(missing) = requested.filter(|_| is_download_peer) else {
            return;
        };
        let count = {
            let mem = self.peer_memory.get_or_insert(*peer, &self.connected_peers);
            mem.shortfall_replies = mem.shortfall_replies.saturating_add(1);
            mem.shortfall_replies
        };
        if count < EMPTY_REPLY_THRESHOLD {
            return;
        }
        self.peer_memory
            .get_or_insert(*peer, &self.connected_peers)
            .shortfall_replies = 0;

        let proved_tip = missing.saturating_sub(1);
        // Forget a claim once it is disproved, so it is charged only once.
        let false_claim = self
            .reported_heights
            .get(peer)
            .copied()
            .filter(|height| *height >= missing);
        warn!(
            %peer,
            missing,
            ?false_claim,
            "Peer does not have the block it was asked for; discarding its unsubstantiated height"
        );
        if false_claim.is_some() {
            self.discredit_peer_claim(peer, proved_tip);
        } else {
            self.peer_memory
                .get_or_insert(*peer, &self.connected_peers)
                .gossip_empty_height = Some(self.local_height.saturating_add(1));
            self.remove_peer_from_gossip_hint(peer);
            if let Some(status) = self.peer_statuses.get_mut(peer) {
                status.height = status.height.min(self.local_height);
            }
        }

        let effective_tip = self.local_height;
        self.reconcile_after_unsubstantiated_target(
            *peer,
            effective_tip,
            "no peer has the next block",
        );
    }

    /// Report how a batch from `peer` (handed out by [`Self::on_blocks`]) fared
    /// when the node applied it (#1832).
    ///
    /// This is where a block response earns its reputation: a success (at the
    /// latency measured when it arrived) only for
    /// [`BatchApplyOutcome::Applied`], a failure for
    /// [`BatchApplyOutcome::Rejected`]. Before #1832 the success
    /// was recorded on arrival, so a peer serving only invalid batches scored
    /// about 50% and was never banned. Now three rejected batches in a row
    /// ban it (the ban threshold needs at least three samples).
    ///
    /// A single rejected batch deliberately does not ban outright: a block
    /// can also fail validation because this node is the one that diverged
    /// (a local bug or bad state), and then banning every peer on the first
    /// batch would only push sync onto the all-banned floor. Charging one
    /// failure per rejected batch, with no credit for it, bans a peer that
    /// keeps serving invalid blocks within three batches while each one also
    /// costs it the backoff and the download.
    ///
    /// The caller still reports forward progress with
    /// [`Self::on_blocks_added`] when any block committed.
    pub fn on_blocks_applied(&mut self, peer: &PeerId, outcome: BatchApplyOutcome) {
        let latency = self.awaiting_apply.remove(peer);
        let was_discredited = self.discredited_apply.remove(peer);
        match outcome {
            BatchApplyOutcome::Applied => {
                if !was_discredited {
                    let latency = latency.unwrap_or(Duration::from_millis(100));
                    self.reputation.record_success_with(peer, latency);
                    if let Some(mem) = self.peer_memory.get_mut(peer) {
                        mem.uncompensated_oversized = 0;
                        mem.grow_batch_limit();
                    }
                }
            }
            BatchApplyOutcome::Rejected(reason) => {
                self.on_failure(Some(peer), format!("invalid block batch: {reason}"));
            }
            BatchApplyOutcome::LocalFailure(reason) => {
                // Back off without charging the peer.
                self.on_failure(None, reason);
            }
            BatchApplyOutcome::NoProgress => self.on_zero_progress(peer),
        }
    }

    /// Called after blocks are added to ledger
    pub fn on_blocks_added(&mut self, new_height: u64) {
        self.set_local_height(new_height);

        // A batch has been committed, so any in-flight request has resolved.
        // Clear the guard so `tick()` may anchor and issue the next batch at the
        // new committed tip (#641). In the production path `on_blocks` already
        // cleared it; clearing again here is redundant-safe and keeps the guard
        // correct even if a caller advances height without routing through
        // `on_blocks`.
        self.pending_request = None;
        self.pending_request_count = None;

        // Real forward progress: reset the retry backoff so a transient failure
        // earlier in the sync does not keep recovery latency inflated (#641).
        self.retry_backoff = INITIAL_RETRY_BACKOFF;

        // Forward progress wipes the slate clean for every peer: a batch that
        // advances our tip proves the download is making progress, so no peer
        // should carry a stale consecutive-overlap count into the next batch
        // (#644).
        self.peer_overlap_counts.clear();

        // Check if we've caught up. Reaching the *original* target is not
        // enough: a higher peer height may have been learned during the
        // download (a status, or `note_gossiped_tip`), so finish or retarget
        // against the best-known peer (#1579).
        if let SyncState::Downloading { target_height, .. } = self.state {
            if new_height >= target_height && self.finish_or_retarget_download() {
                debug!(height = new_height, "Sync complete");
            }
        }
    }

    /// Leave `Downloading` once the download target has been reached: go to
    /// `Synced` only if no known peer is ahead of `local_height`, otherwise
    /// retarget the download to the best-known peer's height (#1579).
    ///
    /// `best_peer()` already excludes banned and consensus-incompatible peers,
    /// so neither can hold the node in `Downloading`. Each batch fetches up to
    /// [`BLOCKS_PER_REQUEST`] blocks, and a peer that cannot supply the next
    /// block loses its recorded height ([`Self::on_empty_batch`]), so
    /// retargeting converges.
    ///
    /// Retargeting leaves the in-flight guard untouched: an outstanding
    /// request still resolves through `on_blocks`, through
    /// [`Self::on_request_failed`] (timeouts arrive as `SyncResponse::Error`;
    /// a failure of the awaited request from the pre-retarget peer releases
    /// the guard without demoting state, #1431), or through
    /// [`Self::on_peer_disconnected`] of the peer it was sent to. The next
    /// `tick()` then requests from `local_height + 1` (#641). Returns `true`
    /// if the state became `Synced`.
    fn finish_or_retarget_download(&mut self) -> bool {
        if self
            .gossip_hint
            .as_ref()
            .is_some_and(|hint| hint.height <= self.local_height)
        {
            self.gossip_hint = None;
        }
        match self.next_download_target() {
            Some((peer, height)) if height > self.local_height => {
                debug!(
                    local_height = self.local_height,
                    new_target = height,
                    %peer,
                    "Download target reached but a peer is further ahead; retargeting (#1579)"
                );
                self.state = SyncState::Downloading {
                    peer,
                    target_height: height,
                };
                // Do NOT clear `pending_request` here. From `on_blocks_added`
                // the guard is already `None` (`on_blocks` cleared it); from
                // `tick` a request may still be in flight, and only a
                // response, a failure or a disconnect may clear the guard
                // (#641). Clearing it would issue an overlapping `GetBlocks`
                // whose reply counts a #644 zero-progress against an honest
                // peer.
                false
            }
            _ => {
                self.gossip_hint = None;
                self.state = SyncState::Synced;
                self.pending_request = None;
                self.pending_request_count = None;
                true
            }
        }
    }

    /// Handle a response batch that applied no novel blocks (pure overlap).
    ///
    /// Called by the run loop when every block in a peer's response was at or
    /// below our committed height, so the batch made zero forward progress. The
    /// overlap-tolerance path (#643) deliberately does NOT hard-fail on such a
    /// batch — a one-off duplicate near a batch boundary is benign and must be
    /// tolerated. But a peer that *persistently* ignores the requested
    /// `start_height` and keeps re-serving a range we already hold would spin
    /// the fixed-interval sync tick forever with no backoff and no reputation
    /// consequence (#644).
    ///
    /// This tracks consecutive zero-progress responses per peer. Below
    /// [`OVERLAP_THRESHOLD`] nothing happens (benign transient overlap is
    /// tolerated). At the threshold the offending peer's reputation is dinged
    /// and, if it is the current download peer:
    /// - it is rotated out in favour of an alternative unbanned peer (the sync
    ///   manager stays in `Downloading` — less disruptive than a full reset);
    ///   or
    /// - when no alternative exists, [`on_failure`] engages the jittered
    ///   exponential backoff so the tick is no longer spun in a tight loop.
    ///
    /// The counter resets after action so it does not wrap, and forward
    /// progress ([`on_blocks_added`]) or disconnect
    /// ([`on_peer_disconnected`]) clears it.
    pub fn on_zero_progress(&mut self, peer: &PeerId) {
        let count = self.peer_overlap_counts.entry(*peer).or_insert(0);
        *count += 1;
        if *count < OVERLAP_THRESHOLD {
            return;
        }
        // Reset the counter now that we are taking action, so it does not wrap
        // and a peer that keeps misbehaving is penalised once per threshold
        // window rather than on every subsequent response.
        *count = 0;

        warn!(
            %peer,
            threshold = OVERLAP_THRESHOLD,
            "Peer persistently re-serving already-held range; applying soft failure"
        );

        // Ding reputation exactly once, up front. This both records the penalty
        // and worsens the offender's selection score, so the `best_peer()` call
        // below deterministically prefers an alternative peer when one exists.
        self.reputation.request_failed(peer);

        // Only rotate/backoff when the offender is the peer we are actively
        // downloading from; a stale response from a peer we already rotated away
        // from is still worth a reputation ding but must not disturb the current
        // download.
        let is_download_peer = matches!(
            &self.state,
            SyncState::Downloading { peer: dp, .. } if dp == peer
        );

        if is_download_peer {
            // Prefer a soft rotate to a *different* unbanned peer over a full
            // `Failed` reset. Having just dinged the offender, `best_peer()`
            // returns it again only when it is the sole candidate.
            match self.best_peer() {
                Some((next_peer, _)) if next_peer != *peer => {
                    if let SyncState::Downloading { peer: dp, .. } = &mut self.state {
                        *dp = next_peer;
                    }
                    // The stale in-flight request (if any) targets the rotated
                    // peer; drop the guard so the next tick queries the new peer.
                    self.pending_request = None;
                    self.pending_request_count = None;
                }
                _ => {
                    // No alternative peer: full soft-fail with backoff. Pass
                    // `None` so `on_failure` does not double-ding the reputation
                    // already recorded above.
                    self.on_failure(None, "persistent zero-progress overlap".to_string());
                }
            }
        }
    }

    /// Handle sync failure.
    ///
    /// Transitions to `Failed` with a jittered retry deadline, then grows the
    /// backoff for the *next* failure (exponential, capped at
    /// [`MAX_RETRY_BACKOFF`]). This throttles a peer that keeps serving
    /// unusable responses instead of retrying every fixed
    /// [`INITIAL_RETRY_BACKOFF`] forever (#641). The backoff resets on the
    /// next successful batch application ([`on_blocks_added`]).
    pub fn on_failure(&mut self, peer: Option<&PeerId>, reason: String) {
        // Record failure in reputation if we know which peer failed
        if let Some(p) = peer {
            self.reputation.request_failed(p);
            warn!(%reason, %p, "Sync failed from peer");
        } else {
            warn!(%reason, "Sync failed");
        }

        // The in-flight request (if any) has resolved into a failure.
        self.pending_request = None;
        self.pending_request_count = None;
        // Any Discovery round ends here; the retry starts a fresh one in
        // which every peer is asked again (#1723).
        self.end_discovery_round();

        self.state = SyncState::Failed {
            reason,
            retry_at: Instant::now() + Self::jittered(self.retry_backoff),
        };

        // Grow the backoff for the next consecutive failure, capped.
        self.retry_backoff = (self.retry_backoff * 2).min(MAX_RETRY_BACKOFF);
    }

    /// Apply +/-25% uniform jitter to a backoff duration so many nodes failing
    /// against the same peer at once do not retry in lockstep (thundering
    /// herd).
    fn jittered(base: Duration) -> Duration {
        let millis = base.as_millis() as f64;
        // Uniform factor in [0.75, 1.25].
        let factor = rand::rng().random_range(0.75..=1.25);
        Duration::from_millis((millis * factor) as u64)
    }

    /// Record that a peer is consensus-incompatible (protocol major mismatch)
    /// and purge any height it has already advertised.
    ///
    /// Called from the run loop the moment a `PeerVersionIncompatible` event is
    /// observed — before the disconnect it triggers has necessarily landed. A
    /// stale old-protocol node may have already completed a `GetStatus`
    /// round-trip or relayed a gossiped tip, seeding `peer_statuses` with a
    /// higher (old-chain) height. Left in place, that height is picked by
    /// [`Self::best_peer`], forces the state machine into `Downloading`, and
    /// prevents `is_synced()` from ever becoming true — holding the minter's
    /// propose-gate closed on a freshly-reset chain (#998 / #1000).
    ///
    /// This both marks the peer (so any late in-flight status response or
    /// gossip is ignored — see [`Self::on_status`] /
    /// [`Self::note_gossiped_tip`]) and scrubs its current influence on the
    /// sync state machine by routing through the same teardown as a
    /// disconnect.
    pub fn mark_incompatible(&mut self, peer: PeerId) {
        let newly_marked = self.incompatible_peers.insert(peer);
        if newly_marked {
            debug!(%peer, "Marking peer consensus-incompatible; ignoring its height advertisements");
        }
        self.peer_memory.remove(&peer);
        // Scrub any height/state this peer has already contributed. If we had
        // entered `Downloading` targeting this peer's advertised (old-chain)
        // height, this resets us to `Discovery` so the next tick re-evaluates
        // against only compatible peers.
        self.on_peer_disconnected(&peer);
    }

    /// Whether `peer` has been recorded as consensus-incompatible.
    pub fn is_incompatible(&self, peer: &PeerId) -> bool {
        self.incompatible_peers.contains(peer)
    }

    /// Handle a newly established peer connection (#1832).
    ///
    /// Adds the peer to the connected set used by the all-banned floor
    /// ([`Self::ban_floor_active`]) right away instead of at the next
    /// [`Self::tick`] (~2s). Otherwise, in that window, a banned peer's status
    /// answer could still find the floor active and conclude Discovery
    /// before the newly connected unbanned peer was seen.
    pub fn on_peer_connected(&mut self, peer: PeerId) {
        self.connected_peers.insert(peer);
    }

    /// Handle peer disconnection
    pub fn on_peer_disconnected(&mut self, peer: &PeerId) {
        // Note: `self.peer_memory` is deliberately NOT cleared on disconnect so
        // adaptive batch limits (#2132), uncompensated oversized counts (#2132),
        // unsubstantiated reply counts (#2136), and discredited height ceilings
        // (#2136) survive reconnects.
        self.peer_statuses.remove(peer);
        self.reported_heights.remove(peer);
        self.awaiting_apply.remove(peer);
        self.discredited_apply.remove(peer);
        self.remove_peer_from_gossip_hint(peer);

        // Drop any consecutive-overlap count for this peer so a reconnecting
        // peer starts with a clean slate rather than inheriting a stale count
        // (#644).
        self.peer_overlap_counts.remove(peer);

        // Requests to this peer can no longer complete usefully. Drop their
        // correlation records and the status guard, so a late transport
        // failure for one of them is ignored as unknown and a reconnecting
        // peer can be queried again (#1431).
        self.status_in_flight.remove(peer);
        self.discovery_unresponsive.remove(peer);
        self.connected_peers.remove(peer);
        // If the in-flight guard awaits a block request sent to this peer
        // (e.g. the download was retargeted away from it, #1579), that request
        // will never resolve once its record is dropped; release the guard so
        // the next tick asks the current download peer.
        let awaited_from_peer = self.active_blocks_request.is_some_and(|token| {
            matches!(
                self.outstanding_requests.get(&token),
                Some((request_peer, SyncRequestKind::Blocks { start_height }))
                    if request_peer == peer && self.pending_request == Some(*start_height)
            )
        });
        if awaited_from_peer {
            self.release_blocks_guard();
        }
        self.outstanding_requests
            .retain(|_, (request_peer, _)| request_peer != peer);

        // If we were downloading from this peer, go back to discovery
        if let SyncState::Downloading {
            peer: download_peer,
            ..
        } = &self.state
        {
            if download_peer == peer {
                self.state = SyncState::Discovery;
                // The request to this peer will never complete; drop the guard
                // so a re-selected peer can be queried (#641).
                self.pending_request = None;
                self.pending_request_count = None;
            }
        }
    }

    /// Get the best peer to sync from
    ///
    /// Selection criteria (in order of priority):
    /// 1. Exclude banned peers (< 25% success rate, until the ban expires),
    ///    unless every connected compatible peer is banned (#1819, see
    ///    [`Self::ban_floor_active`])
    /// 2. Among peers at similar height (within 10 blocks), prefer better
    ///    reputation
    /// 3. For peers at very different heights, prefer higher height
    fn best_peer(&self) -> Option<(PeerId, &PeerStatus)> {
        // Filter out banned peers (subject to the all-banned floor, #1819) and
        // consensus-incompatible peers. The latter must never be selected as
        // a sync source: their advertised height is an old-chain height that
        // would drive the state machine into `Downloading` and never reach
        // `Synced` (#998 / #1000).
        let candidates: Vec<_> = self
            .peer_statuses
            .iter()
            .filter(|(peer, _)| self.is_selectable(peer))
            .collect();

        if candidates.is_empty() {
            return None;
        }

        // Find max height among candidates
        let max_height = candidates
            .iter()
            .map(|(_, status)| status.height)
            .max()
            .unwrap_or(0);

        // Height threshold: peers within this range are considered "equivalent"
        const HEIGHT_EQUIVALENCE_THRESHOLD: u64 = 10;

        // Filter to peers at or near max height
        let top_peers: Vec<_> = candidates
            .iter()
            .filter(|(_, status)| {
                status.height.saturating_add(HEIGHT_EQUIVALENCE_THRESHOLD) >= max_height
            })
            .collect();

        // Among top peers, select by reputation score (lower is better)
        top_peers
            .into_iter()
            .min_by(|(a_peer, a_status), (b_peer, b_status)| {
                // First compare heights (higher is better)
                let height_cmp = b_status.height.cmp(&a_status.height);
                if height_cmp != std::cmp::Ordering::Equal {
                    return height_cmp;
                }

                // Same height: compare reputation (lower score is better)
                let score_a = self
                    .reputation
                    .get(a_peer)
                    .map(|r| r.score())
                    .unwrap_or(500.0);
                let score_b = self
                    .reputation
                    .get(b_peer)
                    .map(|r| r.score())
                    .unwrap_or(500.0);

                score_a
                    .partial_cmp(&score_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(peer, status)| (**peer, *status))
    }

    /// Drive the state machine, returns next action to take
    pub fn tick(&mut self, connected_peers: &[PeerId]) -> Option<SyncAction> {
        // Clean up rate limiter periodically
        self.rate_limiter.cleanup();

        // Peer bans are bounded in time and never all-encompassing (#1819).
        self.connected_peers = connected_peers.iter().copied().collect();
        self.expire_reputation_bans();
        self.log_ban_floor_transition_at(Instant::now());

        // Peers excluded from a Discovery round are excluded from that round
        // only (#1723). Every transition out of `Discovery` ends the round;
        // the explicit clears on those paths cover the common cases, and this
        // catches any other path, so a later round asks every peer again.
        if !matches!(self.state, SyncState::Discovery) {
            self.end_discovery_round();
        }

        match &self.state {
            SyncState::Discovery => {
                // Consensus-incompatible peers are being torn down and their
                // (old-chain) height must never drive sync. Treat them as absent
                // for status collection and the readiness gate, but still count
                // them toward "are we connected to anyone" so a freshly-reset
                // minter whose ONLY peers are zombies concludes initial sync
                // (via the no-compatible-peer -> Synced branch below) instead of
                // waiting in Discovery forever (#998 / #1000).
                let has_connected_peer = !connected_peers.is_empty();

                // Round deadline (#1813). The clock starts with the round and
                // is pushed forward by each status request the round sends
                // (below), so it only runs out once the round has stopped
                // asking and is merely waiting. Peers still outstanding then
                // are excluded from the round (reputation-neutral, see
                // `expire_discovery_status_requests`) instead of holding the
                // round open for the full 30s transport timeout.
                //
                // Each peer is asked once per round, so the clock moves at
                // most about #peers x 2s past the round start. The exception
                // is churn: `on_peer_disconnected` forgets a peer's exclusion
                // and in-flight guard, so a peer reconnecting more often than
                // every 10s is re-asked and pushes the clock each time. Any
                // usable answer still ends the round.
                if has_connected_peer {
                    let clock = *self.discovery_round_clock.get_or_insert_with(Instant::now);
                    if clock.elapsed() >= DISCOVERY_STATUS_DEADLINE {
                        self.expire_discovery_status_requests();
                    }
                }

                // Request status only from COMPATIBLE peers we don't have status
                // for. Never round-trip an incompatible peer: its response is
                // ignored by `on_status`, so requesting it would spin Discovery
                // without ever advancing.
                //
                // Skip peers whose status request is still in flight (#1431).
                // The tick runs every ~2s and the transport timeout is 30s, so
                // re-asking a silent peer every tick piled up overlapping
                // requests. Their late failures then knocked the node out of
                // sync.
                //
                // Also skip peers whose status request already failed in this
                // round (#1723); they are asked again in the next round.
                for peer in connected_peers {
                    if self.incompatible_peers.contains(peer)
                        || self.status_in_flight.contains(peer)
                        || self.discovery_unresponsive.contains(peer)
                    {
                        continue;
                    }
                    if !self.peer_statuses.contains_key(peer) {
                        // Every peer asked gets the full deadline (#1813).
                        self.discovery_round_clock = Some(Instant::now());
                        return Some(SyncAction::RequestStatus(*peer));
                    }
                }

                // Once every COMPATIBLE connected peer has either answered or
                // failed its status request this round (vacuously true when
                // all peers are incompatible), decide. A peer that failed is
                // excluded rather than waited on, so one persistently silent
                // peer cannot hold the round open and cycle the node through
                // `Failed` (#1723). Requiring at least one connected peer
                // preserves the min-peers wait for a genuinely isolated node.
                let all_compatible_resolved = connected_peers
                    .iter()
                    .filter(|p| !self.incompatible_peers.contains(p))
                    .all(|p| {
                        self.peer_statuses.contains_key(p)
                            || self.discovery_unresponsive.contains(p)
                    });

                if has_connected_peer && all_compatible_resolved {
                    // The round resolved only through exclusions: compatible
                    // peers exist but none of them gave a usable answer. That
                    // is not evidence we are at the tip, so do not declare
                    // Synced. Fail the round as before #1723 (backoff, then a
                    // fresh round that asks every peer again). Transport
                    // failures were already charged per peer; deadline
                    // exclusions are not charged (#1813).
                    //
                    // An answer from a banned peer is not usable (#1813):
                    // `best_peer()` ignores it, so counting it here let one
                    // banned answer plus one silent peer fall through to the
                    // genesis branch below and report Synced. Usability
                    // matches `best_peer()` exactly (`is_selectable`), so when
                    // every connected compatible peer is banned their answers
                    // count (#1819): `best_peer()` then selects among them and
                    // the round downloads from a banned peer that is ahead,
                    // instead of declaring Synced through the genesis branch.
                    let any_usable_answer = connected_peers
                        .iter()
                        .any(|p| self.is_selectable(p) && self.peer_statuses.contains_key(p));
                    let any_compatible_excluded = connected_peers.iter().any(|p| {
                        !self.incompatible_peers.contains(p)
                            && self.discovery_unresponsive.contains(p)
                    });
                    if any_compatible_excluded && !any_usable_answer {
                        self.on_failure(
                            None,
                            "no connected peer answered the status request".to_string(),
                        );
                        return None;
                    }

                    self.end_discovery_round();
                    // `best_peer()` already excludes incompatible peers, so when
                    // every peer is a zombie it returns `None` and we fall to the
                    // genesis branch below. It never returns `None` merely
                    // because every peer that answered is banned: then either
                    // the all-banned floor makes them selectable, or an
                    // unbanned peer was excluded and nobody usable answered,
                    // which failed the round above (#1819).
                    if let Some((best_peer, status)) = self.best_peer() {
                        // Initial catch-up: trigger on ANY gap, NOT the
                        // near-tip hysteresis threshold. A fresh joiner at
                        // height 0 against a small tip (e.g. 9) must enter
                        // Downloading rather than jumping straight to Synced
                        // and stalling at 0 (#423). A node restarted one block
                        // behind must download that block too: it was gossiped
                        // while the node was down and will not be re-gossiped
                        // (#1579).
                        if status.height > self.local_height {
                            self.state = SyncState::Downloading {
                                peer: best_peer,
                                target_height: status.height,
                            };
                            self.pending_request = None;
                            self.pending_request_count = None;
                        } else {
                            self.state = SyncState::Synced;
                            return Some(SyncAction::Synced);
                        }
                    } else {
                        // No compatible peer to sync from — either we are the
                        // genesis node, or every connected peer is a
                        // consensus-incompatible zombie. Either way there is no
                        // valid higher chain to catch up to, so consider synced
                        // and let the propose-gate open (#1000).
                        self.state = SyncState::Synced;
                        return Some(SyncAction::Synced);
                    }
                }

                None
            }

            SyncState::Downloading { target_height, .. } => {
                // The committed height is the single source of truth for the
                // cursor: `on_blocks_added` advances it as batches land, and a
                // batch is complete once it reaches the target (#641). The
                // target may also be reached via `set_local_height` (gossip
                // applied the blocks); either way, finish only if no known peer
                // is further ahead, else retarget and keep downloading (#1579).
                if self.local_height >= *target_height && self.finish_or_retarget_download() {
                    return Some(SyncAction::Synced);
                }
                // Re-read the (possibly retargeted) download peer.
                // `finish_or_retarget_download` leaves us in `Downloading`
                // whenever it did not report `Synced`, so the `else` is
                // defensive only.
                let SyncState::Downloading { peer, .. } = &self.state else {
                    return None;
                };

                // In-flight guard: never issue a second `GetBlocks` while a
                // prior request is still awaiting a response. The fixed-interval
                // sync tick would otherwise re-request the same range every tick
                // and produce duplicate, overlapping batches (#641).
                if self.pending_request.is_some() {
                    return None;
                }

                // Request the next batch anchored at our committed tip.
                let start_height = self.local_height + 1;
                let count = self.block_request_count(peer);
                self.pending_request = Some(start_height);
                self.pending_request_count = Some(count);
                Some(SyncAction::RequestBlocks {
                    peer: *peer,
                    start_height,
                    count,
                })
            }

            SyncState::Synced => {
                // Check if we've fallen behind based on the statuses we have.
                //
                // Here we use the hysteresis threshold (`SYNC_BEHIND_THRESHOLD`)
                // rather than the gap-1 rule: an already-synced node that lags a
                // few blocks near the tip normally has that gap closed by gossip
                // of contiguous blocks, so we avoid thrashing into a redundant
                // historical download for every 1-2 block lag. A larger gap (or
                // a gossiped far-ahead tip, handled by the compact-block
                // fallback that pokes `on_status`) does re-enter catch-up.
                if let Some((best_peer, status)) = self.best_peer() {
                    if status.height > self.local_height.saturating_add(SYNC_BEHIND_THRESHOLD) {
                        self.state = SyncState::Downloading {
                            peer: best_peer,
                            target_height: status.height,
                        };
                        self.pending_request = None;
                        self.pending_request_count = None;
                        return None;
                    }
                }

                // Below-hysteresis gap that gossip has failed to close: the
                // sole-minter deadlock (#766). Evaluated once per status refresh
                // so the two observations that constitute "persistent" are a
                // full refresh interval apart — a gap gossip is genuinely
                // closing advances our height in between and never trips this.
                if self.last_status_refresh.elapsed() >= STATUS_REFRESH_INTERVAL {
                    if self.evaluate_persistent_small_gap() {
                        return None;
                    }
                    // Periodically re-poll a peer for its status. Status is
                    // request/response (not gossiped), so without this a synced
                    // node would never learn that a peer advanced and would rely
                    // solely on gossiped tip blocks to stay current. Skip
                    // incompatible peers — their status is ignored anyway — and
                    // peers that already have a status request in flight
                    // (#1431).
                    let mut compatible = connected_peers
                        .iter()
                        .filter(|p| !self.incompatible_peers.contains(p))
                        .peekable();
                    if compatible.peek().is_some() {
                        // Restart the interval even when every compatible peer
                        // is still awaiting an earlier status reply. Otherwise
                        // the #766 small-gap check would run on every tick
                        // instead of once per refresh interval.
                        self.last_status_refresh = Instant::now();
                        if let Some(peer) = compatible.find(|p| !self.status_in_flight.contains(p))
                        {
                            return Some(SyncAction::RequestStatus(*peer));
                        }
                    }
                }
                None
            }

            SyncState::Failed { retry_at, .. } => {
                if Instant::now() >= *retry_at {
                    self.state = SyncState::Discovery;
                    self.peer_statuses.clear();
                    self.gossip_hint = None;
                    self.end_discovery_round();
                    return self.tick(connected_peers);
                }

                Some(SyncAction::Wait(
                    retry_at.saturating_duration_since(Instant::now()),
                ))
            }
        }
    }
}

/// Create request-response behaviour for the sync protocol.
///
/// The behaviour is built with a [`SyncCodec`] that records request/response
/// payload bytes into the shared [`NetworkStats`] (#549), so initial-sync and
/// catch-up traffic counts toward `network_getInfo`'s `bytesSent` /
/// `bytesReceived` (previously gossipsub-only). The codec is cloned per
/// substream by libp2p; each clone shares the same atomics via the inner
/// `Arc`.
pub fn create_sync_behaviour(stats: Arc<NetworkStats>) -> request_response::Behaviour<SyncCodec> {
    let protocols = [(StreamProtocol::new(SYNC_PROTOCOL), ProtocolSupport::Full)];

    let config = request_response::Config::default().with_request_timeout(REQUEST_TIMEOUT);

    request_response::Behaviour::with_codec(SyncCodec::with_stats(stats), protocols, config)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn make_peer_id() -> PeerId {
        PeerId::random()
    }

    /// `(peer, start_height, count)` of a `RequestBlocks` action, else `None`.
    fn requested_blocks(action: Option<SyncAction>) -> Option<(PeerId, u64, u32)> {
        match action {
            Some(SyncAction::RequestBlocks {
                peer,
                start_height,
                count,
            }) => Some((peer, start_height, count)),
            _ => None,
        }
    }

    // Rate limiter tests

    #[test]
    fn test_rate_limiter_allows_initial_requests() {
        let mut limiter = SyncRateLimiter::new(5, Duration::from_secs(60));
        let peer = make_peer_id();

        for _ in 0..5 {
            assert!(limiter.check_and_record(&peer));
        }
    }

    #[test]
    fn test_rate_limiter_blocks_excess_requests() {
        let mut limiter = SyncRateLimiter::new(3, Duration::from_secs(60));
        let peer = make_peer_id();

        assert!(limiter.check_and_record(&peer));
        assert!(limiter.check_and_record(&peer));
        assert!(limiter.check_and_record(&peer));
        assert!(!limiter.check_and_record(&peer)); // Should be blocked
    }

    #[test]
    fn test_rate_limiter_tracks_peers_independently() {
        let mut limiter = SyncRateLimiter::new(2, Duration::from_secs(60));
        let peer1 = make_peer_id();
        let peer2 = make_peer_id();

        assert!(limiter.check_and_record(&peer1));
        assert!(limiter.check_and_record(&peer1));
        assert!(!limiter.check_and_record(&peer1)); // peer1 blocked

        assert!(limiter.check_and_record(&peer2)); // peer2 still allowed
        assert!(limiter.check_and_record(&peer2));
        assert!(!limiter.check_and_record(&peer2)); // peer2 now blocked
    }

    #[test]
    fn test_rate_limiter_request_count() {
        let mut limiter = SyncRateLimiter::new(10, Duration::from_secs(60));
        let peer = make_peer_id();

        assert_eq!(limiter.request_count(&peer), 0);
        limiter.check_and_record(&peer);
        assert_eq!(limiter.request_count(&peer), 1);
        limiter.check_and_record(&peer);
        assert_eq!(limiter.request_count(&peer), 2);
    }

    // Sync state machine tests

    #[test]
    fn test_sync_manager_starts_in_discovery() {
        let manager = ChainSyncManager::new(0);
        assert!(matches!(manager.state(), SyncState::Discovery));
    }

    #[test]
    fn test_sync_manager_transitions_to_downloading() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        // Report peer with much higher chain
        manager.on_status(peer, 100, [1u8; 32]);

        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 100,
                ..
            }
        ));
    }

    #[test]
    fn test_discovery_one_block_behind_downloads_the_gap_block() {
        // Issue #1579 (replaces `test_sync_manager_stays_synced_if_one_block_behind`,
        // which encoded the bug): a node restarted ONE block behind must
        // download the missing block, not report Synced and wait for gossip.
        // The block it is missing was gossiped while it was down and will not
        // be re-gossiped.
        let mut manager = ChainSyncManager::new(99);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]); // gap = 1
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 100
            },
            "a one-block gap at startup must enter Downloading, not Synced"
        );
        assert!(!manager.status_snapshot().synced);

        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 100, BLOCKS_PER_REQUEST))
        );
        manager.on_request_sent(peer);
        assert!(!manager.status_snapshot().synced, "still catching up");

        manager.on_blocks_added(100);
        assert!(manager.is_synced());
        assert!(manager.status_snapshot().synced);
    }

    #[test]
    fn test_discovery_tick_one_block_behind_downloads_after_all_peers_answer() {
        // Issue #1579, `tick` decision path: every compatible connected peer
        // has answered and the best is at local + 1. Statuses are seeded
        // directly so the decision is made by `tick`, not by `on_status`.
        let mut manager = ChainSyncManager::new(99);
        let peer_a = make_peer_id();
        let peer_b = make_peer_id();
        for (peer, height) in [(peer_a, 99), (peer_b, 100)] {
            manager.peer_statuses.insert(
                peer,
                PeerStatus {
                    height,
                    tip_hash: [1u8; 32],
                    last_updated: Instant::now(),
                },
            );
        }
        assert!(matches!(manager.state(), SyncState::Discovery));

        // The deciding tick enters Downloading (no action yet).
        assert!(manager.tick(&[peer_a, peer_b]).is_none());
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer: peer_b,
                target_height: 100
            }
        );
        assert!(!manager.status_snapshot().synced);

        assert_eq!(
            requested_blocks(manager.tick(&[peer_a, peer_b])),
            Some((peer_b, 100, BLOCKS_PER_REQUEST))
        );
        manager.on_blocks_added(100);
        assert!(manager.is_synced());
    }

    #[test]
    fn test_discovery_tick_equal_height_is_synced() {
        // Unchanged: with every peer at our height, the `tick` decision path
        // reports Synced immediately.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.peer_statuses.insert(
            peer,
            PeerStatus {
                height: 100,
                tip_hash: [1u8; 32],
                last_updated: Instant::now(),
            },
        );
        assert!(matches!(manager.tick(&[peer]), Some(SyncAction::Synced)));
        assert!(manager.is_synced());
    }

    #[test]
    fn test_failed_recovery_one_block_behind_downloads() {
        // Issue #1579: recovery from `Failed` with the best peer at local + 1
        // enters Downloading, both through `on_status` and through the
        // retry -> Discovery -> status round.
        let peer = make_peer_id();

        // `on_status` while Failed.
        let mut manager = ChainSyncManager::new(99);
        manager.on_failure(None, "test".to_string());
        manager.on_status(peer, 100, [1u8; 32]);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 100
            }
        );

        // Retry deadline passes -> Discovery -> status -> Downloading.
        let mut manager = ChainSyncManager::new(99);
        manager.on_failure(None, "test".to_string());
        if let SyncState::Failed { retry_at, .. } = &mut manager.state {
            *retry_at = Instant::now() - Duration::from_secs(1);
        }
        assert!(matches!(manager.tick(&[peer]), Some(SyncAction::RequestStatus(p)) if p == peer));
        assert!(matches!(manager.state(), SyncState::Discovery));
        manager.on_status(peer, 100, [1u8; 32]);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 100
            }
        );
        assert!(!manager.status_snapshot().synced);
    }

    #[test]
    fn test_download_retargets_via_on_blocks_added_when_peer_advanced() {
        // Issue #1579: a download that reaches its ORIGINAL target after a
        // higher peer height was learned keeps downloading instead of
        // declaring Synced.
        let mut manager = ChainSyncManager::new(98);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 99, BLOCKS_PER_REQUEST))
        );
        manager.on_request_sent(peer);

        // While downloading, gossip reveals the tip moved to 103.
        manager.note_gossiped_tip(&[peer], 103, [3u8; 32]);
        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 100,
                ..
            }
        ));

        // The batch commits the original target: retarget, not Synced.
        manager.on_blocks_added(100);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 103
            },
            "a higher peer was learned during the download; keep downloading"
        );
        assert!(!manager.status_snapshot().synced);
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 101, BLOCKS_PER_REQUEST))
        );

        manager.on_blocks_added(103);
        assert!(manager.is_synced());
    }

    #[test]
    fn test_download_retargets_via_tick_when_gossip_reached_target() {
        // Issue #1579, `tick` path: gossip advanced the committed height to
        // the original target (`set_local_height`) while a higher peer height
        // is known. `tick` must retarget and request from local + 1.
        let mut manager = ChainSyncManager::new(98);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        manager.note_gossiped_tip(&[peer], 103, [3u8; 32]);

        manager.set_local_height(100);
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 101, BLOCKS_PER_REQUEST))
        );
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 103
            }
        );
        assert!(!manager.status_snapshot().synced);

        manager.set_local_height(103);
        manager.pending_request = None; // the batch resolved
        assert!(matches!(manager.tick(&[peer]), Some(SyncAction::Synced)));
        assert!(manager.is_synced());
    }

    #[test]
    fn test_tick_retarget_keeps_in_flight_guard() {
        // Issue #1579 review: when gossip carries the ledger to the old
        // target while a `GetBlocks` is still in flight and a higher peer is
        // known, the `tick` retarget must NOT clear the #641 in-flight guard.
        // A second `GetBlocks` before the first is answered would overlap and
        // count a #644 zero-progress against an honest peer.
        let mut manager = ChainSyncManager::new(98);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 99, BLOCKS_PER_REQUEST))
        );

        // Gossip reaches the old target and reveals a higher tip while the
        // request for [99..] is still outstanding.
        manager.note_gossiped_tip(&[peer], 103, [3u8; 32]);
        manager.set_local_height(100);

        assert!(
            manager.tick(&[peer]).is_none(),
            "retarget must not issue a second GetBlocks while one is in flight"
        );
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 103
            }
        );
        assert!(
            manager.tick(&[peer]).is_none(),
            "guard must hold on every tick until the response arrives"
        );

        // The in-flight response arrives (pure overlap: the run loop applies
        // nothing). Only now may the next batch go out, from local + 1.
        assert!(manager.on_blocks(&peer, vec![], false).is_none());
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 101, BLOCKS_PER_REQUEST))
        );
    }

    #[test]
    fn test_download_finishes_when_no_peer_is_ahead() {
        // Retarget must not hold a node in Downloading when nothing is ahead:
        // reaching a target equal to the best-known height gives Synced.
        let mut manager = ChainSyncManager::new(98);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        manager.on_blocks_added(100);
        assert!(manager.is_synced());
    }

    #[test]
    fn test_download_retarget_ignores_incompatible_peer_height() {
        // `best_peer()` excludes consensus-incompatible peers, so a zombie's
        // higher advertised height cannot hold a finished download open
        // (#998 / #1000 preserved under the #1579 retarget).
        let mut manager = ChainSyncManager::new(98);
        let good = make_peer_id();
        let zombie = make_peer_id();
        manager.on_status(good, 100, [1u8; 32]);
        manager.peer_statuses.insert(
            zombie,
            PeerStatus {
                height: 5_000,
                tip_hash: [9u8; 32],
                last_updated: Instant::now(),
            },
        );
        manager.incompatible_peers.insert(zombie);
        manager.on_blocks_added(100);
        assert!(manager.is_synced());
    }

    #[test]
    fn test_sync_manager_discovery_downloads_small_gap() {
        // Issue #423: during discovery, ANY gap >= 2 must trigger Downloading,
        // even one well under the old SYNC_BEHIND_THRESHOLD (10). Pre-fix a gap
        // of 5 jumped straight to Synced and stalled.
        let mut manager = ChainSyncManager::new(95);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]); // gap = 5

        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 100,
                ..
            }
        ));
    }

    #[test]
    fn test_synced_node_uses_hysteresis_threshold() {
        // An already-Synced node that learns (via status refresh) a peer drifted
        // a few blocks ahead uses SYNC_BEHIND_THRESHOLD hysteresis, not the
        // gap-1 rule, so it does not thrash into a redundant download.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]); // equal -> Synced
        assert!(matches!(manager.state(), SyncState::Synced));

        manager.on_status(peer, 105, [1u8; 32]); // drift 5 < threshold 10
        assert!(
            matches!(manager.state(), SyncState::Synced),
            "synced node within hysteresis threshold must not re-download"
        );

        manager.on_status(peer, 120, [1u8; 32]); // drift 20 > threshold 10
        assert!(
            matches!(manager.state(), SyncState::Downloading { .. }),
            "synced node beyond hysteresis threshold must re-enter catch-up"
        );
    }

    #[test]
    fn test_sole_minter_one_block_gap_reenters_catchup_when_gossip_stalls() {
        // Regression for #766: the sole minter fell one block behind, never
        // received that block by gossip (it was minting a competing block on the
        // stale parent), so the below-hysteresis gap never closed and the chain
        // halted permanently. A 1-block gap that PERSISTS across a status
        // refresh (our height did not advance) must re-enter catch-up instead of
        // reporting `synced: true` forever.
        let mut manager = ChainSyncManager::new(2883);
        let peer = make_peer_id();

        // Reach Synced at our tip.
        manager.on_status(peer, 2883, [1u8; 32]);
        assert!(manager.is_synced());

        // Peer externalizes block 2884; we are now one block behind on a
        // different tip. The near-tip hysteresis leaves this to gossip, so we
        // stay Synced for now (no thrash on a gap gossip *might* close).
        manager.on_status(peer, 2884, [2u8; 32]);
        assert!(
            manager.is_synced(),
            "a fresh 1-block gap is initially left to gossip"
        );

        // First refresh boundary: gossip has not advanced us (still 2883). The
        // guard arms the persistence tracker and re-polls status. Still Synced.
        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);
        let action = manager.tick(&[peer]);
        assert!(
            matches!(action, Some(SyncAction::RequestStatus(p)) if p == peer),
            "first stall observation re-polls status without downloading"
        );
        assert!(
            manager.is_synced(),
            "first observation only arms the tracker"
        );

        // The re-poll confirms the peer is still one block ahead.
        manager.on_status(peer, 2884, [2u8; 32]);

        // Second refresh boundary with our height STILL at 2883: gossip had a
        // full interval and delivered nothing, so the gap is proven un-closeable
        // by gossip. Re-enter catch-up and download block 2884 from the peer.
        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);
        manager.tick(&[peer]);
        assert!(
            matches!(
                manager.state(),
                SyncState::Downloading {
                    target_height: 2884,
                    ..
                }
            ),
            "a persistent 1-block gap must re-enter catch-up (#766), got {:?}",
            manager.state()
        );
        assert!(
            !manager.status_snapshot().synced,
            "must NOT report synced:true while a peer has externalized ahead (#766)"
        );
    }

    #[test]
    fn test_small_gap_closing_via_gossip_does_not_thrash_into_download() {
        // The persistence guard must NOT fire when gossip IS closing the gap:
        // our height advances between refreshes, so the tracker resets and we
        // stay Synced (no redundant historical download). This guards against a
        // #766 fix regressing the intentional near-tip hysteresis.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        // Peer is 3 ahead (below hysteresis). First refresh arms the tracker.
        manager.on_status(peer, 103, [2u8; 32]);
        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);
        manager.tick(&[peer]);
        assert!(manager.is_synced());

        // Gossip delivered the next block: our height advances to 101. This must
        // reset the persistence tracker (gossip is working).
        manager.set_local_height(101);
        manager.on_status(peer, 103, [2u8; 32]);

        // Next refresh: because height advanced since the first observation, the
        // tracker was reset and this counts as a fresh first observation, not a
        // stall. Still Synced, no download.
        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);
        manager.tick(&[peer]);
        assert!(
            manager.is_synced(),
            "gossip advancing our height must reset the stall tracker; no download thrash"
        );
    }

    #[test]
    fn test_persistent_small_gap_ignored_off_refresh_boundary() {
        // The guard is only evaluated on the status-refresh cadence, so the two
        // observations that make a gap "persistent" are a full refresh interval
        // apart. A tick that fires before the refresh interval must not advance
        // the persistence state.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        manager.on_status(peer, 101, [2u8; 32]); // 1-block gap
        assert!(manager.is_synced());

        // Refresh timer is fresh: ticks fire but must not touch the tracker or
        // transition state, no matter how many fire.
        for _ in 0..5 {
            manager.tick(&[peer]);
        }
        assert!(
            manager.is_synced(),
            "ticks before the refresh interval must not re-enter catch-up"
        );
    }

    #[test]
    fn test_sync_manager_completes_on_caught_up() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        // Simulate adding all blocks
        manager.on_blocks_added(100);

        assert!(manager.is_synced());
    }

    #[test]
    fn test_sync_manager_handles_peer_disconnect() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        manager.on_peer_disconnected(&peer);

        // Should go back to discovery
        assert!(matches!(manager.state(), SyncState::Discovery));
    }

    #[test]
    fn test_sync_manager_tick_requests_status() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        let action = manager.tick(&[peer]);

        assert!(matches!(action, Some(SyncAction::RequestStatus(_))));
    }

    #[test]
    fn test_sync_manager_tick_requests_blocks() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);

        let action = manager.tick(&[peer]);

        assert!(matches!(
            action,
            Some(SyncAction::RequestBlocks {
                start_height: 1,
                count: 100,
                ..
            })
        ));
    }

    // Message serialization tests

    #[test]
    fn test_sync_request_serialization() {
        let request = SyncRequest::GetBlocks {
            start_height: 100,
            count: 50,
        };
        let bytes = bincode::serialize(&request).unwrap();
        let decoded: SyncRequest = bincode::deserialize(&bytes).unwrap();

        match decoded {
            SyncRequest::GetBlocks {
                start_height,
                count,
            } => {
                assert_eq!(start_height, 100);
                assert_eq!(count, 50);
            }
            _ => panic!("Wrong variant"),
        }
    }

    #[test]
    fn test_sync_response_serialization() {
        let response = SyncResponse::Status {
            height: 1000,
            tip_hash: [42u8; 32],
        };
        let bytes = bincode::serialize(&response).unwrap();
        let decoded: SyncResponse = bincode::deserialize(&bytes).unwrap();

        match decoded {
            SyncResponse::Status { height, tip_hash } => {
                assert_eq!(height, 1000);
                assert_eq!(tip_hash, [42u8; 32]);
            }
            _ => panic!("Wrong variant"),
        }
    }

    #[test]
    fn test_constants_are_reasonable() {
        assert!(MAX_REQUEST_SIZE > 0);
        assert!(MAX_RESPONSE_SIZE > MAX_REQUEST_SIZE);
        assert!(MAX_REQUESTS_PER_MINUTE > 0);
        assert!(BLOCKS_PER_REQUEST > 0);
        assert!(SYNC_BEHIND_THRESHOLD > 0);
        // The Discovery deadline must fire before the transport timeout, and
        // leave several ~2s sync ticks for a peer to answer (#1813).
        assert!(DISCOVERY_STATUS_DEADLINE < REQUEST_TIMEOUT);
        assert!(DISCOVERY_STATUS_DEADLINE >= Duration::from_secs(6));
    }

    // ========================================================================
    // Additional SyncRateLimiter tests
    // ========================================================================

    #[test]
    fn test_rate_limiter_default() {
        let mut limiter = SyncRateLimiter::default();
        let peer = make_peer_id();

        // Should use default constants
        assert_eq!(limiter.max_requests, MAX_REQUESTS_PER_MINUTE);
        assert_eq!(limiter.window, RATE_LIMIT_WINDOW);

        // Should allow initial requests
        assert!(limiter.check_and_record(&peer));
    }

    #[test]
    fn test_rate_limiter_cleanup_removes_old_entries() {
        let mut limiter = SyncRateLimiter::new(100, Duration::from_millis(50));
        let peer1 = make_peer_id();
        let peer2 = make_peer_id();

        limiter.check_and_record(&peer1);
        limiter.check_and_record(&peer2);

        assert_eq!(limiter.request_count(&peer1), 1);
        assert_eq!(limiter.request_count(&peer2), 1);

        // Wait for window to expire
        std::thread::sleep(Duration::from_millis(60));

        limiter.cleanup();

        // Both should be cleaned up
        assert_eq!(limiter.request_count(&peer1), 0);
        assert_eq!(limiter.request_count(&peer2), 0);
    }

    #[test]
    fn test_rate_limiter_partial_cleanup() {
        let mut limiter = SyncRateLimiter::new(100, Duration::from_millis(100));
        let peer = make_peer_id();

        limiter.check_and_record(&peer);
        std::thread::sleep(Duration::from_millis(60));
        limiter.check_and_record(&peer);

        // Should have 2 requests
        assert_eq!(limiter.request_count(&peer), 2);

        // Wait for first to expire but not second
        std::thread::sleep(Duration::from_millis(50));
        limiter.cleanup();

        // First request should be cleaned, second should remain
        assert_eq!(limiter.request_count(&peer), 1);
    }

    // ========================================================================
    // SyncState tests
    // ========================================================================

    #[test]
    fn test_sync_state_equality() {
        assert_eq!(SyncState::Discovery, SyncState::Discovery);
        assert_eq!(SyncState::Synced, SyncState::Synced);
        assert_ne!(SyncState::Discovery, SyncState::Synced);
    }

    #[test]
    fn test_sync_state_downloading_equality() {
        let peer = make_peer_id();
        let state1 = SyncState::Downloading {
            peer,
            target_height: 100,
        };
        let state2 = SyncState::Downloading {
            peer,
            target_height: 100,
        };
        assert_eq!(state1, state2);
    }

    // ========================================================================
    // ChainSyncManager failure and recovery tests
    // ========================================================================

    #[test]
    fn test_sync_manager_on_failure_transitions_to_failed() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        manager.on_failure(Some(&peer), "connection reset".to_string());

        match manager.state() {
            SyncState::Failed { reason, .. } => {
                assert_eq!(reason, "connection reset");
            }
            _ => panic!("Expected Failed state"),
        }
    }

    #[test]
    fn test_sync_manager_failure_without_peer() {
        let mut manager = ChainSyncManager::new(0);

        manager.on_failure(None, "network error".to_string());

        match manager.state() {
            SyncState::Failed { reason, .. } => {
                assert_eq!(reason, "network error");
            }
            _ => panic!("Expected Failed state"),
        }
    }

    #[test]
    fn test_sync_manager_failure_records_reputation() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        // Record a successful request first
        manager.reputation_mut().request_sent(peer);
        manager.reputation_mut().response_received(&peer);

        // Now record a failure
        manager.on_failure(Some(&peer), "timeout".to_string());

        let rep = manager.reputation_mut().get(&peer).unwrap();
        assert_eq!(rep.failures, 1);
        assert_eq!(rep.successes, 1);
    }

    #[test]
    fn test_sync_manager_tick_retries_after_backoff() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        // Transition to failed state with short retry
        manager.on_failure(None, "test".to_string());

        // Immediately after failure, should wait
        let action = manager.tick(&[peer]);
        assert!(matches!(action, Some(SyncAction::Wait(_))));

        // Modify retry time to be in the past (simulating time passage)
        if let SyncState::Failed { retry_at, .. } = &mut manager.state {
            // We can't mutate directly, but we can test the tick behavior
        }
    }

    #[test]
    fn test_sync_manager_set_local_height() {
        let mut manager = ChainSyncManager::new(0);

        // Set a new local height
        manager.set_local_height(500);

        // Verify by checking the discovery decision. With the local height at
        // 500 and a peer at the same height, the node is Synced. If
        // set_local_height had NOT updated the height, the peer at 500 would
        // look 500 blocks ahead of height 0 and trigger Downloading. (A peer
        // one block ahead now triggers a download too, #1579.)
        let peer = make_peer_id();
        manager.on_status(peer, 500, [1u8; 32]);

        assert!(manager.is_synced());
    }

    #[test]
    fn test_sync_manager_is_synced() {
        let mut manager = ChainSyncManager::new(100);
        assert!(!manager.is_synced());

        // Report peer at same height
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);

        assert!(manager.is_synced());
    }

    // ========================================================================
    // Consensus-incompatible peer isolation (#998 / #1000)
    // ========================================================================

    #[test]
    fn test_incompatible_peer_status_is_ignored() {
        // A consensus-incompatible peer advertising a much higher (old-chain)
        // height must NOT drive us into Downloading. Pre-fix, its height was
        // recorded and picked by best_peer(), so the manager never reached
        // Synced and the propose-gate stayed closed (#998 / #1000).
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();

        manager.mark_incompatible(zombie);
        assert!(manager.is_incompatible(&zombie));

        // Its status advertisement is dropped entirely.
        manager.on_status(zombie, 10_000, [9u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "incompatible peer's height must not trigger Downloading, state was {:?}",
            manager.state()
        );
    }

    #[test]
    fn test_mark_incompatible_scrubs_already_recorded_height() {
        // Race: the zombie completes its GetStatus round-trip (recording a high
        // height and entering Downloading) BEFORE the PeerVersionIncompatible
        // event lands. mark_incompatible must scrub that influence.
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();

        manager.on_status(zombie, 10_000, [9u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Downloading { .. }),
            "precondition: high-height status enters Downloading"
        );

        // Learning the peer is incompatible scrubs its height and resets state.
        manager.mark_incompatible(zombie);
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "mark_incompatible must reset the Downloading target sourced from the zombie"
        );

        // A late in-flight status response from the same peer is now ignored.
        manager.on_status(zombie, 10_001, [8u8; 32]);
        assert!(matches!(manager.state(), SyncState::Discovery));
    }

    #[test]
    fn test_minter_with_only_incompatible_peers_reaches_synced() {
        // The #998 6.0.0-reset incident: a freshly-reset minter (height 0) whose
        // ONLY peers are consensus-incompatible zombies advertising a higher
        // old-chain height must still complete initial sync (is_synced() -> true)
        // so its propose-gate opens. connected_peers still contains the zombie
        // (disconnect is async), so the manager must treat it as absent.
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();

        // Zombie advertises a higher height, then is flagged incompatible.
        manager.on_status(zombie, 10_000, [9u8; 32]);
        manager.mark_incompatible(zombie);

        // Drive the state machine with the zombie still in the connected set.
        let action = manager.tick(&[zombie]);
        assert!(
            matches!(action, Some(SyncAction::Synced)),
            "expected Synced action, got {action:?}"
        );
        assert!(
            manager.is_synced(),
            "a minter whose only peers are incompatible must conclude initial sync"
        );
    }

    #[test]
    fn test_incompatible_peer_not_requested_in_discovery() {
        // Discovery must not round-trip an incompatible peer for status (its
        // response is ignored anyway); with only a zombie connected it should
        // conclude Synced rather than spinning on RequestStatus.
        let mut manager = ChainSyncManager::new(5);
        let zombie = make_peer_id();
        manager.mark_incompatible(zombie);

        let action = manager.tick(&[zombie]);
        assert!(
            matches!(action, Some(SyncAction::Synced)),
            "expected Synced action, got {action:?}"
        );
        assert!(manager.is_synced());
    }

    #[test]
    fn test_incompatible_peer_excluded_from_best_peer() {
        // A compatible peer at height 100 and an incompatible zombie at height
        // 10_000: selection must ignore the zombie and sync toward the honest
        // tip only.
        let mut manager = ChainSyncManager::new(0);
        let honest = make_peer_id();
        let zombie = make_peer_id();

        manager.mark_incompatible(zombie);
        manager.on_status(zombie, 10_000, [9u8; 32]); // ignored
        manager.on_status(honest, 100, [1u8; 32]); // drives download to 100

        match manager.state() {
            SyncState::Downloading { target_height, .. } => {
                assert_eq!(
                    *target_height, 100,
                    "must target the honest peer's height, not the zombie's"
                );
            }
            other => panic!("expected Downloading toward honest peer, got {other:?}"),
        }
    }

    #[test]
    fn test_incompatible_gossiped_tip_is_ignored() {
        // A gossiped tip attributed to a connected set that contains only an
        // incompatible peer must not seed that peer's height.
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();
        manager.mark_incompatible(zombie);

        manager.note_gossiped_tip(&[zombie], 10_000, [9u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "gossiped tip from an incompatible-only peer set must not trigger catch-up"
        );
    }

    // ========================================================================
    // #1583: our own decision's parent drives a one-block catch-up
    // ========================================================================

    #[test]
    fn test_note_decided_parent_downloads_a_one_block_gap_from_synced() {
        // Synced at 100. Our decision at 102 has parent 101: a gap of ONE
        // that gossip will never close (101 was gossiped while we were
        // away). `note_gossiped_tip` ignores it; `note_decided_parent` must
        // download exactly the parent.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        manager.note_gossiped_tip(&[peer], 101, [2u8; 32]);
        assert!(
            manager.is_synced(),
            "precondition: a gossip hint leaves a one-block lag to gossip"
        );

        manager.note_decided_parent(&[peer], 101, [2u8; 32]);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 101
            }
        );
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 101, BLOCKS_PER_REQUEST))
        );
        manager.on_request_sent(peer);
        manager.on_blocks_added(101);
        assert!(manager.is_synced());
    }

    #[test]
    fn test_note_decided_parent_is_a_noop_when_the_parent_is_committed() {
        let mut manager = ChainSyncManager::new(101);
        let peer = make_peer_id();
        manager.on_status(peer, 101, [1u8; 32]);
        assert!(manager.is_synced());
        manager.note_decided_parent(&[peer], 101, [1u8; 32]);
        assert!(manager.is_synced(), "gap 0: nothing to fetch");
        manager.note_decided_parent(&[peer], 99, [1u8; 32]);
        assert!(
            manager.is_synced(),
            "parent below the tip: nothing to fetch"
        );
    }

    #[test]
    fn test_note_decided_parent_never_lowers_a_known_higher_peer() {
        // A peer already known at 110 stays the target: the parent hint is a
        // floor, not a replacement (a gossip hint keeps overwriting, as
        // before).
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 110, [1u8; 32]);
        manager.state = SyncState::Synced;
        manager.note_decided_parent(&[peer], 101, [2u8; 32]);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer,
                target_height: 110
            }
        );
    }

    #[test]
    fn test_note_decided_parent_leaves_a_download_alone_and_skips_incompatible_peers() {
        let mut manager = ChainSyncManager::new(100);
        let zombie = make_peer_id();
        manager.mark_incompatible(zombie);
        manager.note_decided_parent(&[zombie], 101, [2u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "an incompatible-only peer set must not drive catch-up"
        );

        let peer = make_peer_id();
        manager.on_status(peer, 105, [1u8; 32]);
        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 105,
                ..
            }
        ));
        manager.note_decided_parent(&[peer], 101, [2u8; 32]);
        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 105,
                ..
            }
        ));
    }

    #[test]
    fn test_incompatible_marking_persists_across_reconnect() {
        // Protocol-major compatibility is a stable property of a peer's identity.
        // A zombie that disconnects and reconnects must stay ignored so it cannot
        // churn sync/quorum on every connect.
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();

        manager.mark_incompatible(zombie);
        manager.on_peer_disconnected(&zombie);
        assert!(
            manager.is_incompatible(&zombie),
            "marking must survive disconnect"
        );

        // Reconnect + re-advertise higher height: still ignored.
        manager.on_status(zombie, 10_000, [9u8; 32]);
        assert!(matches!(manager.state(), SyncState::Discovery));
    }

    // ========================================================================
    // Best peer selection with reputation tests
    // ========================================================================

    #[test]
    fn test_sync_manager_prefers_peer_with_better_reputation() {
        let mut manager = ChainSyncManager::new(0);

        let fast_peer = make_peer_id();
        let slow_peer = make_peer_id();

        // Both at same height
        manager.on_status(fast_peer, 100, [1u8; 32]);
        manager.on_status(slow_peer, 100, [2u8; 32]);

        // Record reputation - fast peer has better latency
        for _ in 0..3 {
            manager
                .reputation_mut()
                .get_or_create(&fast_peer)
                .record_success(Duration::from_millis(50));
            manager
                .reputation_mut()
                .get_or_create(&slow_peer)
                .record_success(Duration::from_millis(500));
        }

        // Should prefer fast_peer due to better reputation
        // Reset to downloading state to re-evaluate
        manager.on_peer_disconnected(&fast_peer);
        manager.on_peer_disconnected(&slow_peer);

        manager.on_status(fast_peer, 100, [1u8; 32]);
        manager.on_status(slow_peer, 100, [2u8; 32]);

        if let SyncState::Downloading { peer, .. } = manager.state() {
            // Should pick fast_peer
            assert_eq!(*peer, fast_peer);
        }
    }

    #[test]
    fn test_sync_manager_avoids_banned_peer() {
        let mut manager = ChainSyncManager::new(0);

        let good_peer = make_peer_id();
        let bad_peer = make_peer_id();

        // Bad peer has higher chain but is banned
        manager.on_status(good_peer, 100, [1u8; 32]);
        manager.on_status(bad_peer, 200, [2u8; 32]); // Higher!

        // Ban bad_peer
        for _ in 0..4 {
            manager
                .reputation_mut()
                .get_or_create(&bad_peer)
                .record_failure();
        }

        // Reset and try again
        manager.on_peer_disconnected(&good_peer);
        manager.on_peer_disconnected(&bad_peer);

        manager.on_status(good_peer, 100, [1u8; 32]);
        manager.on_status(bad_peer, 200, [2u8; 32]);

        if let SyncState::Downloading { peer, .. } = manager.state() {
            // Should pick good_peer despite bad_peer having higher chain
            assert_eq!(*peer, good_peer);
        }
    }

    #[test]
    fn test_sync_manager_on_request_sent_tracks_latency() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_request_sent(peer);

        // Peer should now be tracked
        assert!(manager.reputation_mut().get(&peer).is_some());
    }

    // ========================================================================
    // on_blocks tests
    // ========================================================================

    #[test]
    fn test_sync_manager_on_blocks_empty() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        let action = manager.on_blocks(&peer, vec![], false);
        assert!(action.is_none());
    }

    #[test]
    fn test_sync_manager_on_blocks_defers_reputation() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);
        manager.on_request_sent(peer);

        // #1832: a response is not credited on arrival, only once its batch
        // applied (`on_blocks_applied`). An empty batch stays neutral.
        let _ = manager.on_blocks(&peer, vec![], false);
        let rep = manager.reputation_mut().get(&peer).expect("tracked");
        assert_eq!(rep.total_requests(), 0);
        assert!(manager.awaiting_apply.is_empty(), "nothing to apply");
    }

    // ========================================================================
    // Replies of the wrong type (#2139)
    // ========================================================================

    fn status_reply(height: u64) -> SyncResponse {
        SyncResponse::Status {
            height,
            tip_hash: [2; 32],
        }
    }

    #[test]
    fn status_reply_to_a_block_request_does_not_freeze_the_download() {
        let (hostile, honest) = (make_peer_id(), make_peer_id());
        let peers = [honest, hostile];
        let mut manager = ChainSyncManager::new(100);
        for failures in 1..=3 {
            manager.on_status(hostile, 1_000_000, [2; 32]);
            manager.on_status(honest, 150, [1; 32]);
            let (peer, start_height, _) =
                requested_blocks(manager.tick(&peers)).expect("a block request");
            assert_eq!(peer, hostile);
            let token =
                manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height });
            assert!(!manager.accept_reply(Some(token), &status_reply(1_000_000)));
            assert!(matches!(manager.state(), SyncState::Failed { .. }));
            assert_eq!(manager.pending_request, None);
            assert_eq!(manager.reputation.get(&hostile).unwrap().failures, failures);
        }

        // The hostile peer is banned, and the honest one supplies the blocks.
        manager.on_status(honest, 150, [1; 32]);
        let (peer, ..) = requested_blocks(manager.tick(&peers)).expect("a block request");
        assert_eq!(peer, honest);
    }

    #[test]
    fn blocks_reply_to_a_status_request_fails_that_request() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestStatus(asked)) if asked == peer
        ));
        let token = manager.on_request_dispatched(peer, SyncRequestKind::Status);
        let empty = SyncResponse::Blocks {
            blocks: vec![],
            has_more: false,
        };
        assert!(!manager.accept_reply(Some(token), &empty));
        assert!(!manager.status_in_flight.contains(&peer));
        assert_eq!(manager.reputation.get(&peer).unwrap().failures, 1);
        // The peer counts as unresponsive, so the round ends.
        manager.tick(&[peer]);
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
    }

    #[test]
    fn matching_and_untracked_replies_are_processed() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        let status = manager.on_request_dispatched(peer, SyncRequestKind::Status);
        assert!(manager.accept_reply(Some(status), &status_reply(150)));
        assert!(!manager.status_in_flight.contains(&peer));
        let blocks =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 101 });
        let reply = SyncResponse::Blocks {
            blocks: vec![],
            has_more: false,
        };
        assert!(manager.accept_reply(Some(blocks), &reply));
        // Both tokens are resolved, so a late duplicate is untracked.
        assert!(manager.accept_reply(Some(blocks), &status_reply(150)));
        assert!(manager.accept_reply(None, &status_reply(150)));
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
    }

    // ========================================================================
    // Empty replies to a request for the next block (#2136)
    // ========================================================================

    /// Tick and answer each block request until `peer` has sent `n` empty
    /// replies. Returns the peers asked.
    fn answer_empty(manager: &mut ChainSyncManager, peers: &[PeerId], n: u32) -> Vec<PeerId> {
        (0..n)
            .map(|_| {
                let (peer, start, _) = requested_blocks(manager.tick(peers)).expect("a request");
                assert_eq!(start, manager.local_height + 1);
                assert!(manager.on_blocks(&peer, vec![], false).is_none());
                peer
            })
            .collect()
    }

    #[test]
    fn empty_replies_move_the_download_to_a_peer_with_blocks() {
        let (hostile, honest) = (make_peer_id(), make_peer_id());
        let peers = [honest, hostile];
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(hostile, 1_000_000, [2; 32]);
        manager.on_status(honest, 150, [1; 32]);

        let asked = answer_empty(&mut manager, &peers, EMPTY_REPLY_THRESHOLD);
        assert!(asked.iter().all(|peer| *peer == hostile));
        assert_eq!(
            requested_blocks(manager.tick(&peers)),
            Some((honest, 101, BLOCKS_PER_REQUEST))
        );
        manager.on_blocks_added(150);
        assert!(
            manager.is_synced(),
            "the false height must not remain a target"
        );
        assert_eq!(manager.reputation.get(&hostile).unwrap().failures, 1);
        assert!(manager.reputation.get(&honest).is_none());
    }

    fn make_block_at_height(height: u64) -> Block {
        let mut block = Block::genesis();
        block.header.height = height;
        block.minting_tx.block_height = height;
        block
    }

    #[test]
    fn peer_that_repeats_a_false_height_is_banned() {
        let (hostile, honest) = (make_peer_id(), make_peer_id());
        let peers = [honest, hostile];
        let mut manager = ChainSyncManager::new(100);

        // First false claim: probed and disproved after EMPTY_REPLY_THRESHOLD
        // empty replies. Because `honest` has an undiscredited status at our
        // height, the node transitions directly to `Synced` instead of `Failed`.
        manager.on_status(honest, 100, [1; 32]);
        manager.on_status(hostile, 1_000_000, [2; 32]);
        answer_empty(&mut manager, &peers, EMPTY_REPLY_THRESHOLD);
        assert!(manager.is_synced());
        assert_eq!(manager.reputation.get(&hostile).unwrap().failures, 1);

        // Repeating the disproved claim charges reputation immediately via the
        // remembered height ceiling without pulling the node out of `Synced`.
        for expected_failures in 2..=3 {
            manager.on_status(hostile, 1_000_000, [2; 32]);
            assert!(manager.is_synced());
            assert_eq!(
                manager.reputation.get(&hostile).unwrap().failures,
                expected_failures
            );
        }
        assert!(manager.reputation.is_banned(&hostile));
        assert_eq!(manager.best_peer().unwrap().0, honest);

        // Conversely, an isolated node connected ONLY to a liar must enter
        // `Failed` rather than falsely declaring itself `Synced`.
        let lone_hostile = make_peer_id();
        let mut isolated = ChainSyncManager::new(0);
        isolated.on_status(lone_hostile, 1_000_000, [2; 32]);
        answer_empty(&mut isolated, &[lone_hostile], EMPTY_REPLY_THRESHOLD);
        assert!(matches!(isolated.state(), SyncState::Failed { .. }));
    }

    #[test]
    fn false_gossiped_height_does_not_cost_peers_reputation() {
        let peers = [make_peer_id(), make_peer_id()];
        let mut manager = ChainSyncManager::new(100);
        for peer in peers {
            manager.on_status(peer, 100, [1; 32]);
        }
        manager.note_gossiped_tip(&peers, 1_000_000, [2; 32]);

        // Honest peer statuses are untouched by the unvalidated gossip hint.
        for peer in peers {
            assert_eq!(manager.peer_statuses.get(&peer).unwrap().height, 100);
        }

        // Each peer is asked in turn; once none has block 101, the node returns
        // cleanly to `Synced` without charging any honest peer.
        let asked = answer_empty(&mut manager, &peers, 2 * EMPTY_REPLY_THRESHOLD);
        assert!(peers.iter().all(|peer| asked.contains(peer)));
        assert!(manager.is_synced());
        for peer in peers {
            assert!(manager
                .reputation
                .get(&peer)
                .is_none_or(|r| r.failures == 0));
        }
    }

    #[test]
    fn true_status_arriving_after_a_false_gossiped_height_is_not_charged() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        // The peer's own status arrives once the speculative download has
        // started. Once empty replies disprove the gossiped rumor, the peer's
        // authoritative `100` status settles the node into `Synced`, and
        // repeated bogus gossip hints at the same height are ignored.
        manager.note_gossiped_tip(&[peer], 1_000_000, [2; 32]);
        manager.on_status(peer, 100, [1; 32]);
        answer_empty(&mut manager, &[peer], EMPTY_REPLY_THRESHOLD);
        assert!(manager.is_synced());

        for i in 1..=5 {
            manager.note_gossiped_tip(&[peer], 1_000_000 + i, [2; 32]);
            assert!(
                manager.is_synced(),
                "repeated bogus gossiped tip {i} must not pull node back into Downloading"
            );
        }
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
    }

    #[test]
    fn gossip_does_not_hide_a_peers_own_false_claim() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(peer, 1_000_000, [2; 32]);
        answer_empty(&mut manager, &[peer], EMPTY_REPLY_THRESHOLD - 1);
        manager.note_gossiped_tip(&[peer], 1_000_001, [3; 32]);
        answer_empty(&mut manager, &[peer], 1);
        assert_eq!(manager.reputation.get(&peer).unwrap().failures, 1);
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
    }

    #[test]
    fn empty_replies_and_overlaps_are_counted_separately() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(peer, 150, [1; 32]);
        answer_empty(&mut manager, &[peer], EMPTY_REPLY_THRESHOLD - 1);
        manager.on_zero_progress(&peer);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
    }

    #[test]
    fn slow_empty_replies_count_while_gossip_advances_our_height() {
        // Blocks gained while the reply is outstanding, then between replies.
        for (during, between) in [(1, 0), (2, 0), (0, 1), (1, 1)] {
            let (hostile, honest) = (make_peer_id(), make_peer_id());
            let peers = [honest, hostile];
            let mut manager = ChainSyncManager::new(100);
            manager.on_status(hostile, 1_000_000, [2; 32]);
            manager.on_status(honest, 100, [1; 32]);
            for _ in 0..EMPTY_REPLY_THRESHOLD {
                assert!(matches!(manager.state(), SyncState::Downloading { .. }));
                let (asked, _, _) = requested_blocks(manager.tick(&peers)).expect("a request");
                assert_eq!(asked, hostile);
                manager.set_local_height(manager.local_height + during);
                manager.on_blocks(&hostile, vec![], false);
                manager.set_local_height(manager.local_height + between);
            }
            assert!(
                manager.is_synced(),
                "discrediting hostile must transition to Synced when caught up to honest"
            );
            assert_eq!(manager.reputation.get(&hostile).unwrap().failures, 1);
        }
    }

    #[test]
    fn false_gossiped_height_is_dropped_while_the_chain_advances() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(peer, 100, [1; 32]);
        manager.note_gossiped_tip(&[peer], 1_000_000, [2; 32]);
        for _ in 0..EMPTY_REPLY_THRESHOLD {
            answer_empty(&mut manager, &[peer], 1);
            manager.set_local_height(manager.local_height + 1);
        }
        assert!(manager.is_synced());
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
    }

    #[test]
    fn substantiated_batch_restarts_shortfall_reply_count_but_trickle_does_not() {
        // A peer that actually delivers the blocks it claimed (`expected_count`
        // = 50 blocks for 101..=150) resets its shortfall counter.
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(peer, 150, [1; 32]);
        answer_empty(&mut manager, &[peer], EMPTY_REPLY_THRESHOLD - 1);
        manager.tick(&[peer]);
        let full_batch: Vec<Block> = (101..=150).map(make_block_at_height).collect();
        manager.on_blocks(&peer, full_batch, true);
        manager.on_blocks_added(150);
        manager.on_status(peer, 200, [2; 32]);
        answer_empty(&mut manager, &[peer], EMPTY_REPLY_THRESHOLD - 1);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
    }

    #[test]
    fn unvalidated_gossiped_tip_never_overwrites_peer_reported_heights() {
        let (peer_high, peer_mid, peer_tip) = (make_peer_id(), make_peer_id(), make_peer_id());
        let peers = [peer_tip, peer_mid, peer_high];
        let mut manager = ChainSyncManager::new(100);

        manager.on_status(peer_tip, 100, [1; 32]);
        manager.on_status(peer_mid, 150, [2; 32]);
        manager.on_status(peer_high, 500, [3; 32]);

        // Neither a bogus lower gossip height nor a bogus huge gossip height
        // may overwrite any peer's own reported height in `peer_statuses`.
        manager.note_gossiped_tip(&peers, 120, [8; 32]);
        manager.note_gossiped_tip(&peers, 1_000_000, [9; 32]);

        assert_eq!(manager.peer_statuses.get(&peer_tip).unwrap().height, 100);
        assert_eq!(manager.peer_statuses.get(&peer_mid).unwrap().height, 150);
        assert_eq!(manager.peer_statuses.get(&peer_high).unwrap().height, 500);
        assert_eq!(manager.best_peer().unwrap().0, peer_high);
        assert_eq!(manager.best_peer().unwrap().1.height, 500);
    }

    #[test]
    fn repeated_false_gossiped_compact_blocks_do_not_hold_node_in_downloading() {
        let peers = [make_peer_id(), make_peer_id()];
        let mut manager = ChainSyncManager::new(100);
        for peer in peers {
            manager.on_status(peer, 100, [1; 32]);
        }
        assert!(manager.is_synced());

        // First bogus compact block triggers one bounded probe across peers,
        // then returns cleanly to `Synced`.
        manager.note_gossiped_tip(&peers, 1_000_000, [9; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
        answer_empty(&mut manager, &peers, 2 * EMPTY_REPLY_THRESHOLD);
        assert!(manager.is_synced());

        // Continuous flood of bogus high-height compact blocks cannot pull the
        // node out of `Synced`.
        for h in 1_000_001..=1_000_020 {
            manager.note_gossiped_tip(&peers, h, [9; 32]);
            assert!(manager.is_synced(), "bogus compact block {h} reopened sync");
            assert!(manager.tick(&peers).is_none());
        }

        // Genuine recovery still works: once local height advances by gossip
        // (or a peer reports a real higher status), a real catch-up gap is
        // downloaded immediately.
        manager.set_local_height(101);
        manager.on_status(peers[0], 110, [4; 32]);
        manager.note_gossiped_tip(&peers, 110, [4; 32]);
        assert_eq!(
            manager.state(),
            &SyncState::Downloading {
                peer: peers[0],
                target_height: 110
            }
        );
        let (asked, start, _) = requested_blocks(manager.tick(&peers)).expect("catch-up request");
        assert_eq!((asked, start), (peers[0], 102));
        let real_blocks: Vec<Block> = (102..=110).map(make_block_at_height).collect();
        assert!(matches!(
            manager.on_blocks(&peers[0], real_blocks, false),
            Some(SyncAction::AddBlocks(_))
        ));
        manager.on_blocks_applied(&peers[0], BatchApplyOutcome::Applied);
        manager.on_blocks_added(110);
        assert!(manager.is_synced());
    }

    #[test]
    fn trickle_single_block_with_has_more_false_clamps_claim_and_syncs() {
        let (hostile, honest) = (make_peer_id(), make_peer_id());
        let peers = [honest, hostile];
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(honest, 100, [1; 32]);
        manager.on_status(hostile, 1_000_000, [2; 32]);

        // Hostile claims 1,000,000 and delivers 1 real block at 101 before
        // gossip, with `has_more = false` (end of its actual chain).
        let (asked, start, _) = requested_blocks(manager.tick(&peers)).expect("request");
        assert_eq!((asked, start), (hostile, 101));
        let token =
            manager.on_request_dispatched(hostile, SyncRequestKind::Blocks { start_height: 101 });
        manager.on_request_resolved(token);

        let action = manager.on_blocks(&hostile, vec![make_block_at_height(101)], false);
        assert!(matches!(action, Some(SyncAction::AddBlocks(_))));
        manager.on_blocks_applied(&hostile, BatchApplyOutcome::Applied);
        manager.on_blocks_added(101);

        // Node applies block 101, discredits the 1,000,000 claim (with no
        // reputation success wash), and transitions cleanly to `Synced`.
        assert!(manager.is_synced());
        let rep = manager.reputation.get(&hostile).unwrap();
        assert_eq!((rep.successes, rep.failures), (0, 1));
    }

    #[test]
    fn trickle_single_blocks_with_forged_has_more_true_cannot_hold_downloading() {
        // Variant 1: hostile claims 1,000,000, supplies 1 block before gossip
        // with forged `has_more = true`, interleaved with empty replies.
        {
            let (hostile, honest) = (make_peer_id(), make_peer_id());
            let peers = [honest, hostile];
            let mut manager = ChainSyncManager::new(100);
            manager.on_status(honest, 100, [1; 32]);
            manager.on_status(hostile, 1_000_000, [2; 32]);

            // Strike 1: 1-block trickle at 101 with forged `has_more = true`.
            let (asked, start, _) = requested_blocks(manager.tick(&peers)).unwrap();
            assert_eq!((asked, start), (hostile, 101));
            manager.on_blocks(&hostile, vec![make_block_at_height(101)], true);
            manager.on_blocks_applied(&hostile, BatchApplyOutcome::Applied);
            manager.on_blocks_added(101);
            assert!(matches!(manager.state(), SyncState::Downloading { .. }));

            // Strike 2: empty reply while waiting for 102.
            answer_empty(&mut manager, &peers, 1);
            assert!(matches!(manager.state(), SyncState::Downloading { .. }));

            // Strike 3: another 1-block trickle at 102 with forged `has_more = true`
            // does NOT reset the count — it trips `EMPTY_REPLY_THRESHOLD` and
            // discredits `hostile`'s 1,000,000 claim!
            let (asked, start, _) = requested_blocks(manager.tick(&peers)).unwrap();
            assert_eq!((asked, start), (hostile, 102));
            manager.on_blocks(&hostile, vec![make_block_at_height(102)], true);
            manager.on_blocks_applied(&hostile, BatchApplyOutcome::Applied);
            manager.on_blocks_added(102);

            assert!(
                manager.is_synced(),
                "trickle + empty replies must not hold the node in Downloading"
            );
            assert_eq!(manager.reputation.get(&hostile).unwrap().failures, 1);
        }

        // Variant 2: hostile supplies 1 real block per request with forged
        // `has_more = true` and ZERO empty replies (delaying responses until
        // each new block is minted).
        {
            let (hostile, honest) = (make_peer_id(), make_peer_id());
            let peers = [honest, hostile];
            let mut manager = ChainSyncManager::new(100);
            manager.on_status(honest, 100, [1; 32]);
            manager.on_status(hostile, 1_000_000, [2; 32]);

            for h in 101..=(100 + u64::from(EMPTY_REPLY_THRESHOLD)) {
                let (asked, start, _) = requested_blocks(manager.tick(&peers)).unwrap();
                assert_eq!((asked, start), (hostile, h));
                let token = manager
                    .on_request_dispatched(hostile, SyncRequestKind::Blocks { start_height: h });
                manager.on_request_resolved(token);
                manager.on_blocks(&hostile, vec![make_block_at_height(h)], true);
                manager.on_blocks_applied(&hostile, BatchApplyOutcome::Applied);
                manager.on_blocks_added(h);
            }

            assert!(
                manager.is_synced(),
                "pure 1-block trickle must discredit false height and reach Synced"
            );
            assert_eq!(manager.reputation.get(&hostile).unwrap().failures, 1);
        }
    }

    #[test]
    fn alternating_disconnect_reconnect_false_height_peers_cannot_hold_downloading() {
        let (evil_a, evil_b, honest) = (make_peer_id(), make_peer_id(), make_peer_id());
        let mut manager = ChainSyncManager::new(100);
        manager.on_status(honest, 100, [1; 32]);
        assert!(manager.is_synced());

        // Turn 1: `evil_a` claims 1,000,000, sends 2 empty replies (just under
        // `EMPTY_REPLY_THRESHOLD`), then disconnects.
        manager.on_status(evil_a, 1_000_000, [2; 32]);
        answer_empty(&mut manager, &[honest, evil_a], EMPTY_REPLY_THRESHOLD - 1);
        manager.on_peer_disconnected(&evil_a);

        // Turn 2: `evil_b` connects, claims 1,000,000, sends 2 empty replies,
        // then disconnects.
        manager.on_status(evil_b, 1_000_000, [3; 32]);
        answer_empty(&mut manager, &[honest, evil_b], EMPTY_REPLY_THRESHOLD - 1);
        manager.on_peer_disconnected(&evil_b);

        // Turn 3: `evil_a` reconnects and claims 1,000,000. Its shortfall count
        // survived disconnect, so ONE more empty reply discredits it and
        // returns the node to `Synced`.
        manager.on_status(evil_a, 1_000_000, [2; 32]);
        answer_empty(&mut manager, &[honest, evil_a], 1);
        assert!(manager.is_synced());
        assert_eq!(manager.reputation.get(&evil_a).unwrap().failures, 1);
        manager.on_peer_disconnected(&evil_a);

        // Turn 4: `evil_b` reconnects and claims 1,000,000. ONE more empty
        // reply discredits `evil_b` too and returns the node to `Synced`.
        manager.on_status(evil_b, 1_000_000, [3; 32]);
        answer_empty(&mut manager, &[honest, evil_b], 1);
        assert!(manager.is_synced());
        assert_eq!(manager.reputation.get(&evil_b).unwrap().failures, 1);
        manager.on_peer_disconnected(&evil_b);

        // Further reconnects advertising 1,000,000 are immediately rejected by
        // each peer's remembered height ceiling — the node never leaves
        // `Synced`, and both colluders end up banned.
        for _ in 0..2 {
            for evil in [evil_a, evil_b] {
                manager.on_status(evil, 1_000_000, [9; 32]);
                assert!(manager.is_synced());
                manager.on_peer_disconnected(&evil);
            }
        }
        assert!(manager.reputation.is_banned(&evil_a));
        assert!(manager.reputation.is_banned(&evil_b));
    }

    // ========================================================================
    // on_zero_progress (persistent-overlap soft failure) tests (#644)
    // ========================================================================

    #[test]
    fn test_on_zero_progress_below_threshold_no_penalty() {
        // A peer that delivers fewer than OVERLAP_THRESHOLD consecutive
        // pure-overlap batches incurs no backoff and no reputation penalty:
        // benign transient overlap must be tolerated.
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        for _ in 0..(OVERLAP_THRESHOLD - 1) {
            manager.on_zero_progress(&peer);
        }

        // Still downloading from the same peer, no failure recorded.
        assert!(
            matches!(manager.state(), SyncState::Downloading { peer: p, .. } if *p == peer),
            "below threshold must stay Downloading from the same peer"
        );
        let failures = manager
            .reputation_mut()
            .get(&peer)
            .map(|r| r.failures)
            .unwrap_or(0);
        assert_eq!(failures, 0, "below threshold must not ding reputation");
    }

    #[test]
    fn test_on_zero_progress_at_threshold_dings_reputation() {
        // At OVERLAP_THRESHOLD consecutive pure-overlap batches with no
        // alternative peer available, the manager dings reputation and engages
        // the backoff path (enters Failed).
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        for _ in 0..OVERLAP_THRESHOLD {
            manager.on_zero_progress(&peer);
        }

        let failures = manager
            .reputation_mut()
            .get(&peer)
            .map(|r| r.failures)
            .unwrap_or(0);
        assert_eq!(
            failures, 1,
            "reaching the threshold must record exactly one failure"
        );
        // No alternative peer exists, so on_failure engages the backoff path.
        assert!(
            matches!(manager.state(), SyncState::Failed { .. }),
            "no alternative peer -> soft-fail into Failed with backoff"
        );
    }

    #[test]
    fn test_on_zero_progress_at_threshold_rotates_to_alternative_peer() {
        // With an alternative unbanned peer available, the offending peer is
        // rotated out and the manager stays in Downloading (not Failed).
        let mut manager = ChainSyncManager::new(0);
        let peer_a = make_peer_id();
        let peer_b = make_peer_id();
        manager.on_status(peer_a, 100, [1u8; 32]);
        manager.on_status(peer_b, 100, [2u8; 32]);

        // Identify which peer the manager chose to download from, and the other.
        let (download_peer, other_peer) = match manager.state() {
            SyncState::Downloading { peer, .. } if *peer == peer_a => (peer_a, peer_b),
            SyncState::Downloading { peer, .. } if *peer == peer_b => (peer_b, peer_a),
            other => panic!("expected Downloading, got {other:?}"),
        };

        for _ in 0..OVERLAP_THRESHOLD {
            manager.on_zero_progress(&download_peer);
        }

        // Reputation dinged, but rotated to the alternative rather than failing.
        assert_eq!(
            manager
                .reputation_mut()
                .get(&download_peer)
                .map(|r| r.failures)
                .unwrap_or(0),
            1,
            "the offending peer's reputation must be dinged"
        );
        assert!(
            matches!(manager.state(), SyncState::Downloading { peer: p, .. } if *p == other_peer),
            "an available alternative peer must be rotated in without entering Failed"
        );
    }

    #[test]
    fn test_on_zero_progress_resets_on_forward_progress() {
        // Forward progress clears the consecutive-overlap slate, so overlaps
        // that straddle a successful batch never accumulate to the threshold.
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);

        // Two overlaps (below threshold), then real forward progress.
        manager.on_zero_progress(&peer);
        manager.on_zero_progress(&peer);
        manager.on_blocks_added(50); // still below target 100 -> stays Downloading

        // Two more overlaps: the counter restarted from zero, so no penalty.
        manager.on_zero_progress(&peer);
        manager.on_zero_progress(&peer);

        assert_eq!(
            manager
                .reputation_mut()
                .get(&peer)
                .map(|r| r.failures)
                .unwrap_or(0),
            0,
            "forward progress must reset the overlap counter"
        );
        assert!(
            matches!(manager.state(), SyncState::Downloading { .. }),
            "no soft failure should fire when progress reset the counter"
        );
    }

    #[test]
    fn test_on_zero_progress_clears_on_disconnect() {
        // A reconnecting peer starts with a clean slate: overlaps from before a
        // disconnect must not carry over.
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);

        // Two overlaps (below threshold), then the peer disconnects.
        manager.on_zero_progress(&peer);
        manager.on_zero_progress(&peer);
        manager.on_peer_disconnected(&peer);
        assert!(matches!(manager.state(), SyncState::Discovery));

        // Peer reconnects and delivers two more overlaps: counter restarted.
        manager.on_status(peer, 100, [1u8; 32]);
        manager.on_zero_progress(&peer);
        manager.on_zero_progress(&peer);

        assert_eq!(
            manager
                .reputation_mut()
                .get(&peer)
                .map(|r| r.failures)
                .unwrap_or(0),
            0,
            "disconnect must clear the overlap counter for the peer"
        );
        assert!(
            matches!(manager.state(), SyncState::Downloading { .. }),
            "no soft failure should fire after a disconnect reset the counter"
        );
    }

    // ========================================================================
    // Tick state machine tests
    // ========================================================================

    #[test]
    fn test_sync_manager_tick_no_peers() {
        let mut manager = ChainSyncManager::new(0);

        let action = manager.tick(&[]);
        assert!(action.is_none());
    }

    #[test]
    fn test_sync_manager_tick_synced_detects_falling_behind() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        // Start synced
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        // Peer advances significantly
        manager.on_status(peer, 200, [2u8; 32]);

        // Tick should detect we need to sync
        manager.tick(&[peer]);

        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
    }

    #[test]
    fn test_sync_manager_download_completes_on_target() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_status(peer, 100, [1u8; 32]);

        // Simulate downloading all blocks
        manager.on_blocks_added(100);

        assert!(manager.is_synced());
    }

    // ========================================================================
    // PeerStatus tests
    // ========================================================================

    #[test]
    fn test_peer_status_clone() {
        let status = PeerStatus {
            height: 100,
            tip_hash: [42u8; 32],
            last_updated: Instant::now(),
        };

        let cloned = status.clone();
        assert_eq!(cloned.height, 100);
        assert_eq!(cloned.tip_hash, [42u8; 32]);
    }

    // ========================================================================
    // SyncAction tests
    // ========================================================================

    #[test]
    fn test_sync_action_debug() {
        let action = SyncAction::Synced;
        let debug = format!("{:?}", action);
        assert!(debug.contains("Synced"));

        let action = SyncAction::Wait(Duration::from_secs(5));
        let debug = format!("{:?}", action);
        assert!(debug.contains("Wait"));
    }

    // ========================================================================
    // SyncRequest/Response additional tests
    // ========================================================================

    #[test]
    fn test_sync_request_get_status() {
        let request = SyncRequest::GetStatus;
        let bytes = bincode::serialize(&request).unwrap();
        let decoded: SyncRequest = bincode::deserialize(&bytes).unwrap();

        assert!(matches!(decoded, SyncRequest::GetStatus));
    }

    #[test]
    fn test_sync_response_error() {
        let response = SyncResponse::Error("test error".to_string());
        let bytes = bincode::serialize(&response).unwrap();
        let decoded: SyncResponse = bincode::deserialize(&bytes).unwrap();

        match decoded {
            SyncResponse::Error(msg) => assert_eq!(msg, "test error"),
            _ => panic!("Wrong variant"),
        }
    }

    #[test]
    fn test_sync_response_blocks_empty() {
        let response = SyncResponse::Blocks {
            blocks: vec![],
            has_more: false,
        };
        let bytes = bincode::serialize(&response).unwrap();
        let decoded: SyncResponse = bincode::deserialize(&bytes).unwrap();

        match decoded {
            SyncResponse::Blocks { blocks, has_more } => {
                assert!(blocks.is_empty());
                assert!(!has_more);
            }
            _ => panic!("Wrong variant"),
        }
    }

    #[test]
    fn test_sync_protocol_constant() {
        assert_eq!(SYNC_PROTOCOL, "/botho/sync/1.0.0");
    }

    #[test]
    fn test_rate_limit_window_constant() {
        assert_eq!(RATE_LIMIT_WINDOW, Duration::from_secs(60));
    }

    #[test]
    fn test_request_timeout_constant() {
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(30));
    }

    // ========================================================================
    // Catch-up / IBD re-entry tests (#376)
    // ========================================================================

    #[test]
    fn test_synced_node_reenters_download_on_fresh_status() {
        // A node that already caught up should re-enter Downloading when a
        // fresh status shows the peer has advanced well beyond us.
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        // Initial status: peer at our height -> Synced.
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        // Our height stays 100, peer jumps to 250 (a fresh status arrives).
        manager.on_status(peer, 250, [2u8; 32]);

        assert!(matches!(
            manager.state(),
            SyncState::Downloading {
                target_height: 250,
                ..
            }
        ));
    }

    #[test]
    fn test_synced_node_refreshes_status_after_interval() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        // Reach Synced.
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        // Force the refresh timer into the past so the next tick re-polls.
        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);

        let action = manager.tick(&[peer]);
        assert!(
            matches!(action, Some(SyncAction::RequestStatus(p)) if p == peer),
            "synced node should re-request status after the refresh interval"
        );
    }

    #[test]
    fn test_synced_node_no_refresh_without_peers() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        manager.last_status_refresh =
            Instant::now() - STATUS_REFRESH_INTERVAL - Duration::from_secs(1);

        // No connected peers: nothing to request.
        let action = manager.tick(&[]);
        assert!(action.is_none());
    }

    // ========================================================================
    // SyncCodec framing tests (#411)
    //
    // Regression coverage for the transport-stability bug: the codec must not
    // call `io.close()` itself. The libp2p request-response handler owns
    // closing the substream (it half-closes the write direction *after* the
    // codec returns). Calling `close()` inside the codec raced with libp2p
    // 0.56 optimistic protocol negotiation and tore down whole connections on
    // loopback. These tests verify the round-trip still works under the
    // handler's "write, then handler closes, peer reads to EOF" contract.
    // ========================================================================

    /// Drives the codec exactly as the libp2p request-response handler does:
    /// the writer serializes via the codec, the handler then half-closes the
    /// write side, and the reader consumes until EOF. We model the closed
    /// write side with a `Cursor` over the produced bytes (which yields EOF
    /// once exhausted), proving the codec frames correctly without ever
    /// calling `io.close()` itself.
    async fn roundtrip_request(req: SyncRequest) -> SyncRequest {
        use futures::io::Cursor;

        let protocol = StreamProtocol::new(SYNC_PROTOCOL);
        let mut codec = SyncCodec::default();

        // Writer side: codec writes bytes into the buffer. The handler — not
        // the codec — is responsible for closing afterwards, so we explicitly
        // do NOT close here; we just take the written bytes.
        let mut write_buf = Cursor::new(Vec::new());
        codec
            .write_request(&protocol, &mut write_buf, req)
            .await
            .expect("write_request should succeed without closing the stream");
        let bytes = write_buf.into_inner();

        // Reader side: a Cursor yields EOF once the bytes are exhausted,
        // exactly like a peer's half-closed substream.
        let mut read_buf = Cursor::new(bytes);
        codec
            .read_request(&protocol, &mut read_buf)
            .await
            .expect("read_request should decode the framed message")
    }

    async fn roundtrip_response(resp: SyncResponse) -> SyncResponse {
        use futures::io::Cursor;

        let protocol = StreamProtocol::new(SYNC_PROTOCOL);
        let mut codec = SyncCodec::default();

        let mut write_buf = Cursor::new(Vec::new());
        codec
            .write_response(&protocol, &mut write_buf, resp)
            .await
            .expect("write_response should succeed without closing the stream");
        let bytes = write_buf.into_inner();

        let mut read_buf = Cursor::new(bytes);
        codec
            .read_response(&protocol, &mut read_buf)
            .await
            .expect("read_response should decode the framed message")
    }

    #[tokio::test]
    async fn test_codec_request_roundtrip_get_status() {
        let decoded = roundtrip_request(SyncRequest::GetStatus).await;
        assert!(matches!(decoded, SyncRequest::GetStatus));
    }

    #[tokio::test]
    async fn test_codec_request_roundtrip_get_blocks() {
        let decoded = roundtrip_request(SyncRequest::GetBlocks {
            start_height: 42,
            count: 100,
        })
        .await;
        match decoded {
            SyncRequest::GetBlocks {
                start_height,
                count,
            } => {
                assert_eq!(start_height, 42);
                assert_eq!(count, 100);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[tokio::test]
    async fn test_codec_response_roundtrip_status() {
        let decoded = roundtrip_response(SyncResponse::Status {
            height: 1234,
            tip_hash: [7u8; 32],
        })
        .await;
        match decoded {
            SyncResponse::Status { height, tip_hash } => {
                assert_eq!(height, 1234);
                assert_eq!(tip_hash, [7u8; 32]);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[tokio::test]
    async fn test_codec_response_roundtrip_blocks_empty() {
        let decoded = roundtrip_response(SyncResponse::Blocks {
            blocks: vec![],
            has_more: true,
        })
        .await;
        match decoded {
            SyncResponse::Blocks { blocks, has_more } => {
                assert!(blocks.is_empty());
                assert!(has_more);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn test_full_catchup_cycle_from_genesis() {
        // End-to-end of the state machine: genesis node discovers a peer at a
        // high height, downloads the full range in batches, and ends Synced.
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        let target = 250u64;

        // Discovery -> request status.
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestStatus(_))
        ));
        manager.on_status(peer, target, [9u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        // Drive batched downloads until synced.
        let mut height = 0u64;
        for _ in 0..100 {
            if manager.is_synced() {
                break;
            }
            match manager.tick(&[peer]) {
                Some(SyncAction::RequestBlocks {
                    start_height,
                    count,
                    ..
                }) => {
                    assert_eq!(start_height, height + 1);
                    let end = (start_height + count as u64 - 1).min(target);
                    let blocks_added = end - start_height + 1;
                    height += blocks_added;
                    manager.on_blocks_added(height);
                }
                Some(SyncAction::Synced) => break,
                other => panic!("unexpected action while downloading: {:?}", other),
            }
        }

        assert!(manager.is_synced());
        assert_eq!(height, target);
    }

    /// #541: `status_snapshot` must track the live state machine so the RPC
    /// layer can report honest sync info. Covers Discovery (no target),
    /// Downloading (target + sub-100% progress), and Synced (100%).
    #[test]
    fn test_status_snapshot_tracks_state_machine() {
        let mut manager = ChainSyncManager::new(50);
        let peer = make_peer_id();

        // Discovery with no peer status: not synced, no target tip known, so a
        // true progress percentage cannot be computed.
        let snap = manager.status_snapshot();
        assert!(!snap.synced);
        assert_eq!(snap.status, "discovering");
        assert_eq!(snap.target_height, None);
        assert_eq!(snap.progress_percent(), None);

        // Learn a peer is far ahead -> Downloading; target tip is its height.
        manager.on_status(peer, 100, [7u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
        let snap = manager.status_snapshot();
        assert!(!snap.synced);
        assert_eq!(snap.status, "syncing");
        assert_eq!(snap.local_height, 50);
        assert_eq!(snap.target_height, Some(100));
        assert_eq!(snap.progress_percent(), Some(50.0));

        // Apply blocks up to the target -> Synced; progress pins to 100.
        manager.on_blocks_added(100);
        assert!(manager.is_synced());
        let snap = manager.status_snapshot();
        assert!(snap.synced);
        assert_eq!(snap.status, "synced");
        assert_eq!(snap.progress_percent(), Some(100.0));
    }

    /// #541: `progress_percent` must clamp to 0..=100 and never fabricate a
    /// number when no target tip is known.
    #[test]
    fn test_progress_percent_clamps_and_honest() {
        // Synced always 100 regardless of heights.
        let s = SyncStatusSnapshot {
            synced: true,
            status: "synced",
            local_height: 0,
            target_height: None,
        };
        assert_eq!(s.progress_percent(), Some(100.0));

        // No target tip and not synced -> None (do not fabricate).
        let s = SyncStatusSnapshot {
            synced: false,
            status: "discovering",
            local_height: 10,
            target_height: None,
        };
        assert_eq!(s.progress_percent(), None);

        // Local ahead of (stale) target clamps to 100, never overshoots.
        let s = SyncStatusSnapshot {
            synced: false,
            status: "syncing",
            local_height: 120,
            target_height: Some(100),
        };
        assert_eq!(s.progress_percent(), Some(100.0));
    }

    // ========================================================================
    // SyncCodec byte-accounting tests (#549)
    //
    // Verify the codec records request/response payload bytes into the shared
    // NetworkStats. Sent payloads advance `bytes_sent` by the serialized size;
    // received payloads advance `bytes_received` by the bytes read off the
    // wire. A codec built without stats (Default) records nothing.
    // ========================================================================

    /// Drive a write through a stats-bearing codec, returning the bytes written
    /// and the `bytes_sent` delta the codec recorded.
    async fn write_request_with_stats(req: SyncRequest) -> (Vec<u8>, u64) {
        use futures::io::Cursor;

        let stats = Arc::new(NetworkStats::new());
        let mut codec = SyncCodec::with_stats(Arc::clone(&stats));
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);

        let mut write_buf = Cursor::new(Vec::new());
        codec
            .write_request(&protocol, &mut write_buf, req)
            .await
            .expect("write_request should succeed");
        (write_buf.into_inner(), stats.bytes_sent())
    }

    #[tokio::test]
    async fn test_codec_write_request_records_sent_bytes() {
        let req = SyncRequest::GetBlocks {
            start_height: 42,
            count: 100,
        };
        let expected = bincode::serialize(&req).unwrap().len() as u64;
        let (bytes, recorded) = write_request_with_stats(req).await;

        // Sent counter advanced by exactly the serialized payload size.
        assert_eq!(recorded, expected);
        assert_eq!(recorded, bytes.len() as u64);
    }

    #[tokio::test]
    async fn test_codec_write_response_records_sent_bytes() {
        use futures::io::Cursor;

        let resp = SyncResponse::Status {
            height: 1234,
            tip_hash: [7u8; 32],
        };
        let expected = bincode::serialize(&resp).unwrap().len() as u64;

        let stats = Arc::new(NetworkStats::new());
        let mut codec = SyncCodec::with_stats(Arc::clone(&stats));
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);

        let mut write_buf = Cursor::new(Vec::new());
        codec
            .write_response(&protocol, &mut write_buf, resp)
            .await
            .expect("write_response should succeed");

        assert_eq!(stats.bytes_sent(), expected);
        assert_eq!(stats.bytes_received(), 0, "write must not touch received");
    }

    #[tokio::test]
    async fn test_codec_read_request_records_received_bytes() {
        use futures::io::Cursor;

        // Produce the wire bytes via a no-stats codec, then read them back
        // through a stats-bearing codec and assert the received counter.
        let req = SyncRequest::GetBlocks {
            start_height: 7,
            count: 50,
        };
        let wire = bincode::serialize(&req).unwrap();
        let expected = wire.len() as u64;

        let stats = Arc::new(NetworkStats::new());
        let mut codec = SyncCodec::with_stats(Arc::clone(&stats));
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);

        let mut read_buf = Cursor::new(wire);
        let decoded = codec
            .read_request(&protocol, &mut read_buf)
            .await
            .expect("read_request should decode");

        assert!(matches!(decoded, SyncRequest::GetBlocks { .. }));
        assert_eq!(stats.bytes_received(), expected);
        assert_eq!(stats.bytes_sent(), 0, "read must not touch sent");
    }

    #[tokio::test]
    async fn test_codec_read_response_records_received_bytes() {
        use futures::io::Cursor;

        let resp = SyncResponse::Status {
            height: 99,
            tip_hash: [1u8; 32],
        };
        let wire = bincode::serialize(&resp).unwrap();
        let expected = wire.len() as u64;

        let stats = Arc::new(NetworkStats::new());
        let mut codec = SyncCodec::with_stats(Arc::clone(&stats));
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);

        let mut read_buf = Cursor::new(wire);
        codec
            .read_response(&protocol, &mut read_buf)
            .await
            .expect("read_response should decode");

        assert_eq!(stats.bytes_received(), expected);
    }

    #[tokio::test]
    async fn test_default_codec_records_nothing() {
        use futures::io::Cursor;

        // A Default codec (no stats handle) must be a no-op for accounting and
        // must still round-trip correctly.
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);
        let mut codec = SyncCodec::default();

        let mut write_buf = Cursor::new(Vec::new());
        codec
            .write_request(&protocol, &mut write_buf, SyncRequest::GetStatus)
            .await
            .expect("write_request should succeed");
        let bytes = write_buf.into_inner();
        assert!(!bytes.is_empty());

        let mut read_buf = Cursor::new(bytes);
        let decoded = codec
            .read_request(&protocol, &mut read_buf)
            .await
            .expect("read_request should decode");
        assert!(matches!(decoded, SyncRequest::GetStatus));
    }

    #[tokio::test]
    async fn test_codec_clones_share_stats() {
        use futures::io::Cursor;

        // libp2p clones the codec per substream; all clones must share the same
        // atomics (via the inner Arc) so accounting is cumulative across them.
        let stats = Arc::new(NetworkStats::new());
        let codec = SyncCodec::with_stats(Arc::clone(&stats));
        let protocol = StreamProtocol::new(SYNC_PROTOCOL);

        let req = SyncRequest::GetStatus;
        let one = bincode::serialize(&req).unwrap().len() as u64;

        let mut a = codec.clone();
        let mut b = codec.clone();

        let mut buf_a = Cursor::new(Vec::new());
        a.write_request(&protocol, &mut buf_a, SyncRequest::GetStatus)
            .await
            .unwrap();
        let mut buf_b = Cursor::new(Vec::new());
        b.write_request(&protocol, &mut buf_b, SyncRequest::GetStatus)
            .await
            .unwrap();

        assert_eq!(stats.bytes_sent(), one * 2);
    }

    // ========================================================================
    // In-flight request guard + exponential backoff (#641)
    // ========================================================================

    /// The sync tick fires on a fixed interval. While a `GetBlocks` request is
    /// in flight, a subsequent `tick()` must NOT issue a duplicate request for
    /// the same range — the pre-#641 behavior that produced overlapping batches
    /// and a retry loop at the batch boundary.
    #[test]
    fn test_tick_does_not_duplicate_request_while_in_flight() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        // First tick issues a request anchored at local_height + 1.
        let first = manager.tick(&[peer]);
        assert!(
            matches!(
                first,
                Some(SyncAction::RequestBlocks {
                    start_height: 1,
                    ..
                })
            ),
            "first tick should request blocks from height 1, got {first:?}"
        );

        // A second (and third) tick BEFORE the response arrives must be a no-op:
        // the in-flight guard suppresses the duplicate request.
        assert!(
            manager.tick(&[peer]).is_none(),
            "second tick must not issue a duplicate request while one is pending"
        );
        assert!(
            manager.tick(&[peer]).is_none(),
            "third tick must not issue a duplicate request while one is pending"
        );
    }

    /// After a response is applied (`on_blocks` + `on_blocks_added`), the guard
    /// clears and the next tick issues a fresh request anchored at the new
    /// committed tip — not the stale start height.
    #[test]
    fn test_tick_reissues_after_response_anchored_at_new_tip() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);

        // Request [1..], guard set.
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 1,
                ..
            })
        ));
        assert!(
            manager.tick(&[peer]).is_none(),
            "guard suppresses duplicate"
        );

        // Response arrives for the first 100 blocks: clear the guard and advance
        // the committed height.
        manager.on_blocks_added(100);

        // Next tick issues a request anchored at the NEW tip (101), proving the
        // cursor tracks committed height and re-anchoring does not repeat 1.
        let next = manager.tick(&[peer]);
        assert!(
            matches!(
                next,
                Some(SyncAction::RequestBlocks {
                    start_height: 101,
                    ..
                })
            ),
            "next request must be anchored at local_height + 1 = 101, got {next:?}"
        );
    }

    /// `set_local_height` (called on every sync tick) must NOT re-anchor an
    /// in-flight request. Pre-#641 it reset a separate `download_height`
    /// cursor, which — combined with the fixed tick — re-issued a duplicate
    /// request at the same start height.
    #[test]
    fn test_set_local_height_does_not_reanchor_in_flight_request() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 300, [1u8; 32]);

        // Request [101..], guard set.
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 101,
                ..
            })
        ));

        // The tick loop refreshes local height from the (unchanged) ledger while
        // the response is still in flight. This must remain a no-op.
        manager.set_local_height(100);
        assert!(
            manager.tick(&[peer]).is_none(),
            "refreshing local height must not re-issue the in-flight request"
        );
    }

    /// A pure-overlap response (server re-serves a range we already committed)
    /// must not wedge the state machine: `on_blocks` clears the guard even
    /// though the caller applies nothing, and the next tick makes forward
    /// progress anchored at the real tip. This is the unit-level analogue of
    /// the #641 duplicate-batch scenario.
    #[test]
    fn test_overlap_response_clears_guard_and_makes_progress() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);

        // First batch [1..100] applied.
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 1,
                ..
            })
        ));
        manager.on_blocks_added(100);

        // Second request [101..], guard set.
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 101,
                ..
            })
        ));

        // A duplicate/overlapping empty-tail response arrives. `on_blocks` with
        // an empty batch clears the guard and returns no action (the caller
        // applies nothing and does NOT fail).
        assert!(manager.on_blocks(&peer, vec![], false).is_none());
        assert!(
            !matches!(manager.state(), SyncState::Failed { .. }),
            "a pure-overlap response must not push the manager into Failed"
        );

        // The guard is cleared, so the next tick re-requests from the real tip.
        let next = manager.tick(&[peer]);
        assert!(
            matches!(
                next,
                Some(SyncAction::RequestBlocks {
                    start_height: 101,
                    ..
                })
            ),
            "after an overlap response the next tick must re-request from 101, got {next:?}"
        );
    }

    /// `on_failure` must grow the retry backoff exponentially (capped) and push
    /// out the retry deadline, so a peer serving unusable responses is not
    /// hammered every fixed interval (#641).
    #[test]
    fn test_on_failure_exponential_backoff() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        // Backoff starts at the initial value.
        assert_eq!(manager.retry_backoff, INITIAL_RETRY_BACKOFF);

        let mut prev = manager.retry_backoff;
        // Five consecutive failures: backoff doubles until the cap.
        for i in 0..5 {
            manager.on_failure(Some(&peer), format!("failure {i}"));
            let now = manager.retry_backoff;
            if prev < MAX_RETRY_BACKOFF {
                assert!(
                    now > prev || now == MAX_RETRY_BACKOFF,
                    "backoff must grow toward the cap: {prev:?} -> {now:?}"
                );
            }
            assert!(
                now <= MAX_RETRY_BACKOFF,
                "backoff must never exceed the cap: {now:?}"
            );
            prev = now;
        }

        // Terminal value is the cap.
        assert_eq!(manager.retry_backoff, MAX_RETRY_BACKOFF);
        // And the guard is cleared on failure.
        assert_eq!(manager.pending_request, None);
    }

    /// A successful batch application resets the backoff so recovery latency is
    /// not permanently inflated by an earlier transient failure (#641).
    #[test]
    fn test_backoff_resets_on_progress() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        manager.on_failure(Some(&peer), "boom".to_string());
        manager.on_failure(Some(&peer), "boom".to_string());
        assert!(manager.retry_backoff > INITIAL_RETRY_BACKOFF);

        manager.on_blocks_added(50);
        assert_eq!(
            manager.retry_backoff, INITIAL_RETRY_BACKOFF,
            "forward progress must reset the retry backoff"
        );
    }

    /// The in-flight guard must not survive a peer disconnect while
    /// downloading: the request to the departed peer will never complete,
    /// so a re-selected peer must be queryable.
    #[test]
    fn test_peer_disconnect_clears_in_flight_guard() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);

        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestBlocks {
                start_height: 1,
                ..
            })
        ));

        // Downloading peer drops -> back to Discovery, guard cleared.
        manager.on_peer_disconnected(&peer);
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert_eq!(manager.pending_request, None);
    }

    // ========================================================================
    // Request correlation: stale failures must not demote (#1431)
    // ========================================================================

    /// Dispatch whatever `tick()` asked for, recording it like the run loop,
    /// and return its token.
    fn dispatch(manager: &mut ChainSyncManager, action: Option<SyncAction>) -> SyncRequestToken {
        match action {
            Some(SyncAction::RequestStatus(peer)) => {
                manager.on_request_dispatched(peer, SyncRequestKind::Status)
            }
            Some(SyncAction::RequestBlocks {
                peer, start_height, ..
            }) => manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height }),
            other => panic!("expected a request action, got {other:?}"),
        }
    }

    /// One sync tick whose request action is dispatched as the run loop would.
    fn tick_dispatch(manager: &mut ChainSyncManager, peers: &[PeerId]) -> SyncRequestToken {
        let action = manager.tick(peers);
        dispatch(manager, action)
    }

    /// Regression 1: a status request that times out after the node already
    /// reached `Synced` (caught up via another peer or gossip) must leave it
    /// `Synced`, with no `Failed` state and no backoff growth.
    #[test]
    fn test_late_status_failure_after_synced_keeps_synced() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();

        // Discovery: one status round trip, at the tip -> Synced.
        let first = tick_dispatch(&mut manager, &[peer]);
        manager.on_request_resolved(first);
        manager.on_status(peer, 100, [1u8; 32]);
        assert!(manager.is_synced());

        // Periodic refresh: a status request goes out and the peer goes quiet.
        manager.last_status_refresh = Instant::now() - STATUS_REFRESH_INTERVAL;
        let refresh = tick_dispatch(&mut manager, &[peer]);
        // Meanwhile gossip keeps the node at the tip.
        manager.set_local_height(101);
        assert!(manager.tick(&[peer]).is_none());
        assert!(manager.is_synced());
        let backoff = manager.retry_backoff;

        // 30s later the transport reports the timeout.
        let applied = manager.on_request_failed(Some(refresh), "Timeout".to_string());

        assert!(!applied, "a late status failure must not run on_failure");
        assert!(
            manager.is_synced(),
            "late status failure demoted a synced node"
        );
        assert_eq!(manager.status_snapshot().status, "synced");
        assert_eq!(manager.retry_backoff, backoff, "backoff must not grow");
        assert!(
            !manager.status_in_flight.contains(&peer),
            "guard must clear"
        );
    }

    /// Regression 2: during a newer download, a failure from an old peer/old
    /// request must leave the current peer, target, and in-flight guard
    /// intact.
    #[test]
    fn test_stale_request_failure_keeps_current_download() {
        let mut manager = ChainSyncManager::new(0);
        let old_peer = make_peer_id();
        let new_peer = make_peer_id();

        // Download from old_peer; its block request is in flight.
        manager.on_status(old_peer, 50, [1u8; 32]);
        let old_blocks = tick_dispatch(&mut manager, &[old_peer]);
        // A status refresh to old_peer is also outstanding.
        let old_status = manager.on_request_dispatched(old_peer, SyncRequestKind::Status);

        // old_peer drops; new_peer (higher) becomes the download source and
        // its request is in flight.
        manager.on_peer_disconnected(&old_peer);
        manager.on_status(new_peer, 300, [2u8; 32]);
        let new_blocks = tick_dispatch(&mut manager, &[new_peer]);
        let expected_state = SyncState::Downloading {
            peer: new_peer,
            target_height: 300,
        };
        assert_eq!(*manager.state(), expected_state);
        assert_eq!(manager.pending_request, Some(1));

        // The transport now reports both old requests as failed.
        assert!(!manager.on_request_failed(Some(old_blocks), "Connection closed".into()));
        assert!(!manager.on_request_failed(Some(old_status), "Connection closed".into()));

        assert_eq!(
            *manager.state(),
            expected_state,
            "current download disturbed"
        );
        assert_eq!(manager.pending_request, Some(1), "in-flight guard cleared");
        assert!(
            manager.tick(&[new_peer]).is_none(),
            "guard must still suppress a duplicate request"
        );

        // The genuinely current request is still tracked and still active.
        assert!(manager.on_request_failed(Some(new_blocks), "Timeout".into()));
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
    }

    #[test]
    fn legacy_archive_adaptive_batch_limit_persists_across_ranges_and_grows_gradually() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(696);
        manager.on_status(peer, 800, [0; 32]);
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 697, BLOCKS_PER_REQUEST))
        );
        let token =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 697 });
        manager.on_response_too_large(Some(token));
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 697, 50))
        );
        let retry_token =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 697 });
        // Duplicate failure on already-resolved `token` is ignored.
        manager.on_response_too_large(Some(token));
        assert!(manager.tick(&[peer]).is_none());

        // Step down once more (`50 -> 25`), then commit a full 25-block batch.
        manager.on_response_too_large(Some(retry_token));
        assert_eq!(
            requested_blocks(manager.tick(&[peer])),
            Some((peer, 697, 25))
        );
        let working_token =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 697 });
        manager.on_request_resolved(working_token);
        let batch: Vec<Block> = (697..=721).map(make_block_at_height).collect();
        manager.on_blocks(&peer, batch, true);
        manager.on_blocks_applied(&peer, BatchApplyOutcome::Applied);
        manager.on_blocks_added(721);

        // Next range reuses the working size and steps up gradually (`25 -> 31`)
        // instead of jumping back to `BLOCKS_PER_REQUEST` (100).
        let (_, next_start, next_count) =
            requested_blocks(manager.tick(&[peer])).expect("next range request");
        assert_eq!(next_start, 722);
        assert!(
            next_count > 25 && next_count < BLOCKS_PER_REQUEST,
            "expected gradual step-up from 25, got {next_count}"
        );
        // Other peers retain the full default request count.
        assert_eq!(
            manager.block_request_count(&make_peer_id()),
            BLOCKS_PER_REQUEST
        );
    }

    #[test]
    fn repeated_oversized_replies_charge_reputation_and_rotate_to_healthy_peer() {
        let (oversized, healthy) = (make_peer_id(), make_peer_id());
        let peers = [oversized, healthy];
        let mut manager = ChainSyncManager::new(0);
        manager.on_status(oversized, 500, [1; 32]);
        manager.on_status(healthy, 500, [2; 32]);

        let (initial, other) = match manager.state() {
            SyncState::Downloading { peer, .. } if *peer == oversized => (oversized, healthy),
            SyncState::Downloading { peer, .. } if *peer == healthy => (healthy, oversized),
            state => panic!("expected Downloading, got {state:?}"),
        };

        // After `OVERSIZED_PENALTY_THRESHOLD` uncompensated oversized replies,
        // `initial` takes a reputation failure and the download rotates to `other`.
        for _ in 0..OVERSIZED_PENALTY_THRESHOLD {
            let (asked, start, _) = requested_blocks(manager.tick(&peers)).unwrap();
            assert_eq!((asked, start), (initial, 1));
            let token =
                manager.on_request_dispatched(initial, SyncRequestKind::Blocks { start_height: 1 });
            manager.on_response_too_large(Some(token));
        }

        assert_eq!(manager.reputation.get(&initial).unwrap().failures, 1);
        assert_eq!(
            requested_blocks(manager.tick(&peers)),
            Some((other, 1, BLOCKS_PER_REQUEST))
        );
    }

    #[test]
    fn oversized_batch_limit_and_penalty_persist_across_disconnect_reconnect() {
        let peer = make_peer_id();
        let mut manager = ChainSyncManager::new(0);
        manager.on_status(peer, 500, [1; 32]);

        // Send 2 oversized replies (`100 -> 50 -> 25`), then disconnect before
        // hitting the 3-strike penalty or `count == 1`.
        for expected_count in [100, 50] {
            let (asked, start, count) = requested_blocks(manager.tick(&[peer])).unwrap();
            assert_eq!((asked, start, count), (peer, 1, expected_count));
            let token =
                manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 1 });
            manager.on_response_too_large(Some(token));
        }
        assert!(manager
            .reputation
            .get(&peer)
            .is_none_or(|r| r.failures == 0));
        manager.on_peer_disconnected(&peer);

        // Reconnect: must resume at `count = 25` (NOT `100`), and the very next
        // oversized reply hits `OVERSIZED_PENALTY_THRESHOLD` and charges failure #1.
        manager.on_status(peer, 500, [1; 32]);
        let (_, _, count) = requested_blocks(manager.tick(&[peer])).unwrap();
        assert_eq!(count, 25, "batch_limit must survive disconnect");
        let token =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 1 });
        manager.on_response_too_large(Some(token));
        assert_eq!(manager.reputation.get(&peer).unwrap().failures, 1);

        // Keep disconnecting/reconnecting while sending oversized replies:
        // steps down `12 -> 6 -> 3 -> 1`, fails at `1` (failure #2), and on the
        // next `count = 1` retry takes failure #3 and is banned.
        for expected_count in [12, 6, 3, 1] {
            manager.on_peer_disconnected(&peer);
            manager.on_status(peer, 500, [1; 32]);
            let (_, _, count) = requested_blocks(manager.tick(&[peer])).unwrap();
            assert_eq!(count, expected_count);
            let token =
                manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 1 });
            manager.on_response_too_large(Some(token));
        }
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        assert_eq!(manager.reputation.get(&peer).unwrap().failures, 2);

        manager.on_status(peer, 500, [1; 32]);
        let (_, _, count) = requested_blocks(manager.tick(&[peer])).unwrap();
        assert_eq!(count, 1, "single-block ceiling must persist after failure");
        let token =
            manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height: 1 });
        manager.on_response_too_large(Some(token));
        assert_eq!(manager.reputation.get(&peer).unwrap().failures, 3);
        assert!(manager.reputation.is_banned(&peer));
    }

    #[test]
    fn honest_dense_archive_stepping_down_to_single_block_stays_usable_without_ban() {
        // Simulates a lone honest legacy archive whose blocks are ~6 MiB each:
        // any request with `count >= 2` exceeds 10 MiB (`ResponseTooLarge`),
        // while `count == 1` succeeds and commits.
        let archive = make_peer_id();
        let mut manager = ChainSyncManager::new(0);
        manager.on_status(archive, 200, [1; 32]);

        let mut oversized_downloads = 0u32;
        while manager.local_height < 10 {
            let (asked, start, count) = requested_blocks(manager.tick(&[archive]))
                .expect("honest dense archive must remain downloadable");
            assert_eq!(asked, archive);
            let token = manager.on_request_dispatched(
                archive,
                SyncRequestKind::Blocks {
                    start_height: start,
                },
            );
            if count >= 2 {
                oversized_downloads += 1;
                manager.on_response_too_large(Some(token));
            } else {
                assert_eq!(count, 1);
                manager.on_request_resolved(token);
                let action = manager.on_blocks(&archive, vec![make_block_at_height(start)], true);
                assert!(matches!(action, Some(SyncAction::AddBlocks(_))));
                manager.on_blocks_applied(&archive, BatchApplyOutcome::Applied);
                manager.on_blocks_added(start);
            }
            assert!(
                !manager.reputation.is_banned(&archive),
                "honest dense archive must never be banned"
            );
        }

        // Initial climb-down `100->50->25->12->6->3->1` is 6 oversized replies,
        // plus at most 1 gentle `2->1` probe per subsequent block = 15 total
        // across 10 blocks (vs 60 without remembered adaptive batch_limit!).
        assert_eq!(oversized_downloads, 15);
        let rep = manager.reputation.get(&archive).unwrap();
        assert_eq!(rep.successes, 10);
        assert_eq!(rep.failures, 1);
    }

    /// A peer chooses the height it advertises. No value may stop the node,
    /// whether it is joining the network or already synced.
    #[test]
    fn extreme_advertised_heights_do_not_overflow() {
        for height in [u64::MAX, u64::MAX - 1, u64::MAX - 9] {
            for synced in [false, true] {
                let (hostile, honest) = (make_peer_id(), make_peer_id());
                let peers = [honest, hostile];
                let mut manager = ChainSyncManager::new(100);
                if synced {
                    manager.on_status(honest, 100, [1; 32]);
                    assert!(matches!(manager.state(), SyncState::Synced));
                }
                manager.on_status(hostile, height, [2; 32]);
                manager.on_status(honest, 150, [1; 32]);
                let (_, start_height, _) =
                    requested_blocks(manager.tick(&peers)).expect("a block request");
                assert_eq!(start_height, 101);
            }
        }
    }

    /// Regression 2b: an old block request to the SAME peer, superseded by a
    /// newer one, does not clear the newer request's guard.
    #[test]
    fn test_superseded_block_request_same_peer_is_ignored() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 300, [1u8; 32]);

        let first = tick_dispatch(&mut manager, &[peer]);
        // The first batch is answered and applied, and the next request goes
        // out. The first token is never resolved (a late failure for it
        // arrives instead, e.g. a stream error after the reply).
        manager.pending_request = None;
        manager.on_blocks_added(100);
        let second = tick_dispatch(&mut manager, &[peer]);
        assert_eq!(manager.pending_request, Some(101));

        assert!(!manager.on_request_failed(Some(first), "late".into()));
        assert_eq!(manager.pending_request, Some(101));
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));

        // The second request is still the active one: its failure applies.
        assert!(manager.on_request_failed(Some(second), "Timeout".into()));
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
    }

    /// Sets up a download from `a` whose block request is in flight, then
    /// gossip reaches `a`'s tip and the tick retargets the download to the
    /// higher peer `b` while the guard still awaits `a`'s request (#1579).
    fn retargeted_download(
        manager: &mut ChainSyncManager,
        a: PeerId,
        b: PeerId,
    ) -> SyncRequestToken {
        manager.on_status(a, 50, [1u8; 32]);
        let token = tick_dispatch(manager, &[a, b]);
        manager.on_status(b, 300, [2u8; 32]);
        manager.set_local_height(50);
        assert!(manager.tick(&[a, b]).is_none(), "retarget keeps the guard");
        assert_eq!(
            *manager.state(),
            SyncState::Downloading {
                peer: b,
                target_height: 300
            }
        );
        assert_eq!(manager.pending_request, Some(1));
        token
    }

    /// Whether a `RequestBlocks` to `peer` from height 51 goes out within a
    /// few ticks.
    fn requests_blocks_within_ticks(
        manager: &mut ChainSyncManager,
        peers: &[PeerId],
        peer: PeerId,
    ) -> bool {
        (0..5).any(|_| {
            matches!(
                manager.tick(peers),
                Some(SyncAction::RequestBlocks { peer: p, start_height: 51, .. }) if p == peer
            )
        })
    }

    /// Judge regression (#1431): after a retarget to a new peer, the old
    /// peer's timeout of the awaited request must release the in-flight
    /// guard so the download resumes from the new peer.
    #[test]
    fn retarget_then_old_peer_timeout_recovers() {
        let mut manager = ChainSyncManager::new(0);
        let (a, b) = (make_peer_id(), make_peer_id());
        let token = retargeted_download(&mut manager, a, b);

        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert_eq!(manager.pending_request, None, "guard must be released");
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
        assert!(
            requests_blocks_within_ticks(&mut manager, &[a, b], b),
            "download stalled after old peer timeout"
        );
    }

    /// Judge regression (#1431): after a retarget to a new peer, the old
    /// peer disconnecting (its late failure then unknown) must release the
    /// in-flight guard so the download resumes from the new peer.
    #[test]
    fn retarget_then_old_peer_disconnect_recovers() {
        let mut manager = ChainSyncManager::new(0);
        let (a, b) = (make_peer_id(), make_peer_id());
        let token = retargeted_download(&mut manager, a, b);

        manager.on_peer_disconnected(&a);
        assert!(!manager.on_request_failed(Some(token), "Connection closed".into()));
        assert_eq!(manager.pending_request, None, "guard must be released");
        assert!(
            requests_blocks_within_ticks(&mut manager, &[b], b),
            "download stalled after old peer disconnect"
        );
    }

    /// Regression 3: repeated 2s Discovery ticks emit exactly one
    /// `RequestStatus` per peer until the response, failure, or disconnect.
    /// Afterwards the peer can be requested again.
    #[test]
    fn test_discovery_status_request_is_bounded_per_peer() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();

        let token = tick_dispatch(&mut manager, &[peer]);
        for _ in 0..15 {
            assert!(
                manager.tick(&[peer]).is_none(),
                "no duplicate status request while one is in flight"
            );
        }

        // Failure: the peer is excluded from the round (#1723). It was the
        // only peer, so nobody answered and the next tick backs off ...
        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(manager.tick(&[peer]).is_none());
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        // ... and after the retry deadline, the peer is asked again.
        manager.state = SyncState::Failed {
            reason: "test".into(),
            retry_at: Instant::now(),
        };
        let retry = manager.tick(&[peer]);
        assert!(
            matches!(retry, Some(SyncAction::RequestStatus(p)) if p == peer),
            "peer must be re-requestable after its failure, got {retry:?}"
        );
        let token = dispatch(&mut manager, retry);
        assert!(manager.tick(&[peer]).is_none());

        // Disconnect clears the guard too.
        manager.on_peer_disconnected(&peer);
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestStatus(p)) if p == peer
        ));
        // The disconnected request's late failure is now unknown and ignored.
        assert!(!manager.on_request_failed(Some(token), "Connection closed".into()));
    }

    /// Regression 3b: a status response clears the guard (both via the
    /// response itself and the token), so the peer is not re-requested in
    /// Discovery but is eligible for the next synced refresh.
    #[test]
    fn test_status_response_clears_in_flight_guard() {
        let mut manager = ChainSyncManager::new(10);
        let peer = make_peer_id();
        let token = tick_dispatch(&mut manager, &[peer]);
        assert!(manager.status_in_flight.contains(&peer));

        manager.on_request_resolved(token);
        manager.on_status(peer, 10, [1u8; 32]);
        assert!(!manager.status_in_flight.contains(&peer));
        assert!(manager.is_synced());

        // The synced refresh can poll this peer again.
        manager.last_status_refresh = Instant::now() - STATUS_REFRESH_INTERVAL;
        assert!(matches!(
            manager.tick(&[peer]),
            Some(SyncAction::RequestStatus(p)) if p == peer
        ));
    }

    /// The synced refresh skips a peer whose earlier status request is still
    /// in flight and polls another one instead.
    #[test]
    fn test_synced_refresh_skips_peer_with_status_in_flight() {
        let mut manager = ChainSyncManager::new(10);
        let slow = make_peer_id();
        let other = make_peer_id();
        manager.on_status(slow, 10, [1u8; 32]);
        manager.state = SyncState::Synced;
        manager.on_request_dispatched(slow, SyncRequestKind::Status);

        manager.last_status_refresh = Instant::now() - STATUS_REFRESH_INTERVAL;
        assert!(matches!(
            manager.tick(&[slow, other]),
            Some(SyncAction::RequestStatus(p)) if p == other
        ));

        // With every peer in flight, no request goes out, and the refresh
        // interval still restarts (the #766 check stays one interval apart).
        manager.on_request_dispatched(other, SyncRequestKind::Status);
        manager.last_status_refresh = Instant::now() - STATUS_REFRESH_INTERVAL;
        assert!(manager.tick(&[slow, other]).is_none());
        assert!(manager.last_status_refresh.elapsed() < STATUS_REFRESH_INTERVAL);
    }

    /// Regression 4: a failure of the ACTIVE block request still records the
    /// reputation failure, enters `Failed`, and grows the backoff. A node that
    /// is behind is never reported synced.
    #[test]
    fn test_active_block_request_failure_still_fails() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);
        let token = tick_dispatch(&mut manager, &[peer]);
        let backoff = manager.retry_backoff;

        assert!(manager.on_request_failed(Some(token), "Timeout".into()));

        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        assert!(!manager.is_synced());
        assert_eq!(manager.status_snapshot().status, "stalled");
        assert_eq!(manager.pending_request, None);
        assert!(manager.retry_backoff > backoff, "backoff must grow");
        let rep = manager.reputation_mut().get(&peer).expect("tracked");
        assert!(rep.failures > 0, "reputation failure must be recorded");
    }

    /// Regression 4b: a node behind its peers whose download peer
    /// disconnects goes back to Discovery, never to Synced. A late failure
    /// for that request is ignored and does not change this.
    #[test]
    fn test_disconnected_behind_node_is_not_synced() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);
        let token = tick_dispatch(&mut manager, &[peer]);

        manager.on_peer_disconnected(&peer);
        assert!(!manager.on_request_failed(Some(token), "Connection closed".into()));
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(!manager.is_synced());
        // With no connected peers, Discovery waits rather than declaring sync.
        assert!(manager.tick(&[]).is_none());
        assert!(!manager.is_synced());
    }

    /// A failure with an unknown (or missing, or already-resolved) request id
    /// is ignored without any state change.
    #[test]
    fn test_unknown_request_failure_is_ignored() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        manager.on_status(peer, 250, [1u8; 32]);
        let token = tick_dispatch(&mut manager, &[peer]);
        let state = manager.state().clone();
        let backoff = manager.retry_backoff;

        assert!(!manager.on_request_failed(None, "Timeout".into()));
        assert!(!manager.on_request_failed(Some(SyncRequestToken(u64::MAX)), "Timeout".into()));
        assert_eq!(*manager.state(), state);
        assert_eq!(manager.pending_request, Some(1));
        assert_eq!(manager.retry_backoff, backoff);

        // Each token is consumed by its first failure: a duplicate delivery
        // is unknown.
        assert!(manager.on_request_failed(Some(token), "Timeout".into()));
        let failed_state = manager.state().clone();
        let backoff = manager.retry_backoff;
        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert_eq!(*manager.state(), failed_state);
        assert_eq!(manager.retry_backoff, backoff);
    }

    /// While `Failed`, a late status failure must not push the retry deadline
    /// out again. Repeated pushes are what kept nodes `stalled`.
    #[test]
    fn test_late_status_failure_while_failed_keeps_deadline() {
        let mut manager = ChainSyncManager::new(0);
        let peer = make_peer_id();
        let status_token = manager.on_request_dispatched(peer, SyncRequestKind::Status);
        manager.on_failure(Some(&peer), "earlier failure".into());
        let SyncState::Failed { retry_at, .. } = manager.state().clone() else {
            panic!("expected Failed");
        };
        let backoff = manager.retry_backoff;

        assert!(!manager.on_request_failed(Some(status_token), "Timeout".into()));

        assert!(
            matches!(manager.state(), SyncState::Failed { retry_at: r, .. } if *r == retry_at),
            "retry deadline must not move"
        );
        assert_eq!(manager.retry_backoff, backoff);
    }

    // ------------------------------------------------------------------
    // #1723: a silent peer is excluded from the Discovery round
    // ------------------------------------------------------------------

    /// Seed `peer`'s status as already known while still in `Discovery`,
    /// as after a download peer disconnects (the other peers' statuses
    /// survive the drop back to `Discovery`). This lets the round be
    /// concluded by `tick`, not by `on_status`.
    fn seed_discovery_status(manager: &mut ChainSyncManager, peer: PeerId, height: u64) {
        manager.peer_statuses.insert(
            peer,
            PeerStatus {
                height,
                tip_hash: [7u8; 32],
                last_updated: Instant::now(),
            },
        );
        assert!(matches!(manager.state(), SyncState::Discovery));
    }

    /// Acceptance (#1723): with two peers, one at the tip that answered and
    /// one whose status request fails, Discovery concludes `Synced` without
    /// entering `Failed`, and the backoff does not grow.
    #[test]
    fn test_discovery_failed_peer_excluded_concludes_synced() {
        let mut manager = ChainSyncManager::new(100);
        let silent = make_peer_id();
        let good = make_peer_id();
        seed_discovery_status(&mut manager, good, 100);
        let backoff = manager.retry_backoff;

        // The silent peer is asked and its request fails.
        let token = tick_dispatch(&mut manager, &[silent, good]);
        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "a single status failure must not fail the round"
        );

        // The round concludes from the peer that answered.
        assert!(matches!(
            manager.tick(&[silent, good]),
            Some(SyncAction::Synced)
        ));
        assert!(manager.is_synced());
        assert_eq!(manager.retry_backoff, backoff, "backoff must not grow");
        assert!(manager.discovery_unresponsive.is_empty(), "round ended");
        let rep = manager.reputation_mut().get(&silent).expect("tracked");
        assert_eq!(rep.failures, 1, "the failure is still recorded once");
    }

    /// Acceptance (#1723), ahead variant: the answering peer is ahead, so
    /// Discovery concludes `Downloading` from it, never `Failed`.
    #[test]
    fn test_discovery_failed_peer_excluded_downloads_from_responder() {
        let mut manager = ChainSyncManager::new(100);
        let silent = make_peer_id();
        let good = make_peer_id();
        seed_discovery_status(&mut manager, good, 150);

        let token = tick_dispatch(&mut manager, &[silent, good]);
        assert!(!manager.on_request_failed(Some(token), "Connection closed".into()));
        assert!(manager.tick(&[silent, good]).is_none());

        assert_eq!(
            *manager.state(),
            SyncState::Downloading {
                peer: good,
                target_height: 150
            }
        );
        // The download proceeds from the responder.
        assert!(matches!(
            manager.tick(&[silent, good]),
            Some(SyncAction::RequestBlocks { peer, start_height: 101, .. }) if peer == good
        ));
    }

    /// #1723: a status failure that lands before the other peer has even
    /// been asked does not fail the round. The failed peer is not re-asked
    /// in the same round, the other peer is, and its answer concludes it.
    #[test]
    fn test_discovery_early_failure_asks_remaining_peer() {
        let mut manager = ChainSyncManager::new(100);
        let silent = make_peer_id();
        let good = make_peer_id();

        let first = tick_dispatch(&mut manager, &[silent, good]);
        assert!(!manager.on_request_failed(Some(first), "Connection closed".into()));
        assert!(matches!(manager.state(), SyncState::Discovery));

        let second = manager.tick(&[silent, good]);
        assert!(
            matches!(second, Some(SyncAction::RequestStatus(p)) if p == good),
            "the remaining peer must be asked, got {second:?}"
        );
        let second = dispatch(&mut manager, second);
        // While the good peer's reply is pending the round stays open.
        assert!(manager.tick(&[silent, good]).is_none());
        assert!(matches!(manager.state(), SyncState::Discovery));

        manager.on_request_resolved(second);
        manager.on_status(good, 100, [1u8; 32]);
        assert!(manager.is_synced());
        assert!(manager.discovery_unresponsive.is_empty(), "round ended");
    }

    /// #1723: a node no peer answers is never reported synced. With no
    /// connected peers it waits in Discovery. When every connected peer
    /// fails its status request the round fails (as before) and the next
    /// round asks every peer again.
    #[test]
    fn test_discovery_no_responders_is_not_synced() {
        let mut manager = ChainSyncManager::new(100);
        for _ in 0..10 {
            assert!(manager.tick(&[]).is_none());
        }
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(!manager.is_synced());

        let (a, b) = (make_peer_id(), make_peer_id());
        let ta = tick_dispatch(&mut manager, &[a, b]);
        let tb = tick_dispatch(&mut manager, &[a, b]);
        let backoff = manager.retry_backoff;
        assert!(!manager.on_request_failed(Some(ta), "Timeout".into()));
        // b is still in flight: the round stays open.
        assert!(manager.tick(&[a, b]).is_none());
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(!manager.on_request_failed(Some(tb), "Timeout".into()));

        // Nobody answered: Failed, not Synced, and the backoff grows.
        assert!(manager.tick(&[a, b]).is_none());
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        assert!(!manager.is_synced());
        assert!(manager.retry_backoff > backoff, "backoff must grow");
        for peer in [a, b] {
            let rep = manager.reputation_mut().get(&peer).expect("tracked");
            assert_eq!(rep.failures, 1, "one reputation failure per peer");
        }

        // The next round re-includes both peers.
        manager.state = SyncState::Failed {
            reason: "test".into(),
            retry_at: Instant::now(),
        };
        assert!(matches!(manager.tick(&[a, b]), Some(SyncAction::RequestStatus(p)) if p == a));
        manager.on_request_dispatched(a, SyncRequestKind::Status);
        assert!(matches!(manager.tick(&[a, b]), Some(SyncAction::RequestStatus(p)) if p == b));
    }

    /// #1723: a round made only of consensus-incompatible peers still
    /// concludes `Synced` (#1000), and an excluded compatible peer next to
    /// them does not count as an answer.
    #[test]
    fn test_discovery_excluded_peer_with_only_zombies_fails() {
        let mut manager = ChainSyncManager::new(0);
        let zombie = make_peer_id();
        let silent = make_peer_id();
        manager.mark_incompatible(zombie);

        let token = tick_dispatch(&mut manager, &[zombie, silent]);
        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert!(manager.tick(&[zombie, silent]).is_none());
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        assert!(!manager.is_synced());

        // Zombies alone: unchanged #1000 behaviour.
        let mut zombies_only = ChainSyncManager::new(0);
        zombies_only.mark_incompatible(zombie);
        assert!(matches!(
            zombies_only.tick(&[zombie]),
            Some(SyncAction::Synced)
        ));
    }

    /// #1723: an excluded peer that recovers is used again. A late answer
    /// within the round counts (here it concludes the round), and once
    /// Synced the status refresh polls it again; if it is now far ahead the
    /// node downloads from it.
    ///
    /// This test does not pin the per-peer `discovery_unresponsive.remove` in
    /// `on_status`: a usable answer always ends the round, which clears the
    /// whole set anyway. That removal is pinned by
    /// `test_discovery_late_answer_counts_like_an_on_time_answer` (#1813).
    #[test]
    fn test_discovery_failed_peer_recovers() {
        let mut manager = ChainSyncManager::new(100);
        let flaky = make_peer_id();
        let good = make_peer_id();
        seed_discovery_status(&mut manager, good, 105);

        // Within the round: fail, then a late answer arrives.
        let token = tick_dispatch(&mut manager, &[flaky, good]);
        assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
        assert!(manager.discovery_unresponsive.contains(&flaky));
        manager.on_status(flaky, 100, [3u8; 32]);
        // good (105) is ahead, so the answer drove the catch-up and ended the
        // round (clearing every exclusion).
        assert!(manager.discovery_unresponsive.is_empty());
        assert!(matches!(manager.state(), SyncState::Downloading { peer, .. } if *peer == good));
        manager.on_peer_disconnected(&good);
        manager.peer_statuses.clear();
        assert!(matches!(manager.state(), SyncState::Discovery));

        // A fresh round: flaky fails again, good answers at the tip.
        let t_flaky = tick_dispatch(&mut manager, &[flaky, good]);
        assert!(!manager.on_request_failed(Some(t_flaky), "Timeout".into()));
        let t_good = tick_dispatch(&mut manager, &[flaky, good]);
        manager.on_request_resolved(t_good);
        manager.on_status(good, 100, [1u8; 32]);
        assert!(manager.is_synced());
        assert!(manager.discovery_unresponsive.is_empty());

        // The synced refresh polls flaky again; it now answers far ahead.
        manager.last_status_refresh = Instant::now() - STATUS_REFRESH_INTERVAL;
        let refresh = manager.tick(&[flaky, good]);
        assert!(
            matches!(refresh, Some(SyncAction::RequestStatus(p)) if p == flaky),
            "the recovered peer must be polled again, got {refresh:?}"
        );
        let t_refresh = dispatch(&mut manager, refresh);
        manager.on_request_resolved(t_refresh);
        let ahead = 100 + SYNC_BEHIND_THRESHOLD + 5;
        manager.on_status(flaky, ahead, [4u8; 32]);
        assert_eq!(
            *manager.state(),
            SyncState::Downloading {
                peer: flaky,
                target_height: ahead
            }
        );
    }

    // ------------------------------------------------------------------
    // #1813: banned answers, the Discovery round deadline, late answers
    // ------------------------------------------------------------------

    /// Ban `peer` the way the node does: enough failures with no success.
    fn ban(manager: &mut ChainSyncManager, peer: PeerId) {
        for _ in 0..3 {
            manager.reputation_mut().request_failed(&peer);
        }
        assert!(manager.reputation_mut().is_banned(&peer));
    }

    /// Put the round's deadline clock `ago` in the past (mocked clock).
    fn age_round_clock(manager: &mut ChainSyncManager, ago: Duration) {
        manager.discovery_round_clock = Some(Instant::now() - ago);
    }

    /// #1813: an answer from a banned peer is not a usable answer. One
    /// banned peer answering (here even ahead of us) plus one silent peer
    /// fails the round instead of reporting Synced via the genesis branch.
    #[test]
    fn test_discovery_banned_answer_with_silent_peer_fails() {
        let mut manager = ChainSyncManager::new(0);
        let banned = make_peer_id();
        let silent = make_peer_id();
        ban(&mut manager, banned);
        let peers = [banned, silent];

        let t_banned = tick_dispatch(&mut manager, &peers);
        let t_silent = tick_dispatch(&mut manager, &peers);
        manager.on_request_resolved(t_banned);
        manager.on_status(banned, 50, [9u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Discovery),
            "a banned answer must not conclude the round"
        );

        let backoff = manager.retry_backoff;
        assert!(!manager.on_request_failed(Some(t_silent), "Timeout".into()));
        assert!(manager.tick(&peers).is_none());
        assert!(
            matches!(manager.state(), SyncState::Failed { .. }),
            "banned answer + silent peer must fail, got {:?}",
            manager.state()
        );
        assert!(!manager.is_synced());
        assert!(manager.retry_backoff > backoff, "nobody usable answered");
    }

    /// #1813: a peer still silent at the round deadline is excluded from the
    /// round, so it concludes from the peer that answered well before the
    /// 30s transport timeout. The backoff does not grow, no reputation
    /// failure is recorded, and the transport's own timeout for the same
    /// request, arriving later, is ignored (so nothing is charged at all).
    #[test]
    fn test_discovery_deadline_excludes_silent_peer() {
        let mut manager = ChainSyncManager::new(100);
        let silent = make_peer_id();
        let good = make_peer_id();
        let peers = [silent, good];
        seed_discovery_status(&mut manager, good, 100);
        let backoff = manager.retry_backoff;

        let t_silent = tick_dispatch(&mut manager, &peers);
        // Just short of the deadline the round keeps waiting, and the silent
        // peer is not asked again (#1431).
        age_round_clock(
            &mut manager,
            DISCOVERY_STATUS_DEADLINE - Duration::from_secs(1),
        );
        for _ in 0..3 {
            assert!(manager.tick(&peers).is_none());
        }
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(manager.status_in_flight.contains(&silent));

        // Deadline reached: the round concludes from the responder.
        age_round_clock(&mut manager, DISCOVERY_STATUS_DEADLINE);
        assert!(matches!(manager.tick(&peers), Some(SyncAction::Synced)));
        assert!(manager.is_synced());
        assert_eq!(manager.retry_backoff, backoff, "backoff must not grow");
        assert!(manager.discovery_unresponsive.is_empty(), "round ended");
        assert_eq!(manager.discovery_round_clock, None, "round ended");
        let failures = |m: &mut ChainSyncManager| m.reputation_mut().get(&silent).unwrap().failures;
        assert_eq!(failures(&mut manager), 0, "the deadline is not charged");

        // The transport timeout lands later: unknown, ignored, no charge.
        assert!(!manager.on_request_failed(Some(t_silent), "Timeout".into()));
        assert_eq!(failures(&mut manager), 0);
        assert!(manager.is_synced());
    }

    /// #1813: if nobody answered by the deadline the round fails and the
    /// backoff grows, as for explicit failures. Each peer is asked at most
    /// once per round, before and after the deadline.
    #[test]
    fn test_discovery_deadline_with_no_responders_fails() {
        let mut manager = ChainSyncManager::new(100);
        let (a, b) = (make_peer_id(), make_peer_id());
        let peers = [a, b];

        let ta = tick_dispatch(&mut manager, &peers);
        let tb = tick_dispatch(&mut manager, &peers);
        for _ in 0..5 {
            assert!(manager.tick(&peers).is_none(), "no re-ask within the round");
        }

        let backoff = manager.retry_backoff;
        age_round_clock(&mut manager, DISCOVERY_STATUS_DEADLINE);
        assert!(manager.tick(&peers).is_none());
        assert!(matches!(manager.state(), SyncState::Failed { .. }));
        assert!(!manager.is_synced());
        assert!(manager.retry_backoff > backoff, "backoff must grow");
        // Late transport timeouts are ignored; the deadline charged nothing.
        assert!(!manager.on_request_failed(Some(ta), "Timeout".into()));
        assert!(!manager.on_request_failed(Some(tb), "Timeout".into()));
        for peer in peers {
            let rep = manager.reputation_mut().get(&peer).expect("tracked");
            assert_eq!(rep.failures, 0, "no reputation failure at the deadline");
        }

        // The next round asks each peer exactly once again.
        manager.state = SyncState::Failed {
            reason: "test".into(),
            retry_at: Instant::now(),
        };
        let first = manager.tick(&peers);
        assert!(matches!(first, Some(SyncAction::RequestStatus(p)) if p == a));
        dispatch(&mut manager, first);
        let second = manager.tick(&peers);
        assert!(matches!(second, Some(SyncAction::RequestStatus(p)) if p == b));
        dispatch(&mut manager, second);
        assert!(manager.tick(&peers).is_none());
    }

    /// #1813: the deadline counts from the round's latest status request,
    /// so a peer asked late in the round (here: it connected late) still
    /// gets the full deadline, and is not expired along with the earlier one.
    #[test]
    fn test_discovery_deadline_counts_from_latest_request() {
        let mut manager = ChainSyncManager::new(100);
        let early = make_peer_id();
        let late = make_peer_id();

        tick_dispatch(&mut manager, &[early]);
        age_round_clock(&mut manager, DISCOVERY_STATUS_DEADLINE);

        // The early peer expires; the late peer is asked in the same tick.
        let ask = manager.tick(&[early, late]);
        assert!(
            matches!(ask, Some(SyncAction::RequestStatus(p)) if p == late),
            "the late peer must be asked, got {ask:?}"
        );
        let t_late = dispatch(&mut manager, ask);
        assert!(manager.discovery_unresponsive.contains(&early));

        // The late peer has its own full deadline.
        for _ in 0..3 {
            assert!(manager.tick(&[early, late]).is_none());
        }
        assert!(matches!(manager.state(), SyncState::Discovery));
        assert!(!manager.discovery_unresponsive.contains(&late));

        manager.on_request_resolved(t_late);
        manager.on_status(late, 100, [2u8; 32]);
        assert!(manager.is_synced());
    }

    /// #1813: a peer that failed and then answered late in the same round
    /// counts as having answered, so the round ends exactly as if it had
    /// answered on time.
    ///
    /// Under #1813 this pinned the per-peer `discovery_unresponsive.remove`
    /// in `on_status`, observable only when a banned peer's answer left the
    /// round open. Since #1819 a lone banned peer is selectable (the
    /// all-banned floor), so its answer concludes the round in `on_status`
    /// either way, and that line no longer changes any outcome; the parity
    /// check is kept as a regression test of the late-answer path.
    #[test]
    fn test_discovery_late_answer_counts_like_an_on_time_answer() {
        fn round(late: bool) -> SyncState {
            let mut manager = ChainSyncManager::new(100);
            let peer = make_peer_id();
            ban(&mut manager, peer);
            let token = tick_dispatch(&mut manager, &[peer]);
            if late {
                assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
                assert!(manager.discovery_unresponsive.contains(&peer));
            } else {
                manager.on_request_resolved(token);
            }
            manager.on_status(peer, 100, [5u8; 32]);
            assert!(
                !manager.discovery_unresponsive.contains(&peer),
                "an answer re-includes the peer"
            );
            manager.tick(&[peer]);
            manager.state().clone()
        }

        let on_time = round(false);
        let late = round(true);
        assert_eq!(
            std::mem::discriminant(&on_time),
            std::mem::discriminant(&late),
            "late answer: {late:?}, on-time answer: {on_time:?}"
        );
    }

    /// #1813 (PR #1815 review): the round deadline must not ban slow peers.
    /// A peer this node never downloaded from has no successes, so three
    /// reputation failures ban it for the life of the process, and
    /// `best_peer()` ignores banned peers. If the deadline charged a failure,
    /// a few rounds in which every peer was still outstanding at the deadline
    /// (slow peers, or a stall in our own event loop) would ban all of them.
    /// Their later prompt answers, from a greater height, would then be
    /// unusable, and the node would report Synced at a stale height forever.
    #[test]
    fn test_discovery_deadline_never_bans_slow_peers() {
        let mut manager = ChainSyncManager::new(100);
        let peers: Vec<PeerId> = (0..4).map(|_| make_peer_id()).collect();

        for round in 0..4 {
            // Each round asks every peer once. Nobody answers by the deadline.
            let tokens: Vec<SyncRequestToken> = peers
                .iter()
                .map(|_| tick_dispatch(&mut manager, &peers))
                .collect();
            assert!(manager.tick(&peers).is_none());
            age_round_clock(&mut manager, DISCOVERY_STATUS_DEADLINE);
            assert!(manager.tick(&peers).is_none());
            assert!(
                matches!(manager.state(), SyncState::Failed { .. }),
                "round {round}: nobody answered, got {:?}",
                manager.state()
            );
            // The transport timeouts land later and are ignored.
            for token in tokens {
                assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
            }
            // Skip the backoff wait.
            if let SyncState::Failed { retry_at, .. } = &mut manager.state {
                *retry_at = Instant::now() - Duration::from_secs(1);
            }
        }

        for peer in &peers {
            let rep = manager.reputation_mut().get(peer).expect("tracked");
            assert_eq!(rep.failures, 0, "the deadline records no failure");
            assert!(!manager.reputation_mut().is_banned(peer));
        }

        // The peers recover and answer promptly from a greater height.
        let first = tick_dispatch(&mut manager, &peers);
        manager.on_request_resolved(first);
        manager.on_status(peers[0], 120, [6u8; 32]);
        assert_eq!(
            *manager.state(),
            SyncState::Downloading {
                peer: peers[0],
                target_height: 120
            },
            "the node must go on to download"
        );
        assert!(!manager.is_synced());
        let action = manager.tick(&peers);
        assert!(
            matches!(
                action,
                Some(SyncAction::RequestBlocks { peer, start_height, .. })
                    if peer == peers[0] && start_height == 101
            ),
            "expected a block request from the recovered peer, got {action:?}"
        );
    }

    // ------------------------------------------------------------------
    // #1819: bans expire, and an all-banned peer set is never locked out
    // ------------------------------------------------------------------

    /// Skip a `Failed` state's backoff wait (mocked clock).
    fn skip_backoff(manager: &mut ChainSyncManager) {
        if let SyncState::Failed { retry_at, .. } = &mut manager.state {
            *retry_at = Instant::now() - Duration::from_secs(1);
        }
    }

    /// Ban every peer the way the PR #1815 judge did: three Discovery rounds
    /// in which every status request fails at the transport (each failure is
    /// charged), so each peer ends with 3 failures, 0 successes, banned.
    fn lock_out(manager: &mut ChainSyncManager, peers: &[PeerId]) {
        for round in 0..3 {
            let tokens: Vec<SyncRequestToken> = peers
                .iter()
                .map(|_| tick_dispatch(manager, peers))
                .collect();
            for token in tokens {
                assert!(!manager.on_request_failed(Some(token), "Timeout".into()));
            }
            assert!(manager.tick(peers).is_none());
            assert!(
                matches!(manager.state(), SyncState::Failed { .. }),
                "round {round}: nobody answered, got {:?}",
                manager.state()
            );
            skip_backoff(manager);
        }
        for peer in peers {
            assert!(manager.reputation_mut().is_banned(peer), "{peer} banned");
        }
    }

    /// Make `peer`'s ban end in the past (mocked clock).
    fn expire_ban(manager: &mut ChainSyncManager, peer: &PeerId) {
        let rep = manager.reputation_mut().get_or_create(peer);
        assert!(rep.banned_until.is_some(), "{peer} was banned");
        rep.banned_until = Some(Instant::now() - Duration::from_secs(1));
    }

    /// #1819 (the PR #1815 judge's lockout): 4 peers banned after 3 failed
    /// rounds then answer at height 120 while the node is at 100. Before
    /// #1819 every answer was ignored, the round concluded Synced at 100
    /// through the genesis branch, and the node stayed there. With every
    /// connected compatible peer banned, bans are now ignored for selection,
    /// so the node downloads right away (without waiting for expiry).
    #[test]
    fn test_all_banned_lockout_downloads_via_floor() {
        let mut manager = ChainSyncManager::new(100);
        let peers: Vec<PeerId> = (0..4).map(|_| make_peer_id()).collect();
        lock_out(&mut manager, &peers);

        // The peers recover and all answer from a greater height.
        let tokens: Vec<SyncRequestToken> = peers
            .iter()
            .map(|_| tick_dispatch(&mut manager, &peers))
            .collect();
        for (peer, token) in peers.iter().zip(tokens) {
            manager.on_request_resolved(token);
            manager.on_status(*peer, 120, [6u8; 32]);
        }
        let action = manager.tick(&peers);

        assert!(
            matches!(
                manager.state(),
                SyncState::Downloading {
                    target_height: 120,
                    ..
                }
            ),
            "an all-banned node must still catch up, got {:?}",
            manager.state()
        );
        assert!(!manager.is_synced());
        let action = match action {
            Some(SyncAction::RequestBlocks { .. }) => action,
            _ => manager.tick(&peers),
        };
        assert!(
            matches!(
                action,
                Some(SyncAction::RequestBlocks { peer, start_height: 101, .. })
                    if peers.contains(&peer)
            ),
            "expected a block request from a (banned) peer, got {action:?}"
        );
        // The bans themselves still stand; only selection ignores them.
        assert!(peers.iter().all(|p| manager.reputation.is_banned(p)));
    }

    /// #1819: the same lockout, but with one unbanned peer at the node's own
    /// height, so the floor does not apply: the bans are honored and the
    /// node reports Synced at 100 even though the banned peers claim 120
    /// (a ban among good peers keeps its meaning). Once the bans expire the
    /// peers' counters are reset, they are selectable again, and the Synced
    /// node goes on to download from them.
    #[test]
    fn test_all_banned_lockout_recovers_via_expiry() {
        let mut manager = ChainSyncManager::new(100);
        let banned: Vec<PeerId> = (0..4).map(|_| make_peer_id()).collect();
        lock_out(&mut manager, &banned);

        let good = make_peer_id();
        let mut peers = banned.clone();
        peers.push(good);
        let tokens: Vec<SyncRequestToken> = peers
            .iter()
            .map(|_| tick_dispatch(&mut manager, &peers))
            .collect();
        for (i, (peer, token)) in peers.iter().zip(tokens).enumerate() {
            manager.on_request_resolved(token);
            let height = if *peer == good { 100 } else { 120 };
            manager.on_status(*peer, height, [6u8; 32]);
            if *peer != good {
                assert!(
                    matches!(manager.state(), SyncState::Discovery),
                    "answer {i}: a banned answer must not conclude the round"
                );
            }
        }
        assert!(manager.is_synced(), "got {:?}", manager.state());
        assert!(!manager.ban_floor_active());
        assert!(manager.tick(&peers).is_none(), "bans honored while Synced");
        assert!(manager.is_synced());

        for peer in &banned {
            expire_ban(&mut manager, peer);
        }
        assert!(manager.tick(&peers).is_none());
        assert_eq!(
            *manager.state(),
            SyncState::Downloading {
                peer: manager.best_peer().unwrap().0,
                target_height: 120
            },
        );
        for peer in &banned {
            let rep = manager.reputation.get(peer).expect("tracked");
            assert!(!manager.reputation.is_banned(peer));
            assert_eq!((rep.successes, rep.failures), (0, 0), "counters reset");
            assert_eq!(rep.ban_count, 1, "ban count kept for backoff");
            assert_eq!(rep.banned_until, None);
        }
    }

    /// #1819: one bad peer among good ones stays banned. Its (higher) height
    /// is ignored and the floor does not apply.
    #[test]
    fn test_single_banned_peer_among_good_stays_banned() {
        let mut manager = ChainSyncManager::new(100);
        let bad = make_peer_id();
        let good = [make_peer_id(), make_peer_id()];
        let peers = [bad, good[0], good[1]];
        ban(&mut manager, bad);

        let tokens: Vec<SyncRequestToken> = peers
            .iter()
            .map(|_| tick_dispatch(&mut manager, &peers))
            .collect();
        for (peer, token) in peers.iter().zip(tokens) {
            manager.on_request_resolved(token);
            let height = if *peer == bad { 500 } else { 100 };
            manager.on_status(*peer, height, [3u8; 32]);
        }
        manager.tick(&peers);
        assert!(manager.is_synced(), "got {:?}", manager.state());
        assert!(!manager.ban_floor_active());
        assert!(!manager.ban_floor_logged);
        assert!(manager.reputation.is_banned(&bad));
        let best = manager.best_peer().map(|(p, _)| p);
        assert!(best.is_some_and(|p| good.contains(&p)), "got {best:?}");
        assert_eq!(manager.status_snapshot().target_height, Some(100));
    }

    /// #1819: a Synced node whose peers are all banned still notices, via
    /// a status refresh, that they moved ahead past the hysteresis threshold.
    #[test]
    fn test_synced_all_banned_reenters_download() {
        let mut manager = ChainSyncManager::new(100);
        manager.state = SyncState::Synced;
        let peer = make_peer_id();
        ban(&mut manager, peer);
        manager.on_status(peer, 100 + SYNC_BEHIND_THRESHOLD + 1, [4u8; 32]);
        assert!(
            matches!(manager.state(), SyncState::Downloading { peer: p, .. } if *p == peer),
            "got {:?}",
            manager.state()
        );
    }

    /// #1819: the floor follows the connected set. It turns on when every
    /// connected compatible peer is banned, off when an unbanned peer
    /// connects (or a ban expires); each transition is logged once.
    /// Consensus-incompatible peers never count.
    #[test]
    fn test_ban_floor_tracks_connected_peers() {
        let mut manager = ChainSyncManager::new(100);
        let banned = make_peer_id();
        let fresh = make_peer_id();
        let zombie = make_peer_id();
        ban(&mut manager, banned);
        manager.mark_incompatible(zombie);

        manager.tick(&[]);
        assert!(!manager.ban_floor_active(), "no peers: nothing to floor");
        manager.tick(&[zombie]);
        assert!(!manager.ban_floor_active(), "zombies are not sync peers");

        manager.tick(&[banned, zombie]);
        assert!(manager.ban_floor_active());
        assert!(manager.ban_floor_logged);

        manager.tick(&[banned, zombie, fresh]);
        assert!(!manager.ban_floor_active(), "an unbanned peer connected");
        assert!(!manager.ban_floor_logged);

        manager.on_peer_disconnected(&fresh);
        assert!(manager.ban_floor_active(), "it disconnected again");

        expire_ban(&mut manager, &banned);
        manager.tick(&[banned]);
        assert!(!manager.ban_floor_active(), "the ban expired");
        assert!(!manager.ban_floor_logged);
    }

    /// #1819: after a ban expires one more failure does not re-ban the peer;
    /// three do, and the second ban lasts twice as long.
    #[test]
    fn test_expired_ban_needs_fresh_failures_and_backs_off() {
        use crate::network::reputation::{ban_duration, BAN_BASE_DURATION};
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        ban(&mut manager, peer);
        expire_ban(&mut manager, &peer);
        manager.tick(&[peer]);
        assert!(!manager.reputation.is_banned(&peer));

        manager.reputation_mut().request_failed(&peer);
        assert!(
            !manager.reputation.is_banned(&peer),
            "one failure must not re-ban"
        );
        manager.reputation_mut().request_failed(&peer);
        manager.reputation_mut().request_failed(&peer);
        let rep = manager.reputation.get(&peer).expect("tracked");
        assert!(manager.reputation.is_banned(&peer));
        assert_eq!(rep.ban_count, 2);
        assert_eq!(ban_duration(2), 2 * BAN_BASE_DURATION);
        let left = rep.banned_until.unwrap() - Instant::now();
        assert!(
            left > BAN_BASE_DURATION && left <= ban_duration(2),
            "{left:?}"
        );
    }

    // ------------------------------------------------------------------
    // #1832: block responses earn reputation only once they apply
    // ------------------------------------------------------------------

    /// Serve one batch from `peer` the way the run loop does: dispatch the
    /// block request, receive the response, then report how it applied.
    fn serve_batch(manager: &mut ChainSyncManager, peer: PeerId, outcome: BatchApplyOutcome) {
        let start_height = manager.local_height + 1;
        let token = manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height });
        manager.on_request_resolved(token);
        let action = manager.on_blocks(&peer, vec![Block::genesis()], true);
        assert!(matches!(action, Some(SyncAction::AddBlocks(_))));
        assert!(manager.awaiting_apply.contains_key(&peer));
        manager.on_blocks_applied(&peer, outcome);
        assert!(!manager.awaiting_apply.contains_key(&peer));
    }

    /// #1832: a peer serving only invalid batches is banned. Before #1832
    /// each response was credited on arrival and its rejection then charged,
    /// so the peer sat at ~50% success and was never banned.
    #[test]
    fn test_peer_serving_only_invalid_batches_is_banned() {
        let mut manager = ChainSyncManager::new(100);
        let bad = make_peer_id();
        let good = make_peer_id();
        manager.on_status(bad, 200, [1u8; 32]);
        manager.on_status(good, 200, [2u8; 32]);

        for i in 0..3 {
            assert!(!manager.reputation.is_banned(&bad), "batch {i}");
            serve_batch(
                &mut manager,
                bad,
                BatchApplyOutcome::Rejected("Invalid block: bad signature".into()),
            );
            assert!(
                matches!(manager.state(), SyncState::Failed { .. }),
                "a rejected batch fails the download, got {:?}",
                manager.state()
            );
            skip_backoff(&mut manager);
        }
        let rep = manager.reputation.get(&bad).expect("tracked");
        assert_eq!((rep.successes, rep.failures), (0, 3));
        assert!(
            manager.reputation.is_banned(&bad),
            "banned after 3 invalid batches"
        );

        // The next download goes to the other peer.
        assert_eq!(manager.best_peer().map(|(p, _)| p), Some(good));
    }

    /// #1832: one invalid batch does not ban outright (it may be this node
    /// that diverged); it is a failure with no credit.
    #[test]
    fn test_single_invalid_batch_does_not_ban() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 200, [1u8; 32]);
        serve_batch(
            &mut manager,
            peer,
            BatchApplyOutcome::Rejected("bad".into()),
        );
        let rep = manager.reputation.get(&peer).expect("tracked");
        assert_eq!((rep.successes, rep.failures), (0, 1));
        assert!(!manager.reputation.is_banned(&peer));
    }

    /// #1832: a peer whose batches apply is credited (with the latency
    /// measured on arrival) and stays selectable.
    #[test]
    fn test_peer_serving_valid_batches_stays_good() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 1_000, [1u8; 32]);
        for i in 0..5u64 {
            serve_batch(&mut manager, peer, BatchApplyOutcome::Applied);
            manager.on_blocks_added(100 + (i + 1) * 10);
        }
        let rep = manager.reputation.get(&peer).expect("tracked");
        assert_eq!((rep.successes, rep.failures), (5, 0));
        assert!(
            rep.avg_latency_ms < 1_000.0,
            "measured, not a failure penalty"
        );
        assert!(!manager.reputation.is_banned(&peer));
        assert!(matches!(manager.state(), SyncState::Downloading { .. }));
    }

    /// #1832: a batch that fails for a local reason (our storage, a block we
    /// already hold) backs off the download but never charges the peer.
    #[test]
    fn test_local_apply_failure_does_not_penalize_peer() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 200, [1u8; 32]);
        for _ in 0..5 {
            serve_batch(
                &mut manager,
                peer,
                BatchApplyOutcome::LocalFailure("local ledger storage full".into()),
            );
            assert!(matches!(manager.state(), SyncState::Failed { .. }));
            skip_backoff(&mut manager);
        }
        let rep = manager.reputation.get(&peer).expect("tracked");
        assert_eq!((rep.successes, rep.failures), (0, 0));
        assert!(!manager.reputation.is_banned(&peer));
    }

    /// #1832: a pure-overlap batch is neutral, and still feeds the #644
    /// persistent-overlap counter.
    #[test]
    fn test_no_progress_batch_is_neutral_below_threshold() {
        let mut manager = ChainSyncManager::new(100);
        let peer = make_peer_id();
        manager.on_status(peer, 200, [1u8; 32]);
        serve_batch(&mut manager, peer, BatchApplyOutcome::NoProgress);
        let rep = manager.reputation.get(&peer).expect("tracked");
        assert_eq!(rep.total_requests(), 0);
        assert_eq!(manager.peer_overlap_counts.get(&peer), Some(&1));
    }

    /// #1832: the floor's on/off warning is rate-limited. A flapping
    /// connected set still flips the floor every time, but warns at most
    /// once per `BAN_FLOOR_WARN_INTERVAL`.
    #[test]
    fn test_ban_floor_warning_is_rate_limited() {
        let mut manager = ChainSyncManager::new(100);
        let banned = make_peer_id();
        let fresh = make_peer_id();
        ban(&mut manager, banned);
        let t0 = Instant::now();

        manager.on_peer_connected(banned);
        assert!(manager.log_ban_floor_transition_at(t0), "first: warned");
        assert!(manager.ban_floor_logged);

        // Flap within the interval: transitions tracked, not warned.
        for i in 1..=10u64 {
            if i % 2 == 1 {
                manager.on_peer_connected(fresh);
            } else {
                manager.on_peer_disconnected(&fresh);
            }
            let now = t0 + Duration::from_secs(i);
            assert!(!manager.log_ban_floor_transition_at(now), "flap {i}");
            assert_eq!(manager.ban_floor_logged, i % 2 == 0, "flap {i} tracked");
        }
        // No transition: nothing to log at all.
        assert!(!manager.log_ban_floor_transition_at(t0 + BAN_FLOOR_WARN_INTERVAL));

        // A transition after the interval warns again.
        manager.on_peer_connected(fresh);
        assert!(manager.log_ban_floor_transition_at(t0 + BAN_FLOOR_WARN_INTERVAL));
        assert!(!manager.ban_floor_logged);
    }

    /// #1832: a peer that connects between ticks counts for the floor right
    /// away, so a banned peer's answer cannot conclude Discovery (as Synced,
    /// here) before the newly connected unbanned peer is seen.
    #[test]
    fn test_peer_connected_between_ticks_disarms_floor() {
        let mut manager = ChainSyncManager::new(100);
        let banned = make_peer_id();
        let fresh = make_peer_id();
        ban(&mut manager, banned);

        let token = tick_dispatch(&mut manager, &[banned]);
        assert!(manager.ban_floor_active());
        // `fresh` connects before the next tick, then `banned` answers.
        manager.on_peer_connected(fresh);
        assert!(!manager.ban_floor_active());
        manager.on_request_resolved(token);
        manager.on_status(banned, 100, [1u8; 32]);
        assert_eq!(*manager.state(), SyncState::Discovery, "not concluded");
        assert!(!manager.is_synced());

        // The next tick asks the fresh peer.
        let action = manager.tick(&[banned, fresh]);
        assert!(
            matches!(action, Some(SyncAction::RequestStatus(p)) if p == fresh),
            "got {action:?}"
        );
    }

    /// #2065: `SyncCodec` incremental `take()` reads decode small and
    /// `MAX_RESPONSE_SIZE - 1` payloads cleanly, reject streams at or above
    /// `MAX_RESPONSE_SIZE` / `MAX_REQUEST_SIZE` with the typed
    /// `ResponseTooLarge` cause preserved, and never read past
    /// `MAX_RESPONSE_SIZE` / `MAX_REQUEST_SIZE` bytes from the underlying
    /// stream.
    #[tokio::test]
    async fn test_codec_bounded_take_reads_stop_at_exact_limit() {
        use futures::io::Cursor;

        let protocol = StreamProtocol::new(SYNC_PROTOCOL);
        let stats = Arc::new(NetworkStats::new());
        let mut codec = SyncCodec::with_stats(Arc::clone(&stats));

        // 1. Small Status reply (~44 B) succeeds and records exact wire size.
        let small = SyncResponse::Status {
            height: 777,
            tip_hash: [0x42; 32],
        };
        let small_wire = bincode::serialize(&small).unwrap();
        assert!(small_wire.len() < 128);
        let mut small_cursor = Cursor::new(small_wire.clone());
        let decoded_small = codec
            .read_response(&protocol, &mut small_cursor)
            .await
            .expect("small status response must decode");
        assert!(
            matches!(decoded_small, SyncResponse::Status { height: 777, tip_hash } if tip_hash == [0x42; 32])
        );
        assert_eq!(stats.bytes_received(), small_wire.len() as u64);

        // 2. Exact `MAX_RESPONSE_SIZE - 1` response (`SyncResponse::Error` has a
        //    12-byte bincode header: 4 B variant + 8 B String length) decodes.
        let max_valid_msg_len = (MAX_RESPONSE_SIZE as usize) - 1 - 12;
        let max_valid_resp = SyncResponse::Error("x".repeat(max_valid_msg_len));
        let max_valid_wire = bincode::serialize(&max_valid_resp).unwrap();
        assert_eq!(max_valid_wire.len() as u64, MAX_RESPONSE_SIZE - 1);
        let mut fit_cursor = Cursor::new(max_valid_wire);
        let decoded_fit = codec
            .read_response(&protocol, &mut fit_cursor)
            .await
            .expect("MAX_RESPONSE_SIZE - 1 response must decode");
        assert!(matches!(decoded_fit, SyncResponse::Error(ref s) if s.len() == max_valid_msg_len));
        assert_eq!(fit_cursor.position(), MAX_RESPONSE_SIZE - 1);

        // 3. Stream of `MAX_RESPONSE_SIZE` and `MAX_RESPONSE_SIZE + 8192` bytes is
        //    rejected after reading at most `MAX_RESPONSE_SIZE` bytes, and preserves
        //    `ResponseTooLarge` for `NetworkDiscovery` batch-halving.
        let received_before = stats.bytes_received();
        for extra in [0usize, 8192] {
            let oversized = vec![0u8; (MAX_RESPONSE_SIZE as usize) + extra];
            let mut over_cursor = Cursor::new(oversized);
            let err = codec
                .read_response(&protocol, &mut over_cursor)
                .await
                .expect_err("response >= MAX_RESPONSE_SIZE must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert_eq!(err.to_string(), "Response too large");
            assert!(
                err.get_ref()
                    .is_some_and(|cause| cause.is::<ResponseTooLarge>()),
                "ResponseTooLarge cause type must be preserved for batch halving"
            );
            assert_eq!(
                over_cursor.position(),
                MAX_RESPONSE_SIZE,
                "SyncCodec::read_response must stop reading at MAX_RESPONSE_SIZE bytes"
            );
        }
        assert_eq!(stats.bytes_received(), received_before);

        // 4. `read_request` similarly stops at `MAX_REQUEST_SIZE` bytes.
        for extra in [0usize, 512] {
            let oversized_req = vec![0u8; (MAX_REQUEST_SIZE as usize) + extra];
            let mut req_cursor = Cursor::new(oversized_req);
            let err = codec
                .read_request(&protocol, &mut req_cursor)
                .await
                .expect_err("request >= MAX_REQUEST_SIZE must fail");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("Request too large"), "{err}");
            assert_eq!(
                req_cursor.position(),
                MAX_REQUEST_SIZE,
                "SyncCodec::read_request must stop reading at MAX_REQUEST_SIZE bytes"
            );
        }
    }
}
