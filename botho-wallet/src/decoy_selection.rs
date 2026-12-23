//! Decoy Selection for Ring Signatures
//!
//! Wallet-side decoy-selection policy for CLSAG ring signatures. This module
//! provides the age-band primitives shared with the live send path (see
//! [`crate::ring_builder`]) plus a constraint-checking selector used for
//! validating externally-supplied decoy sets.
//!
//! # Age-similarity policy (matches the node)
//!
//! Decoys are drawn from a **±5%** age window
//! ([`AGE_SIMILARITY_SPREAD_BPS`]; total width 10% of the real input's age),
//! floored at [`MIN_DECOY_AGE_BLOCKS`] confirmations. This mirrors the node's
//! `GammaDecoySelector` (`botho/src/decoy_selection.rs`): a wider band (the old
//! 2× ratio) let an age-heuristic adversary fingerprint CLI-wallet rings by
//! their unusually broad ring-age spread (issue #614 item 4).
//!
//! Since #1692 / #1755 / #1862 every picker draws a fixed log-width (geometric)
//! age window ([`draw_age_similarity_window`]) with log-uniform lower edge and
//! multiplicative ratio `1 + 2 × spread` = `1.10×`, sampling decoys uniformly
//! inside it. Setting the width from the window's lower edge rather than the
//! real age makes ring members exchangeable given the ring while preserving the
//! `1.10×` `@max` over-charge cap. The node, this crate's CLI ring builder
//! (`ring_builder::select_rpc_decoys_from_history`), the web/Snap picker and
//! the mobile bridge (through [`select_aged_decoys`], #1861) use the same rule.
//!
//! # Cluster-factor ceiling
//!
//! Decoys must not have a significantly higher cluster factor than the real
//! input (`decoy_factor <= real_factor * max_factor_ratio`). This prevents a
//! malicious pool from inflating progressive fees via high-factor decoys.
//!
//! # Ring size
//!
//! The default ring size is [`DEFAULT_RING_SIZE`] = 20, matching the node's
//! consensus floor `MIN_RING_SIZE`. Rings smaller than 20 are rejected by the
//! node at signing and validation time, so the wallet must never build them.
//!
//! # Randomization
//!
//! Eligible candidates are shuffled with a CSPRNG before the ring is drawn, so
//! ring membership is never a deterministic first-N slice of a height-sorted
//! pool (issue #614 item 5).

use std::collections::HashMap;

use bth_cluster_tax::{ClusterId, TAG_WEIGHT_SCALE};
use bth_util_from_random::OsRng;
use rand::seq::SliceRandom;

use crate::fee_estimation::StoredTags;

/// Minimum confirmations before an output may be used as a ring member (real or
/// decoy). Mirrors the node's `MIN_DECOY_AGE_BLOCKS` (pinned by
/// `botho/tests/sim_code_parity.rs`, #1702).
pub const MIN_DECOY_AGE_BLOCKS: u64 = 10;

/// Half-width of the decoy age-similarity band, in basis points of the real
/// input's age. `500` bps = ±5%. Mirrors the node's
/// `AGE_SIMILARITY_SPREAD_BPS` (pinned by `botho/tests/sim_code_parity.rs`,
/// #1702).
pub const AGE_SIMILARITY_SPREAD_BPS: u64 = 500;

/// Default (and minimum) ring size, matching the node's consensus
/// `MIN_RING_SIZE`. A ring of 20 provides a strong anonymity set with compact
/// ~700-byte CLSAG signatures. Imported from the CLSAG crate rather than
/// restated (#1702).
pub const DEFAULT_RING_SIZE: usize = bth_transaction_clsag::DEFAULT_RING_SIZE;

/// Compute the inclusive `[min_age, max_age]` decoy-age band around a real
/// input's age under the [`AGE_SIMILARITY_SPREAD_BPS`] policy.
///
/// The lower bound is floored at [`MIN_DECOY_AGE_BLOCKS`] so decoys are always
/// confirmed. A degenerate real age (below the confirmation floor) can produce
/// `min_age > max_age`, in which case no candidate is in-band; callers must
/// guard against spending such young inputs before reaching this function.
///
/// This is the band CENTRED on the real age. Since #1692 the pickers draw a
/// random-offset window instead ([`draw_age_similarity_window`]).
pub fn age_similarity_band(real_input_age: u64) -> (u64, u64) {
    let delta = (real_input_age as u128 * AGE_SIMILARITY_SPREAD_BPS as u128 / 10_000) as u64;
    let min_age = real_input_age
        .saturating_sub(delta)
        .max(MIN_DECOY_AGE_BLOCKS);
    let max_age = real_input_age.saturating_add(delta);
    (min_age, max_age)
}

const BPS_DENOM: u128 = 10_000;
const WINDOW_SPREAD_SUB_BLOCKS: u128 = 2 * AGE_SIMILARITY_SPREAD_BPS as u128;
const WINDOW_RATIO_NUM: u128 = BPS_DENOM + WINDOW_SPREAD_SUB_BLOCKS;
const MAX_U64_WINDOW_AGE: u64 = (u64::MAX - 1) / (2 * WINDOW_RATIO_NUM as u64);

fn age_similarity_window_sub(real_input_age: u64, sub_offset: u128) -> (u64, u64) {
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return (MIN_DECOY_AGE_BLOCKS, real_input_age);
    }
    let a = real_input_age as u128;
    let u_min = BPS_DENOM * a;
    let u_span = WINDOW_SPREAD_SUB_BLOCKS * a;
    let u_max = u_min + u_span - 1;
    let u = u_max - sub_offset.min(u_span - 1);
    let lo = ((u / WINDOW_RATIO_NUM) + 1).max(MIN_DECOY_AGE_BLOCKS as u128) as u64;
    let hi = (u / BPS_DENOM).min(u64::MAX as u128) as u64;
    (lo, hi)
}

/// Tight upper bound `floor(real_age × 2 × spread / 10_000)` on `max_age −
/// min_age` across every geometric window [`draw_age_similarity_window`] can
/// draw for `real_input_age`, in blocks. Mirrors the node's
/// `age_similarity_window_width` (pinned by
/// `botho/tests/privacy_sim_route_parity.rs`).
pub fn age_similarity_window_width(real_input_age: u64) -> u64 {
    ((real_input_age as u128 * WINDOW_SPREAD_SUB_BLOCKS) / BPS_DENOM) as u64
}

/// The inclusive fixed log-width (geometric) decoy-age window at sub-block
/// `offset` (`0..2*spread_bps*real_age`, clamped) below the young-edge
/// placement (#1862), lower bound floored at [`MIN_DECOY_AGE_BLOCKS`]. Mirrors
/// the node's `age_similarity_window`.
pub fn age_similarity_window(real_input_age: u64, offset: u64) -> (u64, u64) {
    age_similarity_window_sub(real_input_age, offset as u128)
}

/// Draw the fixed log-width (geometric) decoy-age window for one ring (#1862):
/// sub-block `u` in `[10_000·real, (10_000 + 2·spread)·real)` weighted by
/// `1 / (2u + 1)` via exact integer rejection sampling. Mirrors the node's
/// `draw_age_similarity_window`.
pub fn draw_age_similarity_window<R: rand::Rng + ?Sized>(
    real_input_age: u64,
    rng: &mut R,
) -> (u64, u64) {
    use rand::RngExt;
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return (MIN_DECOY_AGE_BLOCKS, real_input_age);
    }
    if real_input_age <= MAX_U64_WINDOW_AGE {
        let u_min = (BPS_DENOM as u64) * real_input_age;
        let u_span = (WINDOW_SPREAD_SUB_BLOCKS as u64) * real_input_age;
        let u_max = u_min + u_span - 1;
        let threshold = 2 * u_min + 1;
        loop {
            let offset = rng.random_range(0..u_span);
            let u = u_max - offset;
            if rng.random_range(0..(2 * u + 1)) < threshold {
                return age_similarity_window_sub(real_input_age, offset as u128);
            }
        }
    }
    let a = real_input_age as u128;
    let u_min = BPS_DENOM * a;
    let u_span = WINDOW_SPREAD_SUB_BLOCKS * a;
    let u_max = u_min + u_span - 1;
    let threshold = 2 * u_min + 1;
    loop {
        let offset = rng.random_range(0..u_span);
        let u = u_max - offset;
        if rng.random_range(0..(2 * u + 1)) < threshold {
            return age_similarity_window_sub(real_input_age, offset);
        }
    }
}

/// Union of every geometric window [`draw_age_similarity_window`] can return
/// for `real_input_age`.
pub fn age_similarity_envelope(real_input_age: u64) -> (u64, u64) {
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return (MIN_DECOY_AGE_BLOCKS, real_input_age);
    }
    let u_span = WINDOW_SPREAD_SUB_BLOCKS * (real_input_age as u128);
    let (lo, _) = age_similarity_window_sub(real_input_age, u_span - 1);
    let (_, hi) = age_similarity_window_sub(real_input_age, 0);
    (lo, hi)
}

/// Pick `count` ring decoys for one real input of age `real_input_age` from an
/// aged pool, under the node/web rule (#1692 / #1693 / #1861).
///
/// `pool` pairs each candidate with its age in blocks (`chain_height −
/// creation_height`). The entries must be distinct outputs: the helper selects
/// by position, so it never returns the same entry twice, but it cannot see
/// duplicate keys. The caller removes the real inputs and anything else that
/// must not be a decoy before calling.
///
/// This is a pure port of the node's
/// `GammaDecoySelector::select_decoys_for_input` and the web signer's
/// `selectDecoysForInput` (`web/packages/wasm-signer/src/decoys.ts`):
///
/// 1. Keep candidates with age >= [`MIN_DECOY_AGE_BLOCKS`]. Refuse with
///    [`DecoySelectionError::InsufficientDecoys`] if fewer than `count` remain.
/// 2. Shuffle them with `rng`, then draw the random-offset window
///    ([`draw_age_similarity_window`]).
/// 3. Phase 1: take the first `count` in-window candidates, a uniform sample
///    without replacement from the window.
/// 4. Phase 2 (liveness fallback): fill remaining slots from the rest by
///    nearest age `|age − real_input_age|`. The sort is stable over the
///    shuffled order, so ties break randomly.
/// 5. Shuffle the result so the ring does not reveal which phase chose a decoy.
///
/// A real input younger than [`MIN_DECOY_AGE_BLOCKS`] gives a degenerate
/// window (nothing is in-window), so phase 2 fills the whole ring. That is the
/// node/web behaviour.
///
/// The CLI builder (`ring_builder::select_rpc_decoys_from_history`) is
/// deliberately stricter: it refuses when the window holds fewer than `count`,
/// with no nearest-age fill. Whether to align the two is operator decision
/// #1882, so this helper does not change the CLI.
///
/// Production callers pass a CSPRNG (`bth_util_from_random::OsRng`). Tests may
/// inject a seeded RNG.
pub fn select_aged_decoys<T: Clone, R: rand::Rng + ?Sized>(
    pool: &[(T, u64)],
    count: usize,
    real_input_age: u64,
    rng: &mut R,
) -> DecoySelectionResult<Vec<T>> {
    // 1. Confirmation floor.
    let mut eligible: Vec<&(T, u64)> = pool
        .iter()
        .filter(|(_, age)| *age >= MIN_DECOY_AGE_BLOCKS)
        .collect();
    if eligible.len() < count {
        return Err(DecoySelectionError::InsufficientDecoys {
            required: count,
            available: eligible.len(),
        });
    }

    // 2. Randomize order, so neither phase depends on chain or key order (#1771),
    //    then place the window at a random offset.
    eligible.shuffle(rng);
    let (min_age, max_age) = draw_age_similarity_window(real_input_age, rng);

    // 3. Phase 1: the first `count` in-window candidates of the shuffled set.
    let mut taken = vec![false; eligible.len()];
    let mut selected: Vec<T> = Vec::with_capacity(count);
    if min_age <= max_age {
        for (i, (item, age)) in eligible.iter().map(|e| (&e.0, e.1)).enumerate() {
            if selected.len() >= count {
                break;
            }
            if age >= min_age && age <= max_age {
                selected.push(item.clone());
                taken[i] = true;
            }
        }
    }

    // 4. Phase 2: nearest-age fill (stable sort keeps the shuffled tie order).
    if selected.len() < count {
        let mut leftovers: Vec<&(T, u64)> = eligible
            .iter()
            .enumerate()
            .filter(|(i, _)| !taken[*i])
            .map(|(_, e)| *e)
            .collect();
        leftovers.sort_by_key(|(_, age)| age.abs_diff(real_input_age));
        selected.extend(
            leftovers
                .into_iter()
                .take(count - selected.len())
                .map(|(item, _)| item.clone()),
        );
    }

    // `eligible.len() >= count`, so phase 2 always fills the ring.
    debug_assert_eq!(selected.len(), count);

    // 5. Do not leak selection order (in-window first, fallback last).
    selected.shuffle(rng);
    Ok(selected)
}

/// Configuration for decoy selection constraints.
#[derive(Clone, Debug)]
pub struct DecoySelectionConfig {
    /// Ring size (including the real input).
    /// Default: [`DEFAULT_RING_SIZE`] (20) — the node's consensus floor.
    pub ring_size: usize,

    /// Maximum cluster factor ratio between decoy and real input.
    /// A value of 1.5 means decoy factor must be <= 1.5x real factor.
    /// This prevents fee-inflation attacks where a malicious pool selects
    /// high-factor decoys to inflate progressive fees.
    /// Default: 1.5
    pub max_factor_ratio: f64,
}

impl Default for DecoySelectionConfig {
    fn default() -> Self {
        Self {
            ring_size: DEFAULT_RING_SIZE,
            max_factor_ratio: 1.5,
        }
    }
}

impl DecoySelectionConfig {
    /// Create a new configuration with custom parameters.
    pub fn new(ring_size: usize, max_factor_ratio: f64) -> Self {
        Self {
            ring_size,
            max_factor_ratio,
        }
    }

    /// Number of decoys needed (ring_size - 1, since real input is included).
    pub fn decoys_needed(&self) -> usize {
        self.ring_size.saturating_sub(1)
    }
}

/// Error type for decoy selection failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecoySelectionError {
    /// Not enough decoys available that meet the constraints.
    InsufficientDecoys { required: usize, available: usize },

    /// No UTXOs available in the pool.
    EmptyUtxoPool,

    /// The real UTXO has invalid parameters (e.g., too young to spend
    /// privately).
    InvalidRealUtxo(String),

    /// Ring size must be at least 2 (real input + 1 decoy).
    InvalidRingSize,
}

impl std::fmt::Display for DecoySelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InsufficientDecoys {
                required,
                available,
            } => {
                write!(
                    f,
                    "Insufficient decoys: need {} but only {} meet constraints",
                    required, available
                )
            }
            Self::EmptyUtxoPool => write!(f, "UTXO pool is empty"),
            Self::InvalidRealUtxo(msg) => write!(f, "Invalid real UTXO: {}", msg),
            Self::InvalidRingSize => write!(f, "Ring size must be at least 2"),
        }
    }
}

impl std::error::Error for DecoySelectionError {}

/// Result type for decoy selection.
pub type DecoySelectionResult<T> = Result<T, DecoySelectionError>;

/// A UTXO candidate for inclusion in a ring.
///
/// This is a simplified representation used during decoy selection.
/// The wallet can convert its internal UTXO type to this format.
#[derive(Clone, Debug)]
pub struct UtxoCandidate {
    /// Unique identifier for this UTXO.
    pub id: [u8; 32],

    /// Block height where this UTXO was created.
    pub created_at: u64,

    /// Amount in picocredits.
    pub amount: u64,

    /// Cluster tags for this UTXO.
    pub tags: StoredTags,
}

impl UtxoCandidate {
    /// Calculate the age of this UTXO in blocks.
    pub fn age(&self, current_block: u64) -> u64 {
        current_block.saturating_sub(self.created_at)
    }

    /// Calculate the cluster factor for this UTXO.
    ///
    /// Uses a simplified local calculation based on tag attribution percentage.
    /// A more accurate calculation would use global cluster wealth data.
    pub fn cluster_factor(&self) -> f64 {
        let tv = self.tags.to_tag_vector();
        let total_attributed = tv.total_attributed();

        // Linear interpolation: factor = 1.0 + (attribution_pct * 5.0)
        // At 0% attribution: 1.0 (anonymous)
        // At 100% attribution: 6.0 (full wealth)
        1.0 + (total_attributed as f64 / TAG_WEIGHT_SCALE as f64 * 5.0)
    }

    /// Calculate the cluster factor using global cluster wealth data.
    ///
    /// This provides a more accurate factor based on actual wealth
    /// distribution.
    pub fn cluster_factor_global(
        &self,
        cluster_wealth: &HashMap<ClusterId, u64>,
        total_supply: u64,
    ) -> f64 {
        if total_supply == 0 {
            return 1.0;
        }

        let tv = self.tags.to_tag_vector();
        let mut weighted_factor = 0.0;
        let mut total_weight = 0u64;

        // Weighted average of cluster wealth fractions
        for (cluster, weight) in tv.iter() {
            let cluster_w = cluster_wealth.get(&cluster).copied().unwrap_or(0);
            let wealth_fraction = cluster_w as f64 / total_supply as f64;
            weighted_factor += wealth_fraction * weight as f64;
            total_weight += weight as u64;
        }

        // Background weight contributes 0 (fully diffused)
        let bg = tv.background() as u64;
        total_weight += bg;

        if total_weight == 0 {
            return 1.0;
        }

        // Normalize to factor range [1.0, 6.0]
        let raw_factor = weighted_factor / total_weight as f64 * TAG_WEIGHT_SCALE as f64;
        1.0 + (raw_factor / TAG_WEIGHT_SCALE as f64 * 5.0)
    }
}

/// Select decoys for a ring signature that satisfy the age-similarity band and
/// cluster-factor ceiling.
///
/// # Arguments
///
/// * `real_utxo` - The real UTXO being spent
/// * `utxo_pool` - Pool of available UTXOs to select decoys from
/// * `current_block` - Current blockchain height
/// * `cluster_wealth` - Map of cluster IDs to their total wealth
/// * `total_supply` - Total coin supply for factor normalization
/// * `config` - Decoy selection configuration
///
/// # Constraints Applied
///
/// 1. **Age similarity**: decoy age within one random-offset window
///    ([`draw_age_similarity_window`]) that contains the real input's age at a
///    uniformly random position (width 10% of the real age, floored at
///    [`MIN_DECOY_AGE_BLOCKS`]).
/// 2. **Factor ceiling**: `decoy_factor <= real_factor * max_factor_ratio`.
///
/// Eligible candidates are shuffled (CSPRNG) before the ring is drawn, so the
/// result is not a deterministic first-N slice.
///
/// # Errors
///
/// Returns [`DecoySelectionError::InvalidRealUtxo`] if the real input is
/// younger than [`MIN_DECOY_AGE_BLOCKS`] (spending it would produce a
/// degenerate age band). Callers surfacing to users should translate this into
/// a "wait for confirmations" message.
pub fn select_decoys(
    real_utxo: &UtxoCandidate,
    utxo_pool: &[UtxoCandidate],
    current_block: u64,
    cluster_wealth: &HashMap<ClusterId, u64>,
    total_supply: u64,
    config: &DecoySelectionConfig,
) -> DecoySelectionResult<Vec<UtxoCandidate>> {
    // Validate inputs
    if config.ring_size < 2 {
        return Err(DecoySelectionError::InvalidRingSize);
    }

    if utxo_pool.is_empty() {
        return Err(DecoySelectionError::EmptyUtxoPool);
    }

    let real_age = real_utxo.age(current_block);

    // Young-input guard (mirrors node decoy_selection.rs; #611/#618). Below the
    // confirmation floor the ±5% band is degenerate (min_age > max_age).
    if real_age < MIN_DECOY_AGE_BLOCKS {
        return Err(DecoySelectionError::InvalidRealUtxo(format!(
            "UTXO is too new to spend privately — wait for at least {} confirmations \
             (current age: {} block(s))",
            MIN_DECOY_AGE_BLOCKS, real_age
        )));
    }

    let real_factor = real_utxo.cluster_factor_global(cluster_wealth, total_supply);

    // Random-offset age window (#1692), floored at the confirmation minimum.
    let mut rng = OsRng;
    let (min_age, max_age) = draw_age_similarity_window(real_age, &mut rng);

    // Calculate maximum allowed factor for decoys
    let max_allowed_factor = real_factor * config.max_factor_ratio;

    let decoys_needed = config.decoys_needed();

    // Filter candidates that meet all constraints
    let mut eligible: Vec<UtxoCandidate> = utxo_pool
        .iter()
        .filter(|candidate| {
            // Skip if same as real UTXO
            if candidate.id == real_utxo.id {
                return false;
            }

            let candidate_age = candidate.age(current_block);

            // Age constraint: within the drawn window
            if candidate_age < min_age || candidate_age > max_age {
                return false;
            }

            // Factor constraint: not significantly higher than real
            let candidate_factor = candidate.cluster_factor_global(cluster_wealth, total_supply);
            if candidate_factor > max_allowed_factor {
                return false;
            }

            true
        })
        .cloned()
        .collect();

    // Check if we have enough eligible decoys
    if eligible.len() < decoys_needed {
        return Err(DecoySelectionError::InsufficientDecoys {
            required: decoys_needed,
            available: eligible.len(),
        });
    }

    // Shuffle before taking N so ring membership is randomized, not a
    // deterministic first-N slice of a height-sorted pool.
    eligible.shuffle(&mut rng);
    eligible.truncate(decoys_needed);
    Ok(eligible)
}

/// Select decoys with fallback to a relaxed cluster-factor ceiling.
///
/// The age-similarity band is a **privacy invariant** and is never relaxed — a
/// wider band would fingerprint the transaction. Only the factor ceiling is
/// progressively relaxed if the strict ceiling yields too few decoys.
///
/// # Warning
///
/// A relaxed factor ceiling admits higher-factor decoys, which can slightly
/// raise the estimated fee. The caller should consider warning the user.
pub fn select_decoys_with_fallback(
    real_utxo: &UtxoCandidate,
    utxo_pool: &[UtxoCandidate],
    current_block: u64,
    cluster_wealth: &HashMap<ClusterId, u64>,
    total_supply: u64,
    config: &DecoySelectionConfig,
) -> DecoySelectionResult<(Vec<UtxoCandidate>, bool)> {
    // Try with original config
    match select_decoys(
        real_utxo,
        utxo_pool,
        current_block,
        cluster_wealth,
        total_supply,
        config,
    ) {
        Ok(decoys) => return Ok((decoys, false)),
        Err(DecoySelectionError::InsufficientDecoys { .. }) => {
            // Continue to fallback
        }
        Err(e) => return Err(e),
    }

    // Progressively relax ONLY the factor ceiling (never the age band).
    for relaxed_factor in [2.0_f64, 3.0, 5.0] {
        let relaxed = DecoySelectionConfig {
            ring_size: config.ring_size,
            max_factor_ratio: relaxed_factor,
        };

        match select_decoys(
            real_utxo,
            utxo_pool,
            current_block,
            cluster_wealth,
            total_supply,
            &relaxed,
        ) {
            Ok(decoys) => return Ok((decoys, true)),
            Err(DecoySelectionError::InsufficientDecoys { .. }) => continue,
            Err(e) => return Err(e),
        }
    }

    // Still insufficient after maximum relaxation — report the strict shortfall.
    select_decoys(
        real_utxo,
        utxo_pool,
        current_block,
        cluster_wealth,
        total_supply,
        config,
    )
    .map(|decoys| (decoys, true))
}

/// Validate that a set of decoys meets the selection constraints.
///
/// This can be used to verify decoys selected by an external party
/// (e.g., from a remote node) meet the expected constraints.
///
/// Age: each decoy must lie in [`age_similarity_envelope`] (the union of
/// every window a picker can draw), and the in-envelope decoys together with
/// the real input must span at most [`age_similarity_window_width`], i.e. fit
/// in a single window.
pub fn validate_decoys(
    real_utxo: &UtxoCandidate,
    decoys: &[UtxoCandidate],
    current_block: u64,
    cluster_wealth: &HashMap<ClusterId, u64>,
    total_supply: u64,
    config: &DecoySelectionConfig,
) -> Vec<(usize, String)> {
    let mut violations = Vec::new();

    let real_age = real_utxo.age(current_block);
    let real_factor = real_utxo.cluster_factor_global(cluster_wealth, total_supply);

    let (min_age, max_age) = age_similarity_envelope(real_age);
    let max_allowed_factor = real_factor * config.max_factor_ratio;

    // Single-window check over the in-envelope decoys (out-of-envelope ones
    // are reported individually below).
    let width = age_similarity_window_width(real_age);
    let in_envelope: Vec<(usize, u64)> = decoys
        .iter()
        .enumerate()
        .map(|(i, d)| (i, d.age(current_block)))
        .filter(|&(_, age)| age >= min_age && age <= max_age)
        .collect();
    let lowest = in_envelope.iter().map(|&(_, a)| a).chain([real_age]).min();
    let highest = in_envelope.iter().map(|&(_, a)| a).chain([real_age]).max();
    if let (Some(lowest), Some(highest)) = (lowest, highest) {
        let exceeds_geometric = lowest >= MIN_DECOY_AGE_BLOCKS
            && (highest as u128) * BPS_DENOM >= (lowest as u128) * WINDOW_RATIO_NUM;
        if highest - lowest > width || exceeds_geometric {
            // Attribute the violation to the decoy farthest from the real age.
            if let Some(&(i, age)) = in_envelope
                .iter()
                .max_by_key(|&&(_, a)| a.abs_diff(real_age))
            {
                violations.push((
                    i,
                    format!(
                        "Ring age span [{lowest}, {highest}] ({}) exceeds one geometric window (max width {width}, decoy age {age})",
                        highest - lowest
                    ),
                ));
            }
        }
    }

    for (i, decoy) in decoys.iter().enumerate() {
        let decoy_age = decoy.age(current_block);
        let decoy_factor = decoy.cluster_factor_global(cluster_wealth, total_supply);

        if decoy_age < min_age {
            violations.push((
                i,
                format!("Decoy too young: age {} < min {}", decoy_age, min_age),
            ));
        }

        if decoy_age > max_age {
            violations.push((
                i,
                format!("Decoy too old: age {} > max {}", decoy_age, max_age),
            ));
        }

        if decoy_factor > max_allowed_factor {
            violations.push((
                i,
                format!(
                    "Decoy factor too high: {:.2} > max {:.2}",
                    decoy_factor, max_allowed_factor
                ),
            ));
        }
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_utxo(id: u8, created_at: u64, tags: &[(u64, u32)]) -> UtxoCandidate {
        let mut stored_tags = StoredTags::new();
        stored_tags.tags = tags.iter().map(|&(c, w)| (c, w)).collect();

        UtxoCandidate {
            id: [id; 32],
            created_at,
            amount: 1_000_000_000_000,
            tags: stored_tags,
        }
    }

    fn create_cluster_wealth() -> HashMap<ClusterId, u64> {
        let mut wealth = HashMap::new();
        wealth.insert(ClusterId::new(1), 1_000_000_000_000); // 10%
        wealth.insert(ClusterId::new(2), 2_000_000_000_000); // 20%
        wealth.insert(ClusterId::new(3), 500_000_000_000); // 5%
        wealth
    }

    const TOTAL_SUPPLY: u64 = 10_000_000_000_000;
    const CURRENT_BLOCK: u64 = 10_000;

    /// Build a pool of `n` decoy candidates that every random-offset window
    /// of a real input created at `real_created_at` contains, all with the
    /// given tags. Since #1692 the windows only share the real age itself, so
    /// every candidate sits at the real age.
    fn in_band_pool(n: usize, real_created_at: u64, tags: &[(u64, u32)]) -> Vec<UtxoCandidate> {
        let mut pool = Vec::new();
        for i in 0..n {
            pool.push(create_utxo((i + 1) as u8, real_created_at, tags));
        }
        pool
    }

    #[test]
    fn test_config_defaults() {
        let config = DecoySelectionConfig::default();
        assert_eq!(config.ring_size, 20);
        assert_eq!(config.max_factor_ratio, 1.5);
        assert_eq!(config.decoys_needed(), 19);
        // Ring size must match the node's consensus floor.
        assert_eq!(config.ring_size, DEFAULT_RING_SIZE);
    }

    #[test]
    fn test_age_similarity_band() {
        // ±5% around a healthy age.
        assert_eq!(age_similarity_band(1000), (950, 1050));
        assert_eq!(age_similarity_band(100), (95, 105));
        // ±5% of 50 is ±2 (floored) -> [48, 52]; above the confirmation floor.
        let (min_age, max_age) = age_similarity_band(50);
        assert_eq!(min_age, 48);
        assert_eq!(max_age, 52);
        // ±5% of 80 is ±4 -> min 76.
        let (min_floor, _) = age_similarity_band(80);
        assert_eq!(min_floor, 76);
    }

    #[test]
    fn test_age_similarity_window_matches_node_rule() {
        assert_eq!(age_similarity_window_width(1000), 100);
        assert_eq!(age_similarity_window(1000, 0), (1000, 1099));
        assert_eq!(age_similarity_window(1000, 999_999), (910, 1000));
        assert_eq!(age_similarity_window(1000, 499_999), (955, 1050));
        assert_eq!(age_similarity_window(1000, 2_000_000), (910, 1000));
        assert_eq!(age_similarity_envelope(1000), (910, 1099));
        let mut rng = OsRng;
        for _ in 0..200 {
            let (lo, hi) = draw_age_similarity_window(1000, &mut rng);
            assert!(lo <= 1000 && 1000 <= hi && hi - lo <= 100);
            assert!((hi as u128) * BPS_DENOM < (lo as u128) * WINDOW_RATIO_NUM);
        }
    }

    #[test]
    fn test_validate_decoys_accepts_offset_window_and_rejects_wide_rings() {
        let real_utxo = create_utxo(0, 9_000, &[]); // age 1000
        let cluster_wealth = create_cluster_wealth();
        let config = DecoySelectionConfig::default();
        // A ring from the window [1000, 1100] (ages 1052..=1088): valid even
        // though every decoy is older than the centred band's upper bound.
        let young_edge: Vec<_> = (0..19u8)
            .map(|i| create_utxo(i + 1, CURRENT_BLOCK - (1_052 + i as u64 * 2), &[]))
            .collect();
        assert!(validate_decoys(
            &real_utxo,
            &young_edge,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config
        )
        .is_empty());
        // Decoys at 925 and 1075 both lie in the envelope [900, 1100], but no
        // single 100-block window holds them both.
        let wide = vec![create_utxo(1, 9_075, &[]), create_utxo(2, 8_925, &[])];
        let violations = validate_decoys(
            &real_utxo,
            &wide,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        );
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].1.contains("span"));
    }

    #[test]
    fn test_age_similarity_band_floor() {
        // A tiny age produces a degenerate band (min > max) after flooring.
        let (min_age, max_age) = age_similarity_band(5);
        assert_eq!(min_age, MIN_DECOY_AGE_BLOCKS);
        assert_eq!(max_age, 5);
        assert!(min_age > max_age, "degenerate band expected for young age");
    }

    #[test]
    fn test_utxo_age_calculation() {
        let utxo = create_utxo(1, 5_000, &[]);
        assert_eq!(utxo.age(10_000), 5_000);
        assert_eq!(utxo.age(5_000), 0);
        assert_eq!(utxo.age(3_000), 0); // Saturating sub
    }

    #[test]
    fn test_cluster_factor_anonymous() {
        let utxo = create_utxo(1, 5_000, &[]);
        let factor = utxo.cluster_factor();
        assert!((factor - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_cluster_factor_full_attribution() {
        let utxo = create_utxo(1, 5_000, &[(1, TAG_WEIGHT_SCALE)]);
        let factor = utxo.cluster_factor();
        assert!((factor - 6.0).abs() < 0.001);
    }

    #[test]
    fn test_select_decoys_basic() {
        // Real input created at 9_000 -> age 1000 -> window envelope [900, 1100].
        let real_utxo = create_utxo(0, 9_000, &[(1, TAG_WEIGHT_SCALE / 2)]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(25, 9_000, &[(1, TAG_WEIGHT_SCALE / 2)]);

        let config = DecoySelectionConfig::default(); // ring 20, needs 19
        let result = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        );

        assert!(result.is_ok(), "{:?}", result.err());
        let decoys = result.unwrap();
        assert_eq!(decoys.len(), 19);
        // All within the ±5% window envelope.
        for d in &decoys {
            let age = d.age(CURRENT_BLOCK);
            assert!((900..=1100).contains(&age), "age {} out of band", age);
        }
    }

    #[test]
    fn test_select_decoys_age_filtering() {
        // Real age 1000 -> window envelope [900, 1100] (±5% windows).
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();

        let mut pool = in_band_pool(19, 9_000, &[]);
        // Add clearly out-of-band candidates that must never be selected.
        pool.push(create_utxo(200, 9_800, &[])); // age 200 - too young
        pool.push(create_utxo(201, 8_000, &[])); // age 2000 - too old

        let config = DecoySelectionConfig::default();
        let decoys = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        )
        .expect("selection should succeed");

        for decoy in &decoys {
            let age = decoy.age(CURRENT_BLOCK);
            assert!((900..=1100).contains(&age), "Age {} out of band", age);
            assert_ne!(decoy.id, [200u8; 32]);
            assert_ne!(decoy.id, [201u8; 32]);
        }
    }

    #[test]
    fn test_select_decoys_factor_filtering() {
        // Real ~25% attribution to a wealthy cluster (50% of supply).
        let real_utxo = create_utxo(0, 9_000, &[(1, TAG_WEIGHT_SCALE / 4)]);
        let mut cluster_wealth = HashMap::new();
        cluster_wealth.insert(ClusterId::new(1), 5_000_000_000_000); // 50% of supply

        // 19 acceptable low-factor (anonymous) decoys plus one 100%-attribution
        // decoy whose factor exceeds real_factor * 1.5 and must be excluded.
        let mut pool = in_band_pool(19, 9_000, &[]);
        pool.push(create_utxo(250, 9_000, &[(1, TAG_WEIGHT_SCALE)]));

        let config = DecoySelectionConfig::default();
        let decoys = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        )
        .expect("selection should succeed");

        for decoy in &decoys {
            assert_ne!(
                decoy.id, [250u8; 32],
                "High-factor decoy should be excluded"
            );
        }
    }

    #[test]
    fn test_select_decoys_insufficient() {
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(2, 9_000, &[]);

        let config = DecoySelectionConfig::default(); // needs 19
        let result = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        );

        assert!(matches!(
            result,
            Err(DecoySelectionError::InsufficientDecoys {
                required: 19,
                available: 2
            })
        ));
    }

    #[test]
    fn test_select_decoys_empty_pool() {
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();

        let result = select_decoys(
            &real_utxo,
            &[],
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        );

        assert!(matches!(result, Err(DecoySelectionError::EmptyUtxoPool)));
    }

    #[test]
    fn test_select_decoys_invalid_ring_size() {
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(5, 9_000, &[]);

        let config = DecoySelectionConfig {
            ring_size: 1, // Invalid
            max_factor_ratio: 1.5,
        };

        let result = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        );

        assert!(matches!(result, Err(DecoySelectionError::InvalidRingSize)));
    }

    #[test]
    fn test_select_decoys_young_input_rejected() {
        // Real input younger than the confirmation floor must be rejected
        // cleanly (no panic, no degenerate band).
        let real_utxo = create_utxo(0, CURRENT_BLOCK - 5, &[]); // age 5 < 10
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(25, 9_000, &[]);

        let result = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        );

        match result {
            Err(DecoySelectionError::InvalidRealUtxo(msg)) => {
                assert!(msg.contains("too new"), "unexpected message: {}", msg);
            }
            other => panic!("expected InvalidRealUtxo, got {:?}", other),
        }
    }

    #[test]
    fn test_select_decoys_zero_age_rejected() {
        // Age 0 is a special case of the young-input guard.
        let real_utxo = create_utxo(0, CURRENT_BLOCK, &[]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(25, 9_000, &[]);

        let result = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        );

        assert!(matches!(
            result,
            Err(DecoySelectionError::InvalidRealUtxo(_))
        ));
    }

    #[test]
    fn test_select_decoys_excludes_self() {
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();

        // Pool includes the real UTXO (same id) plus enough in-band decoys.
        let mut pool = in_band_pool(25, 9_000, &[]);
        pool.push(create_utxo(0, 9_000, &[])); // same id as real

        let decoys = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        )
        .expect("selection should succeed");

        for decoy in &decoys {
            assert_ne!(decoy.id, real_utxo.id, "Real UTXO should not be in decoys");
        }
    }

    #[test]
    fn test_select_decoys_is_randomized() {
        // With a pool much larger than needed, the selected set should not be
        // the deterministic first-19 of the input order (astronomically
        // unlikely under a fair shuffle).
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(60, 9_000, &[]);

        let first_n_ids: Vec<[u8; 32]> = pool.iter().take(19).map(|c| c.id).collect();

        let decoys = select_decoys(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        )
        .expect("selection should succeed");
        let selected_ids: Vec<[u8; 32]> = decoys.iter().map(|c| c.id).collect();

        assert_eq!(selected_ids.len(), 19);
        assert_ne!(
            selected_ids, first_n_ids,
            "selection must be shuffled, not a deterministic first-N slice"
        );
    }

    #[test]
    fn test_select_decoys_with_fallback_success_first_try() {
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();
        let pool = in_band_pool(25, 9_000, &[]);

        let (decoys, relaxed) = select_decoys_with_fallback(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        )
        .expect("selection should succeed");

        assert_eq!(decoys.len(), 19);
        assert!(!relaxed, "Should succeed without relaxation");
    }

    #[test]
    fn test_select_decoys_with_fallback_relaxes_factor() {
        // Real input is anonymous (factor 1.0); strict ceiling 1.5x = 1.5.
        let real_utxo = create_utxo(0, 9_000, &[]);
        // Cluster 1 is wealthy so attributed decoys have a high factor.
        let mut cluster_wealth = HashMap::new();
        cluster_wealth.insert(ClusterId::new(1), 5_000_000_000_000); // 50%

        // All in-band decoys are attributed to the wealthy cluster (high
        // factor) — the strict ceiling excludes them, forcing relaxation.
        let pool = in_band_pool(25, 9_000, &[(1, TAG_WEIGHT_SCALE)]);

        let (decoys, relaxed) = select_decoys_with_fallback(
            &real_utxo,
            &pool,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        )
        .expect("selection should succeed after relaxation");

        assert_eq!(decoys.len(), 19);
        assert!(relaxed, "Should indicate the factor ceiling was relaxed");
    }

    #[test]
    fn test_validate_decoys_all_valid() {
        // Real age 1000 -> geometric midpoint window [955, 1050] inside envelope [910,
        // 1099].
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();

        let decoys = vec![
            create_utxo(1, 9_045, &[]), // age 955 - in geometric window [955, 1050]
            create_utxo(2, 8_950, &[]), // age 1050 - in geometric window [955, 1050]
        ];

        let violations = validate_decoys(
            &real_utxo,
            &decoys,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        );

        assert!(
            violations.is_empty(),
            "Expected no violations: {:?}",
            violations
        );
    }

    #[test]
    fn test_validate_decoys_age_violations() {
        // Real age 1000 -> window envelope [900, 1100] (±5% windows).
        let real_utxo = create_utxo(0, 9_000, &[]);
        let cluster_wealth = create_cluster_wealth();

        let decoys = vec![
            create_utxo(1, 9_800, &[]), // age 200 - too young
            create_utxo(2, 9_000, &[]), // age 1000 - valid
            create_utxo(3, 5_000, &[]), // age 5000 - too old
        ];

        let violations = validate_decoys(
            &real_utxo,
            &decoys,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &DecoySelectionConfig::default(),
        );

        assert_eq!(violations.len(), 2);
        assert_eq!(violations[0].0, 0); // First decoy
        assert!(violations[0].1.contains("too young"));
        assert_eq!(violations[1].0, 2); // Third decoy
        assert!(violations[1].1.contains("too old"));
    }

    #[test]
    fn test_validate_decoys_factor_violation() {
        let real_utxo = create_utxo(0, 9_000, &[]);

        let mut cluster_wealth = HashMap::new();
        cluster_wealth.insert(ClusterId::new(1), 5_000_000_000_000); // 50% of supply

        // Decoy age in band (age 1000), but 100% attribution -> high factor.
        let decoys = vec![create_utxo(1, 9_000, &[(1, TAG_WEIGHT_SCALE)])];

        let config = DecoySelectionConfig::default();

        let real_factor = real_utxo.cluster_factor_global(&cluster_wealth, TOTAL_SUPPLY);
        let decoy_factor = decoys[0].cluster_factor_global(&cluster_wealth, TOTAL_SUPPLY);
        assert!(
            decoy_factor > real_factor * config.max_factor_ratio,
            "Decoy factor {} should exceed max allowed {}",
            decoy_factor,
            real_factor * config.max_factor_ratio
        );

        let violations = validate_decoys(
            &real_utxo,
            &decoys,
            CURRENT_BLOCK,
            &cluster_wealth,
            TOTAL_SUPPLY,
            &config,
        );

        assert_eq!(
            violations.len(),
            1,
            "Should detect 1 violation: {:?}",
            violations
        );
        assert!(violations[0].1.contains("factor too high"));
    }

    #[test]
    fn test_error_display() {
        let e1 = DecoySelectionError::InsufficientDecoys {
            required: 19,
            available: 5,
        };
        assert!(e1.to_string().contains("19"));
        assert!(e1.to_string().contains("5"));

        let e2 = DecoySelectionError::EmptyUtxoPool;
        assert!(e2.to_string().contains("empty"));

        let e3 = DecoySelectionError::InvalidRealUtxo("test".to_string());
        assert!(e3.to_string().contains("test"));

        let e4 = DecoySelectionError::InvalidRingSize;
        assert!(e4.to_string().contains("at least 2"));
    }

    /// Parity with the node and web pickers (#1861): the shared vectors in
    /// `decoy-age-band.json` pin the window placement and the RNG-independent
    /// nearest-age fallback that `select_aged_decoys` (the mobile route) runs.
    #[test]
    fn test_select_aged_decoys_matches_shared_web_fixture() {
        use rand::SeedableRng;
        let raw = include_str!("../../web/packages/wasm-signer/test/fixtures/decoy-age-band.json");
        let fixture: serde_json::Value = serde_json::from_str(raw).expect("fixture parses");
        assert_eq!(
            fixture["minDecoyAgeBlocks"].as_u64().unwrap(),
            MIN_DECOY_AGE_BLOCKS
        );
        assert_eq!(
            fixture["ageSimilaritySpreadBps"].as_u64().unwrap(),
            AGE_SIMILARITY_SPREAD_BPS
        );

        // fallback[]: the selected SET is RNG-independent by construction.
        let fallback = fixture["fallback"].as_array().unwrap();
        assert!(!fallback.is_empty());
        for case in fallback {
            let real = case["realAge"].as_u64().unwrap();
            let count = case["count"].as_u64().unwrap() as usize;
            let pool: Vec<(u64, u64)> = case["poolAges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| (a.as_u64().unwrap(), a.as_u64().unwrap()))
                .collect();
            let mut expected: Vec<u64> = case["expectedAges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_u64().unwrap())
                .collect();
            expected.sort_unstable();
            for seed in 0..32u64 {
                let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
                let mut ages = select_aged_decoys(&pool, count, real, &mut rng)
                    .expect("fallback case selects");
                ages.sort_unstable();
                assert_eq!(ages, expected, "{}", case["name"]);
            }
        }

        for e in fixture["envelopes"].as_array().unwrap() {
            let real = e["realAge"].as_u64().unwrap();
            assert_eq!(
                age_similarity_envelope(real),
                (e["minAge"].as_u64().unwrap(), e["maxAge"].as_u64().unwrap()),
                "envelope for {real}"
            );
        }

        // windows[]: for each pinned (realAge, offset), a pool dense across the
        // envelope must yield a ring entirely inside SOME drawn window, and
        // every window the helper can draw is one of the pinned placements.
        for v in fixture["windows"].as_array().unwrap() {
            let real = v["realAge"].as_u64().unwrap();
            let offset = v["offset"].as_u64().unwrap();
            let window = age_similarity_window(real, offset);
            assert_eq!(window.0, v["minAge"].as_u64().unwrap());
            assert_eq!(window.1, v["maxAge"].as_u64().unwrap());
            if v["degenerate"].as_bool().unwrap() {
                continue;
            }
            // 19 copies of each sampled age in the envelope: phase 1 always
            // fills, so every decoy must lie inside one window of width W that
            // also contains the real age.
            // Ages are sampled every `W / 20` blocks so any window of width W
            // still holds well over 19 candidates, even for huge real ages.
            let (lo, hi) = age_similarity_envelope(real);
            let width = age_similarity_window_width(real);
            let step = (width / 20).max(1) as usize;
            let pool: Vec<(u64, u64)> = (lo..=hi)
                .step_by(step)
                .chain([hi])
                .flat_map(|age| std::iter::repeat_n((age, age), 19))
                .collect();
            for seed in 0..8u64 {
                let mut rng = rand::rngs::StdRng::seed_from_u64(seed ^ offset);
                let ages = select_aged_decoys(&pool, 19, real, &mut rng).unwrap();
                let min = *ages.iter().min().unwrap();
                let max = *ages.iter().max().unwrap();
                assert!(
                    min.min(real) + width >= max.max(real),
                    "ring {ages:?} for real {real} spans more than one window (W={width})"
                );
                assert!(ages.iter().all(|&a| a >= MIN_DECOY_AGE_BLOCKS));
            }
        }
    }

    #[test]
    fn test_select_aged_decoys_phase1_stays_in_drawn_window() {
        use rand::SeedableRng;
        let real = 10_000u64;
        let pool: Vec<(u64, u64)> = (10..30_000u64).map(|a| (a, a)).collect();
        for seed in 0..64u64 {
            // Replay the helper's RNG to recover the window it drew.
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let picked = select_aged_decoys(&pool, 19, real, &mut rng).unwrap();
            let mut replay = rand::rngs::StdRng::seed_from_u64(seed);
            let mut eligible: Vec<&(u64, u64)> = pool.iter().collect();
            eligible.shuffle(&mut replay);
            let (min_age, max_age) = draw_age_similarity_window(real, &mut replay);
            assert!(min_age <= real && real <= max_age);
            assert_eq!(picked.len(), 19);
            assert!(
                picked.iter().all(|&a| a >= min_age && a <= max_age),
                "seed {seed}: {picked:?} outside [{min_age}, {max_age}]"
            );
        }
    }

    #[test]
    fn test_select_aged_decoys_refuses_below_confirmation_floor() {
        // 28 candidates, but only 18 are confirmed (age >= 10).
        let pool: Vec<(u64, u64)> = (0..10u64).chain(100..118).map(|a| (a, a)).collect();
        let err = select_aged_decoys(&pool, 19, 105, &mut OsRng).unwrap_err();
        assert_eq!(
            err,
            DecoySelectionError::InsufficientDecoys {
                required: 19,
                available: 18
            }
        );
    }

    #[test]
    fn test_select_aged_decoys_is_randomized_and_distinct() {
        let pool: Vec<(u64, u64)> = (0..400u64).map(|i| (i, 1_000 + i)).collect();
        let a = select_aged_decoys(&pool, 19, 1_200, &mut OsRng).unwrap();
        let b = select_aged_decoys(&pool, 19, 1_200, &mut OsRng).unwrap();
        assert_ne!(a, b, "two draws over a large pool should differ");
        let mut sorted = a.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 19, "no entry is selected twice");
    }
}
