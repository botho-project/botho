// Inactive durable infrastructure and local validation; all open constructors
// remain test-only. No network or ordinary Ledger rule selection.
#[allow(dead_code)]
mod experimental;
// Shared LotteryV2 rule module (#1286 P1). ACTIVE since protocol 7.0.0
// (P3, #1640): the production validator and producer use it. Some helpers
// remain experimental-store-only.
#[allow(dead_code)]
mod lottery_v2;
mod snapshot;
mod store;
pub use store::backup;
#[cfg(feature = "ct1")]
pub use store::ct_origin::{
    CandidateBlock, ConfidentialLedger, DecisionProof, DomesticTransfer, SettledPayment,
    VerifiedDecisionBlock, WalletCommittee, DECISION_PAGE_BYTES,
};
// TEST/DRT ONLY (#1706, #1707): the V2 drawing over an in-memory
// DerivationReads double, for the Lean differential tests in formal-drt/.
// Gated like the ledger fixture API; never in a node build.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub mod formal_drt;
// TEST/DRT ONLY (#1840): the C6 tag check and the fee floor's output-tag
// reads over an in-memory ValidationReads double, for formal-drt/.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub mod formal_drt_tags;
// TEST/DRT ONLY (#1889): real seal/add-block commits and factual observations.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub mod formal_drt_supply;
// Drift guards pinning the cluster-tax emission model to the node (#1699).
#[cfg(test)]
mod emission_parity_tests;

// #1698 drift guards for the shared sim consensus fee model (kept out of the
// SHA-pinned store.rs).
#[cfg(test)]
mod consensus_fee_parity_tests;

// #1858 end-to-end checks of the mempool cluster-tag gate (relay policy),
// kept out of the SHA-pinned store.rs.
#[cfg(test)]
pub(crate) mod mempool_tag_gate_tests;

// #1857 consensus rules on output cluster tags (protocol 8.0.0), kept out of
// the SHA-pinned store.rs.
#[cfg(test)]
mod cluster_tag_rules_tests;
// #1920: an admitted transfer that fails block validation at its block's
// height never reaches an applied block (builder skip, SCP slot check). Kept
// out of the SHA-pinned store.rs.
#[cfg(test)]
mod fee_floor_inclusion_tests;

// #1840 end-to-end checks of the Lean cluster-tag counterexamples
// (formal/Botho/Tags/), kept out of the SHA-pinned store.rs.
#[cfg(test)]
mod cluster_tag_invariant_tests;

pub use snapshot::{SnapshotError, SnapshotV2Contents, UtxoSnapshot, UtxoSnapshotV2};
/// Test-only `botho.ledger.2` ledger with V2 lottery payouts (#1286 P7).
#[cfg(test)]
pub(crate) use store::v2::wallet::fixture as wallet_v2_fixture;
// Protocol 8.0.0 output-tag rules (#1857), shared with SCP intrinsic
// validation (Rule 1) and mempool admission (Rule 2).
pub(crate) use store::{check_output_clusters_on_ring, first_malformed_output_tags};
pub use store::{
    v2::{
        BlockIdentity, DerivationContext, DroppedTransfer, TransferBlockCheck,
        LOTTERY_RULES_VERSION,
    },
    ClusterWealthInfo, EmissionStateUpdate, Ledger, LedgerStorageUsage, TxLocation,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("Unsupported ledger storage schema: {0}")]
    UnsupportedSchema(String),
    #[error("Experimental storage encoding: {0}")]
    StorageEncoding(String),
    #[error("Missing derivation context: {0}")]
    MissingContext(String),
    #[error("Inconsistent experimental record: {0}")]
    InconsistentRecord(String),
    #[error("Database error: {0}")]
    Database(String),

    #[error("Serialization error: {0}")]
    Serialization(String),

    #[error("Block not found: height {0}")]
    BlockNotFound(u64),

    /// The ledger was restored from a V2 snapshot at height `base` (#1646):
    /// it holds genesis and the blocks from `base` upward, but not `height`
    /// (0 < height < base). Distinct from [`LedgerError::BlockNotFound`] so
    /// callers (sync serving, RPC block scans) report "not held here" rather
    /// than treating the height as past the tip.
    #[error(
        "Block {height} is not held: this ledger was restored from a snapshot at height \
         {base} and holds only genesis and blocks from {base} upward"
    )]
    BelowSnapshotBase { height: u64, base: u64 },

    #[error("Invalid block: {0}")]
    InvalidBlock(String),

    /// Not enough age-eligible decoy outputs exist yet to form a ring
    /// signature. This is a cold-start condition on a fresh chain (the decoy
    /// anonymity set has not warmed up), not a bug — it self-heals as outputs
    /// mature. Kept as a distinct typed variant so callers (e.g. the faucet
    /// RPC) can match it precisely and surface a graceful "warming up" response
    /// instead of a scary raw error string.
    #[error("Insufficient decoy candidates: need {required}, have {available}. The ledger needs more confirmed outputs for private transactions.")]
    InsufficientDecoys { required: usize, available: usize },

    #[error("Block already exists at height {0}")]
    BlockExists(u64),

    // Lottery validation errors
    #[error("Invalid lottery fee split: expected pool={expected_pool}, burn={expected_burn}, got pool={actual_pool}, burn={actual_burn}")]
    InvalidLotteryFeeSplit {
        expected_pool: u64,
        expected_burn: u64,
        actual_pool: u64,
        actual_burn: u64,
    },

    #[error("Invalid lottery drawing: verification failed")]
    InvalidLotteryDrawing,

    #[error("Lottery payout mismatch: expected {expected}, got {actual}")]
    LotteryPayoutMismatch { expected: u64, actual: u64 },

    #[error("Lottery output mismatch: expected {expected} outputs, got {actual}")]
    LotteryOutputCountMismatch { expected: usize, actual: usize },

    #[error("Lottery winner not found in candidates: {0}")]
    LotteryWinnerNotEligible(String),

    /// The sum of per-transaction fees in the block overflows `u64`. Fees are
    /// attacker-influenced, so a crafted block whose fees sum past `u64::MAX`
    /// would wrap silently under `overflow-checks=false` (release) or panic in
    /// debug. We reject such blocks deterministically instead. Mirrors the
    /// per-tx balance overflow guard from issue #340.
    #[error("Block fee total overflows u64")]
    FeeOverflow,
}

impl LedgerError {
    /// True when LMDB refused a write because the ledger's map is full
    /// (`MDB_MAP_FULL`, #1535).
    ///
    /// This is a LOCAL storage fault, not a verdict on the block: the refused
    /// write commits nothing, the same block is accepted once the node is
    /// restarted with a larger map, and peers that served the block did
    /// nothing wrong. Callers must not treat it as an invalid block or
    /// penalize the serving peer.
    pub fn is_map_full(&self) -> bool {
        matches!(self, LedgerError::Database(message) if message.contains("MDB_MAP_FULL"))
    }

    /// True when this error, raised while adding a block, is a verdict on
    /// the block itself (it failed validation or does not extend our chain)
    /// rather than a fault on this node's side (#1832).
    ///
    /// Block sync charges the serving peer's reputation only for block
    /// faults. Storage, encoding and schema errors, a block we already hold,
    /// a missing record and the wallet-side decoy shortage are local and must
    /// not count against the peer. The match is exhaustive so a new variant
    /// has to be classified.
    pub fn is_block_fault(&self) -> bool {
        match self {
            LedgerError::InvalidBlock(_)
            | LedgerError::InvalidLotteryFeeSplit { .. }
            | LedgerError::InvalidLotteryDrawing
            | LedgerError::LotteryPayoutMismatch { .. }
            | LedgerError::LotteryOutputCountMismatch { .. }
            | LedgerError::LotteryWinnerNotEligible(_)
            | LedgerError::FeeOverflow => true,
            LedgerError::UnsupportedSchema(_)
            | LedgerError::StorageEncoding(_)
            | LedgerError::MissingContext(_)
            | LedgerError::InconsistentRecord(_)
            | LedgerError::Database(_)
            | LedgerError::Serialization(_)
            | LedgerError::BlockNotFound(_)
            | LedgerError::BelowSnapshotBase { .. }
            | LedgerError::InsufficientDecoys { .. }
            | LedgerError::BlockExists(_) => false,
        }
    }
}

/// Information about the current chain state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainState {
    /// Current block height
    pub height: u64,

    /// Hash of the tip block
    pub tip_hash: [u8; 32],

    /// Timestamp of the tip block
    pub tip_timestamp: u64,

    /// Total credits mined so far (gross emission), in picocredits.
    ///
    /// `u128` (not `u64`): Phase-1 emission (~1.22e21 pico ≈ 1.22B BTH)
    /// exceeds `u64::MAX` (~1.84e19 pico ≈ 18.4M BTH). With
    /// `overflow-checks=false` in release this accumulator would wrap
    /// silently and corrupt the emission schedule (it feeds
    /// `calculate_block_reward`). See issue #333.
    pub total_mined: u128,

    /// Total transaction fees burned (removed from supply), in picocredits.
    /// Net supply = total_mined - total_fees_burned.
    ///
    /// `u128` for the same reason as `total_mined`: cumulative burns track
    /// cumulative emission and can cross `u64::MAX`.
    pub total_fees_burned: u128,

    /// Current minting difficulty
    pub difficulty: u64,

    // --- EmissionController state ---
    /// Total transactions processed (drives halving schedule)
    pub total_tx: u64,

    /// Transactions in current difficulty adjustment epoch
    pub epoch_tx: u64,

    /// Emission in current epoch (for rate calculation)
    pub epoch_emission: u64,

    /// Burns in current epoch
    pub epoch_burns: u64,

    /// Current block reward
    pub current_reward: u64,

    /// Header timestamps of the last (at most [`MTP_WINDOW`]) non-genesis
    /// blocks, oldest first, ending with the tip's (protocol 8.0.0, #1848).
    ///
    /// The lower timestamp bound for the next block is
    /// [`ChainState::median_time_past`] over this window. It is persisted in
    /// the block write transaction and carried by V2 snapshots, because a
    /// restored ledger holds only genesis and the snapshot tip and could not
    /// rebuild it from blocks.
    pub recent_timestamps: Vec<u64>,
}

/// Number of recent block timestamps the median-time-past rule covers
/// (protocol 8.0.0, #1848). Bitcoin's value.
pub const MTP_WINDOW: usize = 11;

/// Median time past over `window` (oldest first; only the last
/// [`MTP_WINDOW`] entries count).
///
/// The window is padded at the front with zeros to [`MTP_WINDOW`] slots, and
/// the result is element `MTP_WINDOW / 2` (the 6th smallest) of the sorted
/// slots. So on a short chain (fewer than 6 non-genesis blocks) the median is
/// 0 and only the future bound applies: a forward-dated block 1 can never be
/// the median that locks out block 2. Genesis is excluded (its timestamp is
/// 0 anyway).
pub fn median_time_past_of(window: &[u64]) -> u64 {
    let mut slots = [0u64; MTP_WINDOW];
    let take = window.len().min(MTP_WINDOW);
    slots[MTP_WINDOW - take..].copy_from_slice(&window[window.len() - take..]);
    slots.sort_unstable();
    slots[MTP_WINDOW / 2]
}

/// Public timestamp-helper alias of the consensus policy (also used by DRT).
pub const MAX_FUTURE_TIMESTAMP_SECS: u64 = crate::consensus::MAX_FUTURE_TIMESTAMP_SECS;

/// Strict lower timestamp bound shared by ledger and contextual minting.
pub fn timestamp_after_mtp(stamp: u64, mtp: u64) -> bool {
    stamp > mtp
}

/// Ledger future bound, including saturation over the full u64 domain.
pub fn ledger_timestamp_within_future_bound(stamp: u64, now: u64) -> bool {
    stamp <= now.saturating_add(crate::consensus::MAX_FUTURE_TIMESTAMP_SECS)
}

/// Minting future bound. Ordinary addition intentionally preserves the callers'
/// overflow behavior; comparison with the saturated model requires
/// `now <= u64::MAX - MAX_FUTURE_TIMESTAMP_SECS`.
pub fn minting_timestamp_within_future_bound(stamp: u64, now: u64) -> bool {
    stamp <= now + crate::consensus::MAX_FUTURE_TIMESTAMP_SECS
}

impl ChainState {
    /// Median time past of the chain at this tip (protocol 8.0.0, #1848).
    ///
    /// A block (and its minting tx) extending this tip is valid only if its
    /// timestamp is STRICTLY greater than this value (and within the future
    /// bound). This replaces the 7.x `timestamp >= tip_timestamp` rule, which
    /// let one forward-dated tip lock every honest minter out.
    pub fn median_time_past(&self) -> u64 {
        median_time_past_of(&self.recent_timestamps)
    }

    /// The smallest timestamp a block extending this tip may carry:
    /// `median_time_past() + 1`. Honest minters stamp `max(now, this)`.
    pub fn next_min_timestamp(&self) -> u64 {
        self.median_time_past().saturating_add(1)
    }

    /// TEST/FIXTURE ONLY: a valid timestamp for a fixture block extending this
    /// tip on a fast chain (#1848): one hour behind the wall clock, but at
    /// least `next_min_timestamp()`.
    ///
    /// Stamping `max(now, MTP + 1)` (the minter's rule) on a chain built
    /// faster than ~6 blocks per second pushes the median ahead of the clock
    /// by about one second per 6 blocks, so a few hundred instant blocks
    /// would outrun the 60 s future bound. Starting an hour back leaves room
    /// for ~20,000 instant blocks.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fast_chain_timestamp(&self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        now.saturating_sub(3_600).max(self.next_min_timestamp())
    }

    /// The timestamp window after appending a block stamped `timestamp`.
    pub fn rolled_timestamps(&self, timestamp: u64) -> Vec<u64> {
        let keep = self.recent_timestamps.len().min(MTP_WINDOW - 1);
        let mut window = self.recent_timestamps[self.recent_timestamps.len() - keep..].to_vec();
        window.push(timestamp);
        window
    }
}

impl Default for ChainState {
    fn default() -> Self {
        use crate::block::difficulty::INITIAL_REWARD;
        Self {
            height: 0,
            tip_hash: [0u8; 32],
            tip_timestamp: 0,
            total_mined: 0,
            total_fees_burned: 0,
            difficulty: super::node::minter::INITIAL_DIFFICULTY,
            total_tx: 0,
            epoch_tx: 0,
            epoch_emission: 0,
            epoch_burns: 0,
            current_reward: INITIAL_REWARD,
            recent_timestamps: Vec::new(),
        }
    }
}
