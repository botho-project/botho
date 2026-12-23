//! Progressive Fee Estimation
//!
//! Estimates transaction fees based on the cluster-tax progressive fee model.
//! Takes into account:
//! - Cluster factor from blended input UTXO tags
//! - Estimated transaction size
//! - Superlinear output penalty
//! - Dynamic base fee from network
//!
//! # Dynamic Fee Rate
//!
//! The base fee rate is fetched from the network via the `fee_getRate` RPC
//! method. Wallets should periodically refresh this rate using
//! [`CachedFeeRate`] to ensure accurate fee estimation based on current network
//! conditions.
//!
//! ```no_run
//! use botho_wallet::fee_estimation::{CachedFeeRate, FeeEstimator};
//!
//! // Refresh rate from network
//! let cached_rate = CachedFeeRate::default();
//! // ... fetch from rpc_pool.get_fee_rate() ...
//!
//! // Update estimator before calculating fees
//! let mut estimator = FeeEstimator::new();
//! if let Some(rate) = cached_rate.rate() {
//!     estimator.set_base_rate(rate);
//! }
//! ```

use bth_cluster_tax::{ClusterId, FeeConfig, TagVector, TagWeight, TAG_WEIGHT_SCALE};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Estimated size of a 2-input, 2-output CLSAG transaction in bytes.
///
/// CLSAG signature components (per input, ring size 11):
/// - Key image: 32 bytes
/// - c0: 32 bytes
/// - s values: 11 * 32 = 352 bytes
/// - Total per input: ~416 bytes
///
/// Transaction overhead:
/// - Version/prefix: 4 bytes
/// - Fee: 8 bytes
/// - Outputs: 2 * (amount + keys + range proof) ≈ 2 * 2500 = 5000 bytes
/// - Input references: 2 * 36 = 72 bytes
/// - Signatures: 2 * 416 = 832 bytes
///
/// Total estimate: ~6000 bytes for a typical 2-in/2-out transaction.
pub const ESTIMATED_2IN_2OUT_SIZE: usize = 6000;

/// Size overhead per additional input (CLSAG signature).
pub const SIZE_PER_ADDITIONAL_INPUT: usize = 416;

/// Size overhead per additional output.
pub const SIZE_PER_ADDITIONAL_OUTPUT: usize = 2500;

/// Default TTL for cached fee rate (60 seconds).
pub const DEFAULT_FEE_RATE_TTL: Duration = Duration::from_secs(60);

/// Minimum base rate (fallback when network is unavailable).
pub const MINIMUM_BASE_RATE: u64 = 1;

/// Number of blocks of inclusion-delay headroom priced into height-aware fee
/// estimates and draft quotes (#1926). Matches
/// `botho::rpc::FEE_HEADROOM_BLOCKS`.
pub const FEE_HEADROOM_BLOCKS: u64 = 16;

/// Cached network fee rate with TTL-based expiration.
///
/// Provides a thread-safe cache for the network fee rate with automatic
/// expiration. When the cache expires, the [`rate()`] method returns `None`,
/// signaling that a refresh is needed.
///
/// # Example
///
/// ```no_run
/// use botho_wallet::fee_estimation::CachedFeeRate;
///
/// let mut cache = CachedFeeRate::default();
///
/// // After fetching from network:
/// cache.update(5); // 5 picocredits/byte
///
/// // Get rate (returns None if expired)
/// if let Some(rate) = cache.rate() {
///     println!("Using cached rate: {} picocredits/byte", rate);
/// } else {
///     println!("Cache expired, refresh needed");
/// }
///
/// // Always get a rate with fallback
/// let rate = cache.rate_or_default();
/// ```
#[derive(Debug, Clone)]
pub struct CachedFeeRate {
    /// Current base rate in picocredits per byte.
    base_rate: u64,

    /// Time when this rate was last updated.
    last_updated: Option<Instant>,

    /// Time-to-live for the cached rate.
    ttl: Duration,

    /// Additional network congestion info (for display purposes).
    congestion: f64,

    /// Whether dynamic adjustment is active on the network.
    adjustment_active: bool,
}

impl Default for CachedFeeRate {
    fn default() -> Self {
        Self {
            base_rate: MINIMUM_BASE_RATE,
            last_updated: None,
            ttl: DEFAULT_FEE_RATE_TTL,
            congestion: 0.0,
            adjustment_active: false,
        }
    }
}

impl CachedFeeRate {
    /// Create a new cache with custom TTL.
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            ..Self::default()
        }
    }

    /// Update the cached rate with a new value from the network.
    pub fn update(&mut self, base_rate: u64) {
        self.base_rate = base_rate.max(MINIMUM_BASE_RATE);
        self.last_updated = Some(Instant::now());
    }

    /// Update with full network fee rate information.
    pub fn update_from_network(
        &mut self,
        base_rate: u64,
        congestion: f64,
        adjustment_active: bool,
    ) {
        self.base_rate = base_rate.max(MINIMUM_BASE_RATE);
        self.last_updated = Some(Instant::now());
        self.congestion = congestion;
        self.adjustment_active = adjustment_active;
    }

    /// Get the cached rate if still valid, or None if expired.
    pub fn rate(&self) -> Option<u64> {
        self.last_updated
            .filter(|t| t.elapsed() < self.ttl)
            .map(|_| self.base_rate)
    }

    /// Get the cached rate or the default minimum rate.
    ///
    /// Use this when you always need a rate value. Falls back to
    /// [`MINIMUM_BASE_RATE`] (1 picocredit/byte) if the cache is expired
    /// or was never updated.
    pub fn rate_or_default(&self) -> u64 {
        self.rate().unwrap_or(MINIMUM_BASE_RATE)
    }

    /// Check if the cache needs to be refreshed.
    pub fn needs_refresh(&self) -> bool {
        self.rate().is_none()
    }

    /// Get the network congestion level (0.0 to 1.0).
    pub fn congestion(&self) -> f64 {
        self.congestion
    }

    /// Check if dynamic fee adjustment is active on the network.
    pub fn is_adjustment_active(&self) -> bool {
        self.adjustment_active
    }

    /// Get the TTL for this cache.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Get time until the cache expires, or None if already expired.
    pub fn time_until_expiry(&self) -> Option<Duration> {
        self.last_updated.and_then(|t| {
            let elapsed = t.elapsed();
            if elapsed < self.ttl {
                Some(self.ttl - elapsed)
            } else {
                None
            }
        })
    }
}

/// Stored cluster tag information for a UTXO.
///
/// Tracks the cluster attribution vector for each owned UTXO, enabling
/// progressive fee calculation based on wealth distribution.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredTags {
    /// Cluster ID to weight mapping (parts per million).
    /// The weights indicate attribution to specific wealth clusters.
    pub tags: Vec<(u64, TagWeight)>,
}

impl StoredTags {
    /// Create empty tag storage (fully anonymous/background).
    pub fn new() -> Self {
        Self { tags: vec![] }
    }

    /// Create from a TagVector.
    pub fn from_tag_vector(tv: &TagVector) -> Self {
        let tags: Vec<_> = tv.iter().map(|(id, w)| (id.0, w)).collect();
        Self { tags }
    }

    /// Convert to TagVector for fee calculations.
    pub fn to_tag_vector(&self) -> TagVector {
        let mut tv = TagVector::new();
        for &(id, weight) in &self.tags {
            tv.set(ClusterId::new(id), weight);
        }
        tv
    }

    /// Check if this UTXO has any cluster attribution.
    pub fn has_attribution(&self) -> bool {
        !self.tags.is_empty()
    }

    /// Total attributed weight (0 to 1_000_000).
    pub fn total_attributed(&self) -> TagWeight {
        self.tags
            .iter()
            .map(|(_, w)| w)
            .sum::<TagWeight>()
            .min(TAG_WEIGHT_SCALE)
    }
}

/// A single pending change tag entry.
///
/// Associates an output public key with its blended cluster tags,
/// enabling tag propagation when change UTXOs are discovered during sync.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingChangeEntry {
    /// Output public key (32 bytes) - used to match discovered change UTXOs.
    pub output_public_key: [u8; 32],
    /// Blended cluster tags from the transaction inputs.
    pub tags: StoredTags,
    /// Block height when the transaction was created.
    pub created_at_height: u64,
}

/// Tracks pending cluster tags for change outputs.
///
/// When a transaction is built, we compute blended tags from inputs and
/// store them here, keyed by the change output's public key. When the
/// change UTXO is later discovered during sync, we apply these tags.
///
/// This enables accurate cluster attribution tracking across spends,
/// even though the wallet doesn't immediately know about its change outputs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PendingChangeTags {
    /// Pending change tag entries, keyed by output public key.
    pub entries: Vec<PendingChangeEntry>,
}

impl PendingChangeTags {
    /// Create an empty pending change tags collection.
    pub fn new() -> Self {
        Self { entries: vec![] }
    }

    /// Add a pending change tag entry.
    ///
    /// Call this after building a transaction to record the blended tags
    /// that should be applied to the change output when discovered.
    pub fn add(&mut self, output_public_key: [u8; 32], tags: StoredTags, created_at_height: u64) {
        self.entries.push(PendingChangeEntry {
            output_public_key,
            tags,
            created_at_height,
        });
    }

    /// Find and remove a pending tag entry by output public key.
    ///
    /// Call this during sync when a change UTXO is discovered. If found,
    /// the entry is removed and its tags are returned for application.
    pub fn find_and_remove(&mut self, output_public_key: &[u8; 32]) -> Option<StoredTags> {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| &e.output_public_key == output_public_key)
        {
            let entry = self.entries.remove(pos);
            Some(entry.tags)
        } else {
            None
        }
    }

    /// Check if a pending tag entry exists for the given output key.
    pub fn contains(&self, output_public_key: &[u8; 32]) -> bool {
        self.entries
            .iter()
            .any(|e| &e.output_public_key == output_public_key)
    }

    /// Remove stale entries older than the specified number of blocks.
    ///
    /// Call this periodically during sync to clean up entries that were
    /// never matched (e.g., if a transaction was rejected or replaced).
    pub fn cleanup_stale(&mut self, current_height: u64, max_age_blocks: u64) {
        self.entries
            .retain(|e| current_height.saturating_sub(e.created_at_height) <= max_age_blocks);
    }

    /// Get the number of pending entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Check if there are no pending entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Result of fee estimation.
#[derive(Debug, Clone)]
pub struct FeeEstimate {
    /// Estimated transaction size in bytes.
    pub tx_size: usize,

    /// Blended cluster factor (1000 = 1x, up to 6000 = 6x).
    pub cluster_factor: u64,

    /// Base fee component (size * base_rate).
    pub base_fee: u64,

    /// Superlinear output penalty.
    pub output_penalty: u64,

    /// Accrued demurrage / capitalized class-exit charge at
    /// `tip + 1 + FEE_HEADROOM_BLOCKS` (#1926). Zero for legacy height-unaware
    /// estimates.
    pub demurrage_fee: u64,

    /// Total estimated fee.
    pub total_fee: u64,

    /// Human-readable explanation.
    pub explanation: String,
}

/// One ring member (or candidate UTXO) for height-aware fee estimation (#1926).
#[derive(Debug, Clone, Copy)]
pub struct SpendRingMember<'a> {
    /// Output amount in picocredits.
    pub amount: u64,
    /// Block height at which this output was created.
    pub created_at: u64,
    /// Cluster attribution tags carried by this output.
    pub tags: &'a StoredTags,
}

impl<'a> SpendRingMember<'a> {
    /// Construct a ring member descriptor.
    pub fn new(amount: u64, created_at: u64, tags: &'a StoredTags) -> Self {
        Self {
            amount,
            created_at,
            tags,
        }
    }
}

/// One transaction input (spent amount + ring members) for height-aware fee
/// estimation (#1926).
#[derive(Debug, Clone)]
pub struct SpendInputEstimate<'a> {
    /// The input's `pseudo_output_amount` (the real spent member's amount).
    pub pseudo_amount: u64,
    /// Resolved ring members (or just the spent UTXO when decoys are not yet
    /// chosen).
    pub ring: Vec<SpendRingMember<'a>>,
}

impl<'a> SpendInputEstimate<'a> {
    /// Construct an input estimate from a single known UTXO.
    pub fn single(amount: u64, created_at: u64, tags: &'a StoredTags) -> Self {
        Self {
            pseudo_amount: amount,
            ring: vec![SpendRingMember::new(amount, created_at, tags)],
        }
    }

    /// Construct an input estimate with an explicit ring.
    pub fn with_ring(pseudo_amount: u64, ring: Vec<SpendRingMember<'a>>) -> Self {
        Self {
            pseudo_amount,
            ring,
        }
    }
}

/// Fee estimator using the cluster-tax progressive fee model.
pub struct FeeEstimator {
    /// Full fee configuration for output penalties.
    fee_config: FeeConfig,

    /// Base fee rate in picocredits per byte (dynamic, from network).
    base_rate: u64,
}

impl Default for FeeEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl FeeEstimator {
    /// Create a new fee estimator with default parameters.
    pub fn new() -> Self {
        Self {
            fee_config: FeeConfig::default(),
            base_rate: 1, // 1 picocredit per byte (minimum)
        }
    }

    /// Create with a specific base rate (for dynamic fee adjustment).
    pub fn with_base_rate(base_rate: u64) -> Self {
        Self {
            fee_config: FeeConfig::default(),
            base_rate: base_rate.max(1),
        }
    }

    /// Estimate transaction size based on input/output count.
    pub fn estimate_tx_size(&self, num_inputs: usize, num_outputs: usize) -> usize {
        // Base size for 2-in/2-out
        let mut size = ESTIMATED_2IN_2OUT_SIZE;

        // Adjust for additional inputs
        if num_inputs > 2 {
            size += (num_inputs - 2) * SIZE_PER_ADDITIONAL_INPUT;
        } else if num_inputs < 2 {
            // Smaller transaction with 1 input
            size = size.saturating_sub((2 - num_inputs) * SIZE_PER_ADDITIONAL_INPUT);
        }

        // Adjust for additional outputs
        if num_outputs > 2 {
            size += (num_outputs - 2) * SIZE_PER_ADDITIONAL_OUTPUT;
        } else if num_outputs < 2 {
            size = size.saturating_sub((2 - num_outputs) * SIZE_PER_ADDITIONAL_OUTPUT);
        }

        size.max(1000) // Minimum transaction size
    }

    /// Calculate blended cluster tags from input UTXOs.
    ///
    /// Uses value-weighted blending: larger inputs contribute more to the
    /// blended tag vector. This is used to propagate cluster attribution
    /// to change outputs.
    ///
    /// Returns the blended `StoredTags` representing the combined attribution
    /// from all inputs.
    pub fn calculate_blended_tags(&self, inputs: &[(u64, &StoredTags)]) -> StoredTags {
        if inputs.is_empty() {
            return StoredTags::new();
        }

        // Blend tag vectors weighted by value using iterative mixing
        let mut blended = TagVector::new();
        let mut accumulated_value: u64 = 0;

        for (amount, tags) in inputs {
            if *amount == 0 {
                continue;
            }
            let tv = tags.to_tag_vector();
            // Mix incoming tags with current blended, weighted by value
            blended.mix(accumulated_value, &tv, *amount);
            accumulated_value = accumulated_value.saturating_add(*amount);
        }

        if accumulated_value == 0 {
            return StoredTags::new();
        }

        StoredTags::from_tag_vector(&blended)
    }

    /// Calculate blended cluster factor from input UTXOs with their tag
    /// vectors.
    ///
    /// Uses value-weighted blending: larger inputs contribute more to the
    /// final cluster factor.
    pub fn calculate_blended_factor(
        &self,
        inputs: &[(u64, &StoredTags)], // (amount, tags)
    ) -> u64 {
        if inputs.is_empty() {
            return 1000; // 1x factor for empty inputs
        }

        // Blend tag vectors weighted by value using iterative mixing
        let mut blended = TagVector::new();
        let mut accumulated_value: u64 = 0;

        for (amount, tags) in inputs {
            if *amount == 0 {
                continue;
            }
            let tv = tags.to_tag_vector();
            // Mix incoming tags with current blended, weighted by value
            blended.mix(accumulated_value, &tv, *amount);
            accumulated_value = accumulated_value.saturating_add(*amount);
        }

        if accumulated_value == 0 {
            return 1000;
        }

        // Calculate cluster factor based on local tag attribution
        // Since we don't have access to global cluster wealth data, we use
        // attribution percentage as a proxy: 0% = 1x (anonymous), 100% = 6x (full
        // wealth)
        let total_attributed = blended.total_attributed();

        // Linear interpolation: factor = 1000 + (total_attributed / TAG_WEIGHT_SCALE) *
        // 5000 At 0% attribution: 1000 (1x)
        // At 100% attribution: 6000 (6x)
        let factor = 1000u64 + (total_attributed as u64 * 5000 / TAG_WEIGHT_SCALE as u64);
        factor.min(6000)
    }

    /// Calculate the superlinear output penalty for multiple outputs.
    ///
    /// Uses quadratic penalty to discourage UTXO farming:
    /// - 2 outputs: 1x (baseline)
    /// - 3 outputs: ~2.25x
    /// - 4 outputs: ~4x
    /// - etc.
    pub fn calculate_output_penalty(&self, num_outputs: usize, tx_size: usize) -> u64 {
        // Use FeeConfig's output penalty calculation
        // The penalty is a multiplier applied to the base fee
        let penalty_multiplier = self.fee_config.output_penalty(num_outputs);

        // Apply penalty to base size fee
        let base_size_fee = (tx_size as u64).saturating_mul(self.base_rate);

        // penalty_multiplier is in parts per 1000 (1000 = 1x, 2000 = 2x, etc.)
        // Return additional fee beyond the 1x baseline
        if penalty_multiplier > 1000 {
            base_size_fee.saturating_mul(penalty_multiplier - 1000) / 1000
        } else {
            0
        }
    }

    /// Estimate the total fee for a transaction.
    pub fn estimate_fee(&self, inputs: &[(u64, &StoredTags)], num_outputs: usize) -> FeeEstimate {
        let num_inputs = inputs.len();

        // Estimate transaction size
        let tx_size = self.estimate_tx_size(num_inputs, num_outputs);

        // Calculate blended cluster factor
        let cluster_factor = self.calculate_blended_factor(inputs);

        // Base fee: size * base_rate * cluster_factor / 1000
        let base_fee = (tx_size as u64)
            .saturating_mul(self.base_rate)
            .saturating_mul(cluster_factor)
            / 1000;

        // Superlinear output penalty
        let output_penalty = self.calculate_output_penalty(num_outputs, tx_size);

        // Total fee
        let total_fee = base_fee.saturating_add(output_penalty);

        // Build explanation
        let cluster_pct = (cluster_factor as f64 / 1000.0) * 100.0 - 100.0;
        let explanation = if cluster_factor > 1000 {
            format!(
                "Fee includes +{:.1}% cluster tax from input wealth attribution",
                cluster_pct
            )
        } else {
            "No cluster tax (fully anonymous inputs)".to_string()
        };

        FeeEstimate {
            tx_size,
            cluster_factor,
            base_fee,
            output_penalty,
            demurrage_fee: 0,
            total_fee,
            explanation,
        }
    }

    /// Estimate the fee for a spend at `tip_height`, including exact demurrage
    /// and class-exit pricing at `tip + 1 + FEE_HEADROOM_BLOCKS` (#1926).
    ///
    /// Uses the consensus `bth_cluster_tax` kernel (`resolve_fee_floor_at`,
    /// `consensus_tx_size_bytes`, `minimum_fee_dynamic_with_outputs`,
    /// `ring_elapsed_quantile`, and `spend_demurrage_charge_with_exit_rate`)
    /// evaluated at both `tip + 1` and `tip + 1 + FEE_HEADROOM_BLOCKS`, taking
    /// the maximum across that inclusion-delay window and applying `settle_fee`
    /// headroom (`RELAY_MIN_TX_FEE` floor included).
    pub fn estimate_fee_at_height(
        &self,
        inputs: &[SpendInputEstimate<'_>],
        outputs: &[(u64, &StoredTags)],
        num_memos: usize,
        tip_height: u64,
        cluster_wealth: &dyn Fn(u64) -> u128,
    ) -> FeeEstimate {
        self.estimate_fee_at_height_with_imports(
            inputs,
            outputs,
            num_memos,
            tip_height,
            cluster_wealth,
            &|_| false,
        )
    }

    /// Like [`Self::estimate_fee_at_height`], additionally consulting
    /// `is_import` for the ADR-0007 bridge-import factor floor (#1687).
    pub fn estimate_fee_at_height_with_imports(
        &self,
        inputs: &[SpendInputEstimate<'_>],
        outputs: &[(u64, &StoredTags)],
        num_memos: usize,
        tip_height: u64,
        cluster_wealth: &dyn Fn(u64) -> u128,
        is_import: &dyn Fn(u64) -> bool,
    ) -> FeeEstimate {
        use bth_cluster_tax::{
            consensus_fee::CONSENSUS_RING_AGE_QUANTILE_BPS, consensus_tx_size_bytes,
            mainnet_monetary_policy, resolve_fee_floor_at, ring_elapsed_quantile, settle_fee,
            spend_demurrage_charge_with_exit_rate, FloorOutput, SpendRing, TagPair,
            TransactionType, BRIDGE_IMPORT_FACTOR_FLOOR, RELAY_MIN_TX_FEE,
        };

        let num_inputs = inputs.len().max(1);
        let num_outputs = outputs.len().max(1);
        let tx_size = consensus_tx_size_bytes(num_inputs, num_outputs, num_memos);

        let output_tag_vecs: Vec<Vec<TagPair>> =
            outputs.iter().map(|(_, tags)| tags.tags.clone()).collect();
        let floor_outputs: Vec<FloorOutput<'_>> = outputs
            .iter()
            .zip(&output_tag_vecs)
            .map(|((amount, _), tags)| FloorOutput {
                amount: *amount,
                tags,
            })
            .collect();

        let ring_tag_vecs: Vec<Vec<Vec<TagPair>>> = inputs
            .iter()
            .map(|inp| inp.ring.iter().map(|m| m.tags.tags.clone()).collect())
            .collect();
        let ring_member_slices: Vec<Vec<(u64, &[TagPair])>> = inputs
            .iter()
            .zip(&ring_tag_vecs)
            .map(|(inp, member_tags)| {
                inp.ring
                    .iter()
                    .zip(member_tags)
                    .map(|(m, tags)| (m.amount, tags.as_slice()))
                    .collect()
            })
            .collect();
        let spend_rings: Vec<SpendRing<'_>> = inputs
            .iter()
            .zip(&ring_member_slices)
            .map(|(inp, members)| SpendRing {
                pseudo_amount: inp.pseudo_amount,
                members,
            })
            .collect();

        let resolved = resolve_fee_floor_at(
            &floor_outputs,
            &spend_rings,
            cluster_wealth,
            is_import,
            BRIDGE_IMPORT_FACTOR_FLOOR,
        );

        let single_output_fee = self.fee_config.minimum_fee_dynamic_with_outputs(
            TransactionType::Hidden,
            tx_size,
            resolved.claimed_wealth,
            1,
            num_memos,
            self.base_rate,
        );
        let full_base_fee = self.fee_config.minimum_fee_dynamic_with_outputs(
            TransactionType::Hidden,
            tx_size,
            resolved.claimed_wealth,
            num_outputs,
            num_memos,
            self.base_rate,
        );
        let output_penalty = full_base_fee.saturating_sub(single_output_fee);

        let output_sum: u64 = outputs
            .iter()
            .fold(0u64, |acc, (amt, _)| acc.saturating_add(*amt));
        let ring_age_members: Vec<(u64, u64)> = inputs
            .iter()
            .flat_map(|inp| inp.ring.iter().map(|m| (m.amount, m.created_at)))
            .collect();

        let policy = mainnet_monetary_policy();
        let blocks_per_year = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);

        let inclusion_height = tip_height.saturating_add(1);
        let headroom_height = inclusion_height.saturating_add(FEE_HEADROOM_BLOCKS);

        let demurrage_at = |h: u64| {
            if ring_age_members.is_empty() || output_sum == 0 {
                return 0;
            }
            let elapsed =
                ring_elapsed_quantile(&ring_age_members, h, CONSENSUS_RING_AGE_QUANTILE_BPS);
            spend_demurrage_charge_with_exit_rate(
                output_sum,
                resolved.demurrage_factor,
                resolved.claimed_factor,
                elapsed,
                policy.demurrage_rate_bps(h),
                policy.exit_pricing_rate_bps(h),
                blocks_per_year,
            )
        };

        let demurrage_next = demurrage_at(inclusion_height);
        let demurrage_headroom = demurrage_at(headroom_height).max(demurrage_next);
        let floor_next = full_base_fee.saturating_add(demurrage_next);
        let floor_headroom = full_base_fee
            .saturating_add(demurrage_headroom)
            .max(floor_next);

        let total_fee = settle_fee(floor_next).max(floor_headroom.max(RELAY_MIN_TX_FEE));
        let cluster_factor = resolved.demurrage_factor;
        let cluster_pct = (cluster_factor as f64 / 1000.0) * 100.0 - 100.0;
        let explanation = if demurrage_headroom > 0 {
            format!(
                "Includes +{:.1}% cluster factor and demurrage/exit floor at height {} (+{} blocks headroom)",
                cluster_pct, headroom_height, FEE_HEADROOM_BLOCKS
            )
        } else if cluster_factor > 1000 {
            format!(
                "Fee includes +{:.1}% cluster tax from input wealth attribution",
                cluster_pct
            )
        } else {
            "No cluster tax (fully anonymous inputs)".to_string()
        };

        FeeEstimate {
            tx_size,
            cluster_factor,
            base_fee: single_output_fee,
            output_penalty,
            demurrage_fee: demurrage_headroom,
            total_fee,
            explanation,
        }
    }

    /// Estimate the fee for spending selected wallet `utxos` at `tip_height`
    /// (#1926), propagating wallet-decayed cluster tags onto the outputs.
    pub fn estimate_for_utxos(
        &self,
        utxos: &[crate::transaction::OwnedUtxo],
        spend_amount: u64,
        num_outputs: usize,
        tip_height: u64,
        cluster_wealth: &dyn Fn(u64) -> u128,
    ) -> FeeEstimate {
        let owned_tags: Vec<StoredTags> = utxos
            .iter()
            .map(crate::transaction::OwnedUtxo::tags)
            .collect();
        let inputs: Vec<SpendInputEstimate<'_>> = utxos
            .iter()
            .zip(&owned_tags)
            .map(|(u, tags)| SpendInputEstimate::single(u.amount, u.created_at, tags))
            .collect();

        let inherited = crate::transaction::inherited_cluster_tags(utxos);
        let output_tags = StoredTags {
            tags: inherited
                .entries
                .into_iter()
                .map(|e| (e.cluster_id.0, e.weight))
                .collect(),
        };

        let selected_sum: u64 = utxos
            .iter()
            .fold(0u64, |acc, u| acc.saturating_add(u.amount));
        let count = num_outputs.max(1);
        let mut outputs: Vec<(u64, &StoredTags)> = Vec::with_capacity(count);
        outputs.push((spend_amount, &output_tags));
        if count > 1 {
            let remaining = selected_sum
                .saturating_sub(spend_amount)
                .saturating_sub(bth_cluster_tax::RELAY_MIN_TX_FEE);
            let per_extra = remaining / (count - 1) as u64;
            for _ in 1..count {
                outputs.push((per_extra, &output_tags));
            }
        }

        self.estimate_fee_at_height(&inputs, &outputs, 0, tip_height, cluster_wealth)
    }

    /// Get the current base rate.
    pub fn base_rate(&self) -> u64 {
        self.base_rate
    }

    /// Update the base rate (for dynamic fee adjustment).
    pub fn set_base_rate(&mut self, rate: u64) {
        self.base_rate = rate.max(1);
    }
}

/// Format a fee estimate for display.
pub fn format_fee_estimate(estimate: &FeeEstimate, picocredits_per_cad: u64) -> String {
    let display = |value: u64| {
        let scaled = u128::from(value) * u128::from(crate::transaction::PICOCREDITS_PER_BTH);
        match scaled.checked_div(u128::from(picocredits_per_cad)) {
            Some(amount) => crate::transaction::format_balance(amount),
            None => format!("{value} picocredits"),
        }
    };
    let cluster_multiplier = estimate.cluster_factor as f64 / 1000.0;

    let mut lines = vec![
        format!("Estimated Fee: {}", display(estimate.total_fee)),
        format!("  Transaction size: {} bytes", estimate.tx_size),
        format!("  Cluster factor: {:.2}x", cluster_multiplier),
    ];

    if estimate.output_penalty > 0 {
        lines.push(format!(
            "  Output penalty: {}",
            display(estimate.output_penalty)
        ));
    }

    if estimate.demurrage_fee > 0 {
        lines.push(format!(
            "  Demurrage / exit charge: {}",
            display(estimate.demurrage_fee)
        ));
    }

    lines.push(format!("  {}", estimate.explanation));
    lines.join("\n")
}

/// The node's quote for a signed draft: RPC `estimateFee` with `tx_hex`
/// (#2001).
///
/// The node prices the draft with `Ledger::consensus_fee_floor` (and the same
/// function at its congestion base for relay), so the quote includes the
/// demurrage, the class-exit charge (#1685) and the import floor read from the
/// inputs (#1687). [`FeeEstimator`] cannot: those terms depend on the draft's
/// ring members and on node-side cluster wealth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftFeeQuote {
    /// `max(relayFeeFloor, MIN_TX_FEE)`: the least fee the node admits.
    pub minimum_fee: u64,
    /// The block-validity floor at the next height (`tip + 1`).
    pub consensus_fee_floor: u64,
    /// The relay admission floor at `tip + 1` (>= the consensus floor).
    pub relay_fee_floor: u64,
    /// A draft whose fee is at least this is priced (covers both 1/64 jitter
    /// above `relay_fee_floor` and `tip + 1 + FEE_HEADROOM_BLOCKS`, #1926).
    pub settle_fee: u64,
    /// The fee to re-sign at when the draft does not settle.
    pub resign_fee: u64,
}

impl DraftFeeQuote {
    /// Build a quote from the consensus and relay floors at `tip + 1` and
    /// `tip + 1 + FEE_HEADROOM_BLOCKS`, matching the node's `DraftFeeQuote`
    /// pricing (#1926).
    pub fn from_headroom_floors(
        consensus_floor_next: u64,
        consensus_floor_headroom: u64,
        relay_floor_next: u64,
        relay_floor_headroom: u64,
    ) -> Self {
        use bth_cluster_tax::{resign_fee, settle_fee, RELAY_MIN_TX_FEE};
        let headroom_consensus = consensus_floor_headroom.max(consensus_floor_next);
        let relay_next = relay_floor_next.max(consensus_floor_next);
        let headroom_relay = relay_floor_headroom.max(headroom_consensus).max(relay_next);
        Self {
            minimum_fee: relay_next.max(RELAY_MIN_TX_FEE),
            consensus_fee_floor: consensus_floor_next,
            relay_fee_floor: relay_next,
            settle_fee: settle_fee(relay_next).max(headroom_relay.max(RELAY_MIN_TX_FEE)),
            resign_fee: resign_fee(relay_next).max(settle_fee(headroom_relay)),
        }
    }
}

/// Maximum pricing passes per send. The floor can change with the chain or
/// when covering the fee requires another input.
pub const MAX_FEE_PASSES: usize = 8;

/// One pricing pass: `None` when a draft signed at `fee` settles against
/// `quote`, else `Some(fee to re-sign at)` (#2001, #1926).
///
/// Enforces `quote.settle_fee` (which the node sizes across
/// `[tip + 1, tip + 1 + FEE_HEADROOM_BLOCKS]`) on EVERY pass, including pass 0,
/// so a first-pass hit without inclusion-delay headroom cannot settle.
pub fn next_fee_pass(fee: u64, quote: &DraftFeeQuote) -> Option<u64> {
    let required_settle = quote
        .settle_fee
        .max(quote.relay_fee_floor)
        .max(quote.consensus_fee_floor)
        .max(quote.minimum_fee);
    if fee >= required_settle {
        None
    } else {
        Some(
            quote
                .resign_fee
                .max(required_settle)
                .max(fee.saturating_add(1)),
        )
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn draft_fee_quote_parses_estimate_fee_json_and_prices_passes() {
        // The tx_hex form of `estimateFee` (botho/src/rpc/mod.rs).
        let quote: DraftFeeQuote = serde_json::from_value(serde_json::json!({
            "minimumFee": 2_000_000_074u64, "consensusFeeFloor": 2_000_000_074u64,
            "relayFeeFloor": 2_000_000_074u64, "settleFee": 2_031_250_075u64,
            "resignFee": 2_062_500_076u64, "recommendedFee": 2_062_500_076u64,
            "feeSettles": false, "txFee": 100_000_000u64, "inclusionHeight": 7u64,
        }))
        .unwrap();
        assert_eq!(quote.settle_fee, 2_031_250_075);
        assert_eq!(next_fee_pass(100_000_000, &quote), Some(2_062_500_076));
        assert_eq!(
            next_fee_pass(quote.settle_fee - 1, &quote),
            Some(quote.resign_fee)
        );
        assert_eq!(next_fee_pass(quote.settle_fee, &quote), None);
    }
    use super::*;

    #[test]
    fn test_stored_tags_empty() {
        let tags = StoredTags::new();
        assert!(!tags.has_attribution());
        assert_eq!(tags.total_attributed(), 0);
    }

    #[test]
    fn test_stored_tags_roundtrip() {
        let mut tv = TagVector::new();
        tv.set(ClusterId::new(1), 500_000);
        tv.set(ClusterId::new(2), 300_000);

        let stored = StoredTags::from_tag_vector(&tv);
        assert!(stored.has_attribution());

        let recovered = stored.to_tag_vector();
        assert_eq!(recovered.get(ClusterId::new(1)), 500_000);
        assert_eq!(recovered.get(ClusterId::new(2)), 300_000);
    }

    #[test]
    fn test_estimate_tx_size() {
        let estimator = FeeEstimator::new();

        // Standard 2-in/2-out
        assert_eq!(estimator.estimate_tx_size(2, 2), ESTIMATED_2IN_2OUT_SIZE);

        // More inputs
        assert!(estimator.estimate_tx_size(3, 2) > ESTIMATED_2IN_2OUT_SIZE);

        // More outputs
        assert!(estimator.estimate_tx_size(2, 3) > ESTIMATED_2IN_2OUT_SIZE);
    }

    #[test]
    fn test_blended_factor_anonymous() {
        let estimator = FeeEstimator::new();

        // Empty inputs
        let factor = estimator.calculate_blended_factor(&[]);
        assert_eq!(factor, 1000); // 1x

        // Anonymous inputs (no tags)
        let empty_tags = StoredTags::new();
        let inputs = vec![
            (1_000_000_000_000u64, &empty_tags),
            (500_000_000_000u64, &empty_tags),
        ];
        let factor = estimator.calculate_blended_factor(&inputs);
        assert_eq!(factor, 1000); // 1x for anonymous
    }

    #[test]
    fn test_blended_factor_attributed() {
        let estimator = FeeEstimator::new();

        // Fully attributed input (100% to one cluster)
        let mut tv = TagVector::new();
        tv.set(ClusterId::new(1), TAG_WEIGHT_SCALE);
        let full_tags = StoredTags::from_tag_vector(&tv);

        let inputs = vec![(1_000_000_000_000u64, &full_tags)];
        let factor = estimator.calculate_blended_factor(&inputs);

        // Should be maximum (6x = 6000)
        assert_eq!(factor, 6000);
    }

    #[test]
    fn test_blended_factor_mixed() {
        let estimator = FeeEstimator::new();

        // Mix of attributed and anonymous
        let mut tv = TagVector::new();
        tv.set(ClusterId::new(1), TAG_WEIGHT_SCALE);
        let full_tags = StoredTags::from_tag_vector(&tv);
        let empty_tags = StoredTags::new();

        // 50% attributed (by value)
        let inputs = vec![
            (1_000_000_000_000u64, &full_tags),
            (1_000_000_000_000u64, &empty_tags),
        ];
        let factor = estimator.calculate_blended_factor(&inputs);

        // Should be between 1x and 6x
        assert!(factor > 1000);
        assert!(factor < 6000);
    }

    #[test]
    fn test_output_penalty() {
        let estimator = FeeEstimator::new();
        let tx_size = 6000;

        // 2 outputs should have no/minimal penalty
        let penalty_2 = estimator.calculate_output_penalty(2, tx_size);

        // More outputs should have higher penalty
        let penalty_4 = estimator.calculate_output_penalty(4, tx_size);
        assert!(penalty_4 > penalty_2);
    }

    #[test]
    fn test_full_estimate() {
        let estimator = FeeEstimator::new();
        let empty_tags = StoredTags::new();

        let inputs = vec![(1_000_000_000_000u64, &empty_tags)];

        let estimate = estimator.estimate_fee(&inputs, 2);

        assert!(estimate.tx_size > 0);
        assert_eq!(estimate.cluster_factor, 1000); // Anonymous
        assert!(estimate.total_fee > 0);
    }

    #[test]
    fn test_format_estimate() {
        let estimate = FeeEstimate {
            tx_size: 6000,
            cluster_factor: 1500,
            base_fee: 9000,
            output_penalty: 0,
            demurrage_fee: 0,
            total_fee: 9000,
            explanation: "Fee includes +50.0% cluster tax".to_string(),
        };

        let formatted = format_fee_estimate(&estimate, 1_000_000_000_000);
        assert!(formatted.contains("Estimated Fee: 0.000000009 BTH"));
        assert!(formatted.contains("6000 bytes"));
        assert!(formatted.contains("1.50x"));
    }

    #[test]
    fn test_cached_fee_rate_default() {
        let cache = CachedFeeRate::default();

        // Should need refresh initially (never updated)
        assert!(cache.needs_refresh());
        assert_eq!(cache.rate(), None);
        assert_eq!(cache.rate_or_default(), MINIMUM_BASE_RATE);
    }

    #[test]
    fn test_cached_fee_rate_update() {
        let mut cache = CachedFeeRate::default();

        cache.update(5);

        assert!(!cache.needs_refresh());
        assert_eq!(cache.rate(), Some(5));
        assert_eq!(cache.rate_or_default(), 5);
    }

    #[test]
    fn test_cached_fee_rate_update_from_network() {
        let mut cache = CachedFeeRate::default();

        cache.update_from_network(10, 0.5, true);

        assert_eq!(cache.rate(), Some(10));
        assert!((cache.congestion() - 0.5).abs() < 0.001);
        assert!(cache.is_adjustment_active());
    }

    #[test]
    fn test_cached_fee_rate_minimum_enforced() {
        let mut cache = CachedFeeRate::default();

        // Update with 0 should result in minimum
        cache.update(0);

        assert_eq!(cache.rate(), Some(MINIMUM_BASE_RATE));
    }

    #[test]
    fn test_cached_fee_rate_expiry() {
        let mut cache = CachedFeeRate::with_ttl(Duration::from_millis(10));

        cache.update(5);
        assert!(!cache.needs_refresh());
        assert!(cache.time_until_expiry().is_some());

        // Wait for expiry
        std::thread::sleep(Duration::from_millis(15));

        assert!(cache.needs_refresh());
        assert_eq!(cache.rate(), None);
        assert_eq!(cache.rate_or_default(), MINIMUM_BASE_RATE);
        assert!(cache.time_until_expiry().is_none());
    }

    #[test]
    fn test_fee_estimator_with_dynamic_rate() {
        let mut estimator = FeeEstimator::new();

        // Default rate
        assert_eq!(estimator.base_rate(), 1);

        // Update with higher rate (simulating network congestion)
        estimator.set_base_rate(5);
        assert_eq!(estimator.base_rate(), 5);

        // Estimate fee should reflect new rate
        let empty_tags = StoredTags::new();
        let inputs = vec![(1_000_000_000_000u64, &empty_tags)];

        let estimate = estimator.estimate_fee(&inputs, 2);

        // Fee should be 5x higher than with rate of 1
        // (base_fee = tx_size * rate * cluster_factor / 1000)
        // With anonymous inputs, cluster_factor = 1000, so:
        // base_fee = 6000 * 5 * 1000 / 1000 = 30000
        assert!(estimate.base_fee >= 25000); // Allow some tolerance
    }

    #[test]
    fn test_cached_fee_rate_integration_with_estimator() {
        let mut cache = CachedFeeRate::default();
        let mut estimator = FeeEstimator::new();

        // Simulate fetching from network
        cache.update_from_network(3, 0.2, false);

        // Apply cached rate to estimator
        if let Some(rate) = cache.rate() {
            estimator.set_base_rate(rate);
        }

        assert_eq!(estimator.base_rate(), 3);
    }

    #[test]
    fn test_blended_tags_empty() {
        let estimator = FeeEstimator::new();

        // Empty inputs should return empty tags
        let blended = estimator.calculate_blended_tags(&[]);
        assert!(!blended.has_attribution());
    }

    #[test]
    fn test_blended_tags_single_input() {
        let estimator = FeeEstimator::new();

        // Single input with tags should pass through unchanged
        let mut tv = TagVector::new();
        tv.set(ClusterId::new(1), 500_000);
        tv.set(ClusterId::new(2), 300_000);
        let input_tags = StoredTags::from_tag_vector(&tv);

        let inputs = vec![(1_000_000_000_000u64, &input_tags)];
        let blended = estimator.calculate_blended_tags(&inputs);

        assert!(blended.has_attribution());
        let blended_tv = blended.to_tag_vector();
        assert_eq!(blended_tv.get(ClusterId::new(1)), 500_000);
        assert_eq!(blended_tv.get(ClusterId::new(2)), 300_000);
    }

    #[test]
    fn test_blended_tags_multiple_inputs() {
        let estimator = FeeEstimator::new();

        // Two equal-value inputs with different clusters
        let mut tv1 = TagVector::new();
        tv1.set(ClusterId::new(1), TAG_WEIGHT_SCALE);
        let tags1 = StoredTags::from_tag_vector(&tv1);

        let mut tv2 = TagVector::new();
        tv2.set(ClusterId::new(2), TAG_WEIGHT_SCALE);
        let tags2 = StoredTags::from_tag_vector(&tv2);

        let inputs = vec![
            (1_000_000_000_000u64, &tags1),
            (1_000_000_000_000u64, &tags2),
        ];
        let blended = estimator.calculate_blended_tags(&inputs);

        // Each should have ~50% attribution
        let blended_tv = blended.to_tag_vector();
        assert_eq!(blended_tv.get(ClusterId::new(1)), 500_000);
        assert_eq!(blended_tv.get(ClusterId::new(2)), 500_000);
    }

    #[test]
    fn test_blended_tags_value_weighted() {
        let estimator = FeeEstimator::new();

        // Input 1 is worth 3x as much as input 2
        let mut tv1 = TagVector::new();
        tv1.set(ClusterId::new(1), TAG_WEIGHT_SCALE);
        let tags1 = StoredTags::from_tag_vector(&tv1);

        let mut tv2 = TagVector::new();
        tv2.set(ClusterId::new(2), TAG_WEIGHT_SCALE);
        let tags2 = StoredTags::from_tag_vector(&tv2);

        let inputs = vec![
            (3_000_000_000_000u64, &tags1),
            (1_000_000_000_000u64, &tags2),
        ];
        let blended = estimator.calculate_blended_tags(&inputs);

        // Cluster 1 should have 75%, cluster 2 should have 25%
        let blended_tv = blended.to_tag_vector();
        assert_eq!(blended_tv.get(ClusterId::new(1)), 750_000);
        assert_eq!(blended_tv.get(ClusterId::new(2)), 250_000);
    }

    #[test]
    fn test_pending_change_tags_roundtrip() {
        let mut pending = PendingChangeTags::new();

        let mut tv = TagVector::new();
        tv.set(ClusterId::new(42), 600_000);
        let tags = StoredTags::from_tag_vector(&tv);

        let output_key = [0xABu8; 32];
        pending.add(output_key, tags.clone(), 100);

        // Should find the pending tags
        let found = pending.find_and_remove(&output_key);
        assert!(found.is_some());
        let found_tags = found.unwrap();
        assert_eq!(found_tags.to_tag_vector().get(ClusterId::new(42)), 600_000);

        // Should not find again after removal
        assert!(pending.find_and_remove(&output_key).is_none());
    }

    #[test]
    fn test_pending_change_tags_cleanup() {
        let mut pending = PendingChangeTags::new();

        let tags = StoredTags::new();
        let output_key1 = [0x01u8; 32];
        let output_key2 = [0x02u8; 32];

        // Add at different heights
        pending.add(output_key1, tags.clone(), 100);
        pending.add(output_key2, tags.clone(), 500);

        // Cleanup stale entries (older than 200 blocks from height 600)
        pending.cleanup_stale(600, 200);

        // Old entry should be removed
        assert!(pending.find_and_remove(&output_key1).is_none());
        // Recent entry should remain
        assert!(pending.find_and_remove(&output_key2).is_some());
    }

    /// #1926 (#1913 probe case): a ring of two 1M BTH members in a 10M BTH
    /// cluster, created at 7,999,000 and 7,999,010, spending 0.9M BTH at tips
    /// around 8,000,000. `FeeEstimator::estimate_fee_at_height`,
    /// `estimate_for_utxos`, and `next_fee_pass` (including pass 0) must all
    /// price at or above `consensus_fee_floor(tx, tip + 1 +
    /// FEE_HEADROOM_BLOCKS)`.
    #[test]
    fn probe_1913_fee_estimator_and_pass_zero_cover_inclusion_delay_headroom() {
        use crate::transaction::OwnedUtxo;
        use bth_cluster_tax::{
            consensus_fee_model, consensus_tx_size_bytes, ClaimedClass, ConsensusFeeInputs,
            ConsensusFeeParams, FeeModelMode,
        };

        const BTH: u64 = 1_000_000_000_000;
        let cluster = 9u64;
        let wealth_10m: u128 = 10_000_000u128 * BTH as u128;
        let mut tv = TagVector::new();
        tv.set(ClusterId::new(cluster), TAG_WEIGHT_SCALE);
        let full_tags = StoredTags::from_tag_vector(&tv);

        let estimator = FeeEstimator::new();
        let wealth_lookup = |c: u64| if c == cluster { wealth_10m } else { 0 };

        for tip in [7_999_015u64, 8_000_000, 8_000_005, 8_000_032] {
            let input = SpendInputEstimate::with_ring(
                1_000_000 * BTH,
                vec![
                    SpendRingMember::new(1_000_000 * BTH, 7_999_000, &full_tags),
                    SpendRingMember::new(1_000_000 * BTH, 7_999_010, &full_tags),
                ],
            );
            let outputs = [(900_000 * BTH, &full_tags)];
            let estimate =
                estimator.estimate_fee_at_height(&[input], &outputs, 0, tip, &wealth_lookup);

            let headroom_height = tip + 1 + FEE_HEADROOM_BLOCKS;
            let expected_floor_at_k = consensus_fee_model(
                &ConsensusFeeInputs {
                    size: consensus_tx_size_bytes(1, 1, 0),
                    n_out: 1,
                    n_memo: 0,
                    claimed: ClaimedClass::Wealth(wealth_10m),
                    floor: 5_745,
                    elapsed: headroom_height - 7_999_000,
                    height: headroom_height,
                    output_sum: 900_000 * BTH,
                },
                &ConsensusFeeParams::mainnet(FeeModelMode::ConsensusOnly),
            );
            let floor_next = consensus_fee_model(
                &ConsensusFeeInputs {
                    size: consensus_tx_size_bytes(1, 1, 0),
                    n_out: 1,
                    n_memo: 0,
                    claimed: ClaimedClass::Wealth(wealth_10m),
                    floor: 5_745,
                    elapsed: (tip + 1) - 7_999_000,
                    height: tip + 1,
                    output_sum: 900_000 * BTH,
                },
                &ConsensusFeeParams::mainnet(FeeModelMode::ConsensusOnly),
            );
            assert!(
                expected_floor_at_k > floor_next,
                "tip {tip}: consensus floor must rise across FEE_HEADROOM_BLOCKS"
            );
            assert!(
                estimate.total_fee >= expected_floor_at_k,
                "tip {tip}: total_fee {} < consensus floor at tip+1+K {}",
                estimate.total_fee,
                expected_floor_at_k
            );
            assert!(estimate.demurrage_fee > 0);

            // At tip = 8_000_000, `floor_next + floor_next/64` falls short of
            // `expected_floor_at_k`; pass 0 must refuse it and re-sign.
            if tip == 8_000_000 {
                let legacy_settle = bth_cluster_tax::settle_fee(floor_next);
                assert!(legacy_settle < expected_floor_at_k);
                let quote = DraftFeeQuote::from_headroom_floors(
                    floor_next,
                    expected_floor_at_k,
                    floor_next,
                    expected_floor_at_k,
                );
                // Also verify node JSON with additive headroom fields parses into
                // `DraftFeeQuote`.
                let parsed: DraftFeeQuote = serde_json::from_value(serde_json::json!({
                    "minimumFee": quote.minimum_fee,
                    "consensusFeeFloor": quote.consensus_fee_floor,
                    "relayFeeFloor": quote.relay_fee_floor,
                    "headroomBlocks": FEE_HEADROOM_BLOCKS,
                    "headroomHeight": headroom_height,
                    "headroomConsensusFeeFloor": expected_floor_at_k,
                    "headroomRelayFeeFloor": expected_floor_at_k,
                    "settleFee": quote.settle_fee,
                    "resignFee": quote.resign_fee,
                }))
                .unwrap();
                assert_eq!(parsed, quote);
                assert!(
                    next_fee_pass(legacy_settle, &quote).is_some(),
                    "pass-0 draft below tip+1+K headroom floor must not settle"
                );
                assert_eq!(next_fee_pass(expected_floor_at_k, &quote), None);
            }
        }

        // `estimate_for_utxos` with wallet-decayed output tags also covers the
        // 5%-decay floor at tip + 1 + FEE_HEADROOM_BLOCKS.
        let owned = OwnedUtxo {
            tx_hash: [1u8; 32],
            output_index: 0,
            crypto_output_index: None,
            coinbase: false,
            lottery: false,
            lottery_context: None,
            amount: 1_000_000 * BTH,
            created_at: 7_999_000,
            target_key: [2u8; 32],
            public_key: [3u8; 32],
            subaddress_index: 0,
            cluster_tags: Some(full_tags),
            kem_ciphertext: None,
        };
        let utxo_est =
            estimator.estimate_for_utxos(&[owned], 900_000 * BTH, 1, 8_000_000, &wealth_lookup);
        assert!(utxo_est.demurrage_fee > 0);
        assert!(utxo_est.total_fee >= utxo_est.demurrage_fee);
    }
}
