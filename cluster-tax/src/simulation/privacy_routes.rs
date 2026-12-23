//! Production decoy-route privacy simulation (#1700).
//!
//! The legacy model in [`super::privacy`] simulates global-gamma age weighting
//! plus cluster-similarity-aware decoy selection — a design that no production
//! ring producer runs. This module instead drives faithful ports of the three
//! decoy pickers that actually build rings today and measures, per route, how
//! identifiable the real input is.
//!
//! # Routes
//!
//! | route         | production code                                                              | used by                                              |
//! |---------------|------------------------------------------------------------------------------|------------------------------------------------------|
//! | `node`        | `GammaDecoySelector::select_decoys_for_input` (`botho/src/decoy_selection.rs`) | `Ledger::get_decoy_outputs_for_input`, node wallet, detached signer |
//! | `cli`         | `select_rpc_decoys_from_history` → `select_rpc_decoy_pool` (`botho-wallet/src/ring_builder.rs`) | `botho-wallet` thin CLI wallet |
//! | `web`         | `selectDecoysForInput` (`web/packages/wasm-signer/src/decoys.ts`, #1735)      | web wallet, MetaMask Snap, claim links               |
//! | `web-pre-1735`| historical: the chain-ordered `decoyPool[(i*19 + j) % len]` window `send.ts` used before #1735 | nothing (kept for before/after comparison; not in `production`) |
//!
//! `cluster-tax` cannot depend on `botho` / `botho-wallet` (they depend on
//! `cluster-tax`), so the native pickers are **ported** here. The ports are
//! pinned to the production functions by
//! `botho/tests/privacy_sim_route_parity.rs`, which feeds identical candidates
//! and identically-seeded RNGs to both and asserts identical output.
//!
//! The `web` port is pinned the same way to the TypeScript picker's recorded
//! output: `web/packages/wasm-signer/test/ct-economics-selection.test.ts` runs
//! the real `send.ts` → `selectDecoysForInput` with `crypto.getRandomValues`
//! stubbed by a seeded mulberry32 stream and records the rings in
//! `scripts/research/ct-economics/web-selection.json`. The parity test replays
//! the same pools through [`web_select_decoys_for_input`] driven by
//! [`Mulberry32`] with the same seeds and requires identical rings (including
//! order), and checks the shared `decoy-age-band.json` fixture.
//!
//! # Chain model
//!
//! Ring privacy depends on the age density of the candidate set, so instead of
//! the legacy gamma-aged pool (which concentrates every output around the
//! gamma mean) the UTXO set is an explicit chain: `outputs_per_block` outputs
//! created at every height `1..=tip_height`. Cluster-tag profiles for each
//! output come from the legacy [`OutputPoolGenerator`] mix
//! (standard/exchange/whale/coinbase/mixed), drawn deterministically per output
//! id.
//!
//! # What is reported
//!
//! For each `(route, real input age)` row:
//!
//! - the real input's **age rank** within its ring (1 = youngest of 20, 20 =
//!   oldest): the full histogram, the youngest/oldest rates and a χ² statistic
//!   against the uniform distribution an ideal picker would produce;
//! - the **argmax identification rate** of each adversary: the probability the
//!   adversary's single top-scored ring member is the real input (ties split
//!   uniformly, so a uniform adversary scores exactly 1/20 = 5%).
//!
//! Adversaries: `Naive` (uniform), `Age-Heuristic` (gamma spend pdf),
//! `Age-Rank` (picker-aware: always guesses the age rank that was most often
//! the real input's on an independent set of training rings), `Band-Center`
//! (closest to midrange), `Window-Likelihood` (Bayes-optimal picker-aware
//! likelihood incorporating the window-width and decoy-combinatorial terms,
//! #1862), `Cluster-Fingerprint` (matches each member's tags against the
//! output's published tags) and `Combined` (age-heuristic × cluster, as in the
//! legacy model).
//!
//! # Placement rule (#1692 / #1755 / #1862)
//!
//! All three production pickers draw one fixed log-width (geometric) age window
//! per ring (ratio `1 + 2 × spread` = `1.10×`, lower edge log-uniform over
//! windows covering the real age) and sample decoys uniformly inside it.
//! #1809's linear-width offset window (`W = 2 × floor(real × 5%)`) made the
//! real input's rank uniform, but its real-age-dependent width let
//! `Window-Likelihood` score ~8.5% vs 5.0% (#1862). Setting the width from the
//! window's lower edge makes ring members exchangeable given the ring apart
//! from the spend-age prior. Before #1692 the node clamped a gamma target into
//! a band centred on the real age (real input youngest/oldest at most ages),
//! and the CLI and web sampled that centred band uniformly (real input the
//! median member, #1755).
//!
//! The native producers stamp every output with the REAL input's tags decayed
//! one hop, in plaintext (`ClusterTagVector::merge_weighted`; decoys never
//! contribute), and none of the three pickers looks at tags. The web signer
//! publishes empty output tags, so the cluster adversary has nothing to match
//! there.

use rand::{seq::SliceRandom, Rng, RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use rand_distr::{Distribution, Gamma};
use std::collections::{HashMap, HashSet};

use super::privacy::{
    inherited_output_tags, Adversary, AgeAdversary, ClusterAdversary, CombinedAdversary,
    NaiveAdversary, OutputPoolGenerator, PoolConfig, SimulatedOutput, DECOY_COUNT, RING_SIZE,
};

// ============================================================================
// Production constants (mirrored; pinned by the botho parity test)
// ============================================================================

/// `DEFAULT_GAMMA_SHAPE` in `botho/src/decoy_selection.rs`.
pub const NODE_GAMMA_SHAPE: f64 = 19.28;
/// `DEFAULT_GAMMA_SCALE_DAYS` in `botho/src/decoy_selection.rs`.
pub const NODE_GAMMA_SCALE_DAYS: f64 = 1.61;
/// `BLOCKS_PER_DAY` in `botho/src/decoy_selection.rs`: derived from the
/// mainnet policy's 5 s target block time (17,280/day) since #1692. Imported
/// from the shared [`crate::consensus_fee::MAINNET_BLOCKS_PER_YEAR`], not
/// restated.
pub const NODE_BLOCKS_PER_DAY: f64 = (crate::consensus_fee::MAINNET_BLOCKS_PER_YEAR / 365) as f64;
/// `MIN_DECOY_AGE_BLOCKS` (node and `botho-wallet`).
pub const MIN_DECOY_AGE_BLOCKS: u64 = 10;
/// `AGE_SIMILARITY_SPREAD_BPS` (node and `botho-wallet`): ±5% (total window
/// width 10%; ±10% before #1692).
pub const AGE_SIMILARITY_SPREAD_BPS: u64 = 500;

/// χ² critical value for 19 degrees of freedom at p = 0.01. A rank histogram
/// whose χ² exceeds this is distinguishable from uniform at the 1% level.
pub const CHI2_CRIT_DF19_P01: f64 = 36.191;

/// Port of `age_similarity_band` (`botho/src/decoy_selection.rs`): the band
/// CENTRED on the real age. No picker uses it since #1692; it is the reference
/// band of the shared fixture.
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

/// Port of `age_similarity_window_width`: tight upper bound `floor(real_age ×
/// 2 × spread / 10_000)` on `max_age − min_age` across every geometric window
/// drawable for `real_input_age`.
pub fn age_similarity_window_width(real_input_age: u64) -> u64 {
    ((real_input_age as u128 * WINDOW_SPREAD_SUB_BLOCKS) / BPS_DENOM) as u64
}

/// Port of `age_similarity_window` (#1862): inclusive fixed log-width
/// (geometric) window at sub-block `offset` (`0..2*spread*real_age`, clamped),
/// lower bound floored at [`MIN_DECOY_AGE_BLOCKS`].
pub fn age_similarity_window(real_input_age: u64, offset: u64) -> (u64, u64) {
    age_similarity_window_sub(real_input_age, offset as u128)
}

/// Port of `draw_age_similarity_window` (node and `botho-wallet`, #1862):
/// sub-block `u` in `[10_000·real, (10_000 + 2·spread)·real)` drawn with weight
/// `∝ 1 / (2u + 1)` via exact integer rejection sampling.
pub fn draw_age_similarity_window<R: Rng + ?Sized>(real_input_age: u64, rng: &mut R) -> (u64, u64) {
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

/// Port of `age_similarity_envelope`: the union of every geometric window
/// [`draw_age_similarity_window`] can return for `real_input_age`.
pub fn age_similarity_envelope(real_input_age: u64) -> (u64, u64) {
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return (MIN_DECOY_AGE_BLOCKS, real_input_age);
    }
    let u_span = WINDOW_SPREAD_SUB_BLOCKS * (real_input_age as u128);
    let (lo, _) = age_similarity_window_sub(real_input_age, u_span - 1);
    let (_, hi) = age_similarity_window_sub(real_input_age, 0);
    (lo, hi)
}

/// The members of an age-sorted candidate list inside `window` (inclusive),
/// by binary search. Empty for a degenerate window.
pub fn window_slice(sorted: &[RouteCandidate], (lo, hi): (u64, u64)) -> &[RouteCandidate] {
    if lo > hi {
        return &[];
    }
    let a = sorted.partition_point(|c| c.age_blocks < lo);
    let b = sorted.partition_point(|c| c.age_blocks <= hi);
    &sorted[a..b.max(a)]
}

/// Uniform ordered sample of `count` indices from `0..len` without
/// replacement: a partial Fisher–Yates over a sparse swap map, so the cost is
/// `O(count)` whatever `len` is. `draw(n)` must return a uniform index in
/// `0..n`.
fn sparse_partial_fisher_yates<F: FnMut(usize) -> usize>(
    len: usize,
    count: usize,
    mut draw: F,
) -> Vec<usize> {
    let mut swapped: HashMap<usize, usize> = HashMap::with_capacity(2 * count);
    let at = |m: &HashMap<usize, usize>, i: usize| *m.get(&i).unwrap_or(&i);
    let mut picked = Vec::with_capacity(count);
    for i in 0..count {
        let j = i + draw(len - i);
        let (vi, vj) = (at(&swapped, i), at(&swapped, j));
        swapped.insert(i, vj);
        swapped.insert(j, vi);
        picked.push(vj);
    }
    picked
}

/// A decoy candidate as the pickers see it: an identity and an age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteCandidate {
    /// One-time target key (the identity every producer de-duplicates on).
    pub key: [u8; 32],
    /// Age in blocks at the current tip.
    pub age_blocks: u64,
}

/// Selection failure, mirroring the production error cases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// Not enough eligible candidates (node `InsufficientCandidates`, CLI
    /// "Not enough age-similar decoy outputs", web "Not enough decoys").
    InsufficientCandidates { required: usize, available: usize },
    /// The real input is younger than [`MIN_DECOY_AGE_BLOCKS`] (CLI guard).
    InputTooYoung,
    /// Invalid gamma parameters (node).
    InvalidDistribution,
}

fn node_gamma() -> Result<Gamma<f64>, RouteError> {
    Gamma::new(
        NODE_GAMMA_SHAPE,
        NODE_GAMMA_SCALE_DAYS * NODE_BLOCKS_PER_DAY,
    )
    .map_err(|_| RouteError::InvalidDistribution)
}

// ============================================================================
// Route `node`: GammaDecoySelector::select_decoys_for_input
// ============================================================================

/// Literal port of `GammaDecoySelector::select_decoys_for_input` (#1692).
///
/// After the insufficient-candidates check the eligible set is shuffled once
/// with `rng` (#1771 / #1786), then one random-offset window is drawn
/// ([`draw_age_similarity_window`]). Phase 1 takes the first `count` in-window
/// candidates in shuffled order (a uniform sample); phase 2 fills any
/// shortfall with the nearest-aged eligible candidates to the real age (stable
/// sort over the shuffled order). Returns the selected keys in selection
/// order. The gamma spend model plays no part since #1692.
pub fn node_select_decoys_for_input<R: Rng>(
    candidates: &[RouteCandidate],
    count: usize,
    exclude_keys: &[[u8; 32]],
    real_input_age: u64,
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let mut eligible = node_eligible(candidates, count, exclude_keys)?;
    eligible.shuffle(rng);
    let window = draw_age_similarity_window(real_input_age, rng);
    node_pick_from_shuffled(&eligible, count, exclude_keys, real_input_age, window)
}

/// [`node_select_decoys_for_input`] with the window already drawn: same
/// eligibility check and shuffle, no window draw. The simulation uses it when
/// its fast path ([`node_select_decoys_banded`]) drew a window too thin to fill
/// the ring, so the window keeps its uniform offset.
pub fn node_select_decoys_in_window<R: Rng>(
    candidates: &[RouteCandidate],
    count: usize,
    exclude_keys: &[[u8; 32]],
    real_input_age: u64,
    window: (u64, u64),
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let mut eligible = node_eligible(candidates, count, exclude_keys)?;
    eligible.shuffle(rng);
    node_pick_from_shuffled(&eligible, count, exclude_keys, real_input_age, window)
}

fn node_eligible<'a>(
    candidates: &'a [RouteCandidate],
    count: usize,
    exclude_keys: &[[u8; 32]],
) -> Result<Vec<&'a RouteCandidate>, RouteError> {
    let eligible: Vec<&RouteCandidate> = candidates
        .iter()
        .filter(|c| c.age_blocks >= MIN_DECOY_AGE_BLOCKS && !exclude_keys.contains(&c.key))
        .collect();
    if eligible.len() < count {
        return Err(RouteError::InsufficientCandidates {
            required: count,
            available: eligible.len(),
        });
    }
    Ok(eligible)
}

fn node_pick_from_shuffled(
    eligible: &[&RouteCandidate],
    count: usize,
    exclude_keys: &[[u8; 32]],
    real_input_age: u64,
    (min_age, max_age): (u64, u64),
) -> Result<Vec<[u8; 32]>, RouteError> {
    let mut selected = Vec::with_capacity(count);
    let mut used_keys = exclude_keys.to_vec();

    if min_age <= max_age {
        for c in eligible {
            if selected.len() >= count {
                break;
            }
            if c.age_blocks < min_age || c.age_blocks > max_age || used_keys.contains(&c.key) {
                continue;
            }
            selected.push(c.key);
            used_keys.push(c.key);
        }
    }

    if selected.len() < count {
        let mut leftovers: Vec<&&RouteCandidate> = eligible
            .iter()
            .filter(|c| !used_keys.contains(&c.key))
            .collect();
        leftovers.sort_by_key(|c| (c.age_blocks as i64 - real_input_age as i64).unsigned_abs());
        for candidate in leftovers {
            if selected.len() >= count {
                break;
            }
            if used_keys.contains(&candidate.key) {
                continue;
            }
            selected.push(candidate.key);
            used_keys.push(candidate.key);
        }
    }

    if selected.len() < count {
        return Err(RouteError::InsufficientCandidates {
            required: count,
            available: selected.len(),
        });
    }

    Ok(selected)
}

/// Fast path for [`node_select_decoys_for_input`] once the window is drawn.
///
/// `window_band` must be exactly the eligible (non-excluded) candidates inside
/// the drawn window; `eligible_total` is the number of eligible candidates in
/// the full list. When the window can supply all `count` decoys, the literal
/// port takes the first `count` window members of a uniform shuffle: a uniform
/// ORDERED sample without replacement. This takes the same sample by a sparse
/// partial Fisher–Yates over the window (`O(count)` draws instead of a shuffle
/// of the whole UTXO set), so the result is **distribution-equivalent** (not
/// bit-identical) to the literal port, selection order included.
///
/// Returns `None` when the window holds fewer than `count` members; the caller
/// must then run [`node_select_decoys_in_window`] with the SAME window.
/// Equivalence is pinned by a statistical unit test.
pub fn node_select_decoys_banded<R: Rng>(
    window_band: &[RouteCandidate],
    eligible_total: usize,
    count: usize,
    rng: &mut R,
) -> Option<Result<Vec<[u8; 32]>, RouteError>> {
    if eligible_total < count {
        return Some(Err(RouteError::InsufficientCandidates {
            required: count,
            available: eligible_total,
        }));
    }
    if window_band.len() < count {
        return None;
    }
    let picked = sparse_partial_fisher_yates(window_band.len(), count, |n| rng.random_range(0..n));
    Some(Ok(picked.into_iter().map(|i| window_band[i].key).collect()))
}

/// Simulation stand-in for the thin-window case (`band.len() < count`) on the
/// node route over [`ChainModel`], where [`node_select_decoys_in_window`] would
/// materialize, shuffle, and sort the entire out-of-window UTXO set per ring.
///
/// Exact same output distribution (selection order included) as
/// [`node_select_decoys_in_window`] over the full chain: phase 1 takes all
/// in-window candidates in uniformly shuffled order, and phase 2 walks outward
/// by distance `d = 0, 1, ...`, shuffling each equal-distance group uniformly
/// (what `eligible.shuffle(rng)` followed by a stable `sort_by_key` produces)
/// and taking `need` elements from the straddling group.
fn node_fill_nearest<R: Rng>(
    chain: &ChainModel,
    band: &[RouteCandidate],
    (min_age, max_age): (u64, u64),
    real_key: [u8; 32],
    real_age: u64,
    count: usize,
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let in_band = |a: u64| min_age <= max_age && a >= min_age && a <= max_age;
    let mut selected: Vec<[u8; 32]> = band.iter().map(|c| c.key).collect();
    selected.shuffle(rng);
    let mut d = 0u64;
    while selected.len() < count {
        if d > real_age && real_age.saturating_add(d) > chain.max_age() {
            return Err(RouteError::InsufficientCandidates {
                required: count,
                available: selected.len(),
            });
        }
        let mut group: Vec<[u8; 32]> = Vec::new();
        let below = (d <= real_age).then(|| real_age - d);
        let above = (d > 0).then(|| real_age + d);
        for age in below.into_iter().chain(above) {
            if age < MIN_DECOY_AGE_BLOCKS || age > chain.max_age() || in_band(age) {
                continue;
            }
            for j in 0..chain.outputs_per_block {
                let key = ChainModel::key(chain.id_at(age, j));
                if key != real_key {
                    group.push(key);
                }
            }
        }
        if !group.is_empty() {
            group.shuffle(rng);
            let need = count - selected.len();
            selected.extend(group.into_iter().take(need));
        }
        d += 1;
    }
    Ok(selected)
}

// ============================================================================
// Route `cli`: botho-wallet select_rpc_decoys_from_history
// ============================================================================

/// Port of `prepare_rpc_decoy_pool`: drop excluded keys, sort by target key,
/// de-duplicate. `window` must already be the canonical age window.
pub fn cli_prepare_rpc_decoy_pool(
    window: &[RouteCandidate],
    exclude_keys: &[[u8; 32]],
) -> Vec<[u8; 32]> {
    let mut pool: Vec<[u8; 32]> = window
        .iter()
        .filter(|c| !exclude_keys.contains(&c.key))
        .map(|c| c.key)
        .collect();
    pool.sort();
    pool.dedup();
    pool
}

/// Port of `sample_prepared_rpc_decoy_pool`: full Fisher–Yates shuffle, then
/// take the first `count`.
pub fn cli_sample_prepared_rpc_decoy_pool<R: Rng + ?Sized>(
    mut pool: Vec<[u8; 32]>,
    count: usize,
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    if pool.len() < count {
        return Err(RouteError::InsufficientCandidates {
            required: count,
            available: pool.len(),
        });
    }
    pool.shuffle(rng);
    pool.truncate(count);
    Ok(pool)
}

/// Port of `select_rpc_decoys_from_history` over an already-canonical
/// candidate set: refuse inputs younger than [`MIN_DECOY_AGE_BLOCKS`], draw the
/// random-offset age window (#1692), keep the candidates inside it, prepare,
/// then sample uniformly.
pub fn cli_select_rpc_decoys_for_input<R: Rng + ?Sized>(
    candidates: &[RouteCandidate],
    real_input_age: u64,
    exclude_keys: &[[u8; 32]],
    count: usize,
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return Err(RouteError::InputTooYoung);
    }
    let (min_age, max_age) = draw_age_similarity_window(real_input_age, rng);
    let window: Vec<RouteCandidate> = candidates
        .iter()
        .filter(|c| c.age_blocks >= min_age && c.age_blocks <= max_age)
        .copied()
        .collect();
    cli_sample_prepared_rpc_decoy_pool(
        cli_prepare_rpc_decoy_pool(&window, exclude_keys),
        count,
        rng,
    )
}

/// Fast path for the CLI route once the window is drawn: `window_band` is the
/// prepared (distinct, non-excluded) candidates inside it. The literal port
/// shuffles the key-sorted window and truncates to `count`, a uniform ordered
/// sample without replacement; this takes the same sample by a sparse partial
/// Fisher–Yates, so it is distribution-equivalent (not bit-identical) without
/// sorting the window per ring. Fails exactly when the literal port does
/// (fewer than `count` members).
pub fn cli_sample_window_fast<R: Rng + ?Sized>(
    window_band: &[RouteCandidate],
    count: usize,
    rng: &mut R,
) -> Result<Vec<[u8; 32]>, RouteError> {
    if window_band.len() < count {
        return Err(RouteError::InsufficientCandidates {
            required: count,
            available: window_band.len(),
        });
    }
    let picked = sparse_partial_fisher_yates(window_band.len(), count, |n| rng.random_range(0..n));
    Ok(picked.into_iter().map(|i| window_band[i].key).collect())
}

// ============================================================================
// Route `web`: wasm-signer decoys.ts selectDecoysForInput (#1735)
// ============================================================================

/// mulberry32, the seeded PRNG `ct-economics-selection.test.ts` substitutes
/// for `crypto.getRandomValues` when it records `web-selection.json`. Test
/// fixture only: production always uses the platform CSPRNG.
#[derive(Debug, Clone)]
pub struct Mulberry32(u32);

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// Next 32-bit output (identical to the TypeScript stub's per-element
    /// fill).
    pub fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        t ^ (t >> 14)
    }
}

/// Port of `randomIndex` (`decoys.ts`): uniform integer in `[0, n)` from a
/// u32 source by rejection sampling (no modulo bias). `n == 1` consumes
/// nothing. `n` must be in `[1, 2^32]`.
pub fn web_random_index<F: FnMut() -> u32>(n: usize, next_u32: &mut F) -> usize {
    let n = n as u64;
    assert!(
        (1..=1u64 << 32).contains(&n),
        "web_random_index: invalid bound {n}"
    );
    if n == 1 {
        return 0;
    }
    let range = 1u64 << 32;
    let limit = range - (range % n);
    loop {
        let v = next_u32() as u64;
        if v < limit {
            return (v % n) as usize;
        }
    }
}

/// Port of `randomInteger` (`decoys.ts`): `n <= 2^32` delegates to
/// [`web_random_index`]; larger bounds draw a 53-bit value from two u32 words
/// (`(w0 >> 11) × 2^32 + w1`, `getRandomValues` fills `w0` first) with
/// rejection below the largest multiple of `n`.
pub fn web_random_integer<F: FnMut() -> u32>(n: u64, next_u32: &mut F) -> u64 {
    assert!(
        (1..=(1u64 << 53) - 1).contains(&n),
        "web_random_integer: invalid bound {n}"
    );
    if n <= 1u64 << 32 {
        return web_random_index(n as usize, next_u32) as u64;
    }
    let range = 1u64 << 53;
    let limit = range - (range % n);
    loop {
        let w0 = next_u32() as u64;
        let w1 = next_u32() as u64;
        let v = (w0 >> 11) * (1u64 << 32) + w1;
        if v < limit {
            return v % n;
        }
    }
}

/// Port of `randomBigInt` (`decoys.ts`): `bound <= 2^32` delegates to
/// [`web_random_index`], `bound <= 2^53 - 1` delegates to
/// [`web_random_integer`], and larger bounds up to `2^64` draw a 64-bit value
/// from two u32 words (`(w0 << 32) | w1`) with rejection sampling.
fn web_random_u128<F: FnMut() -> u32>(bound: u128, next_u32: &mut F) -> u128 {
    assert!(
        (1..=(1u128 << 64)).contains(&bound),
        "web_random_u128: invalid bound {bound}"
    );
    if bound <= 1u128 << 32 {
        return web_random_index(bound as usize, next_u32) as u128;
    }
    if bound < (1u128 << 53) {
        return web_random_integer(bound as u64, next_u32) as u128;
    }
    let range = 1u128 << 64;
    let limit = range - (range % bound);
    loop {
        let w0 = next_u32() as u128;
        let w1 = next_u32() as u128;
        let v = (w0 << 32) | w1;
        if v < limit {
            return v % bound;
        }
    }
}

/// Port of `drawAgeSimilarityWindow` (`decoys.ts`, #1862): exact integer
/// rejection sampling over `u in [10_000·real, (10_000 + 2·spread)·real)` with
/// weight `∝ 1 / (2u + 1)`.
pub fn web_draw_window<F: FnMut() -> u32>(real_input_age: u64, next_u32: &mut F) -> (u64, u64) {
    if real_input_age < MIN_DECOY_AGE_BLOCKS {
        return (MIN_DECOY_AGE_BLOCKS, real_input_age);
    }
    let a = real_input_age as u128;
    let u_min = BPS_DENOM * a;
    let u_span = WINDOW_SPREAD_SUB_BLOCKS * a;
    let u_max = u_min + u_span - 1;
    let threshold = 2 * u_min + 1;
    loop {
        let offset = web_random_u128(u_span, next_u32);
        let u = u_max - offset;
        if web_random_u128(2 * u + 1, next_u32) < threshold {
            return age_similarity_window_sub(real_input_age, offset);
        }
    }
}

/// Port of the in-place `shuffle` (`decoys.ts`): Fisher–Yates from the end.
fn web_shuffle<T, F: FnMut() -> u32>(items: &mut [T], next_u32: &mut F) {
    for i in (1..items.len()).rev() {
        let j = web_random_index(i + 1, next_u32);
        items.swap(i, j);
    }
}

fn web_insufficient(count: usize, available: usize) -> RouteError {
    RouteError::InsufficientCandidates {
        required: count,
        available,
    }
}

/// Literal port of `selectDecoysForInput`
/// (`web/packages/wasm-signer/src/decoys.ts`).
///
/// `pool` must already exclude the transaction's real inputs (as `send.ts`
/// does). Drops candidates younger than [`MIN_DECOY_AGE_BLOCKS`]; draws the
/// random-offset window ([`web_draw_window`], #1692); phase 1 takes a uniform
/// sample without replacement from the window by partial Fisher–Yates over
/// the in-window candidates (in `pool` order); phase 2 fills a shortfall with
/// the nearest-aged out-of-window candidates (shuffle, then stable sort by
/// distance to the real age); finally the selection is shuffled. Every random
/// draw comes from `next_u32`, so a seeded source reproduces the TypeScript
/// output exactly. Returns keys in final ring order.
pub fn web_select_decoys_for_input<F: FnMut() -> u32>(
    pool: &[RouteCandidate],
    count: usize,
    real_input_age: u64,
    next_u32: &mut F,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let eligible: Vec<&RouteCandidate> = pool
        .iter()
        .filter(|c| c.age_blocks >= MIN_DECOY_AGE_BLOCKS)
        .collect();
    if eligible.len() < count {
        return Err(web_insufficient(count, eligible.len()));
    }
    let (min_age, max_age) = web_draw_window(real_input_age, next_u32);
    let (mut in_band, out_of_band): (Vec<&RouteCandidate>, Vec<&RouteCandidate>) = eligible
        .into_iter()
        .partition(|c| min_age <= max_age && c.age_blocks >= min_age && c.age_blocks <= max_age);

    let mut selected: Vec<&RouteCandidate> = Vec::with_capacity(count);
    let take = count.min(in_band.len());
    for i in 0..take {
        let j = i + web_random_index(in_band.len() - i, next_u32);
        in_band.swap(i, j);
        selected.push(in_band[i]);
    }

    if selected.len() < count {
        let mut leftovers = out_of_band;
        web_shuffle(&mut leftovers, next_u32);
        // `Array.prototype.sort` is stable, as is `sort_by_key`.
        leftovers.sort_by_key(|c| c.age_blocks.abs_diff(real_input_age));
        let need = count - selected.len();
        selected.extend(leftovers.into_iter().take(need));
    }

    web_shuffle(&mut selected, next_u32);
    Ok(selected.into_iter().map(|c| c.key).collect())
}

/// Fast path of [`web_select_decoys_for_input`] for the simulation, AFTER the
/// window has been drawn ([`web_draw_window`]) from the same `next_u32`
/// stream, when the window alone can fill the ring.
///
/// `band` is exactly the in-window eligible candidates in pool order (the real
/// input excluded). Returns `None` when `band.len() < count` (phase 2 would
/// run; see [`web_fill_nearest`], with the same window). Otherwise the result
/// — including every RNG draw — is bit-identical to the literal port over any
/// pool whose in-window subsequence is `band`: phase 1's partial Fisher–Yates
/// is replayed with a sparse swap map instead of copying the band.
pub fn web_select_decoys_banded<F: FnMut() -> u32>(
    band: &[RouteCandidate],
    count: usize,
    next_u32: &mut F,
) -> Option<Vec<[u8; 32]>> {
    if band.len() < count {
        return None;
    }
    let mut selected: Vec<[u8; 32]> =
        sparse_partial_fisher_yates(band.len(), count, |n| web_random_index(n, next_u32))
            .into_iter()
            .map(|i| band[i].key)
            .collect();
    web_shuffle(&mut selected, next_u32);
    Some(selected)
}

/// Simulation stand-in for the thin-window case (`band.len() < count`) on the
/// chain model, where the literal port would shuffle the entire out-of-window
/// UTXO set per ring. `window` is the already-drawn window and `band` its
/// members.
///
/// Same distribution, different RNG stream: phase 1 takes the whole band (in
/// uniformly random order, as partial Fisher–Yates does); phase 2 takes the
/// out-of-band eligible outputs in increasing age distance, and from the
/// distance group that straddles the remaining slots a uniform subset — what
/// "shuffle, then stable sort by distance, take the first k" yields; the ring
/// is then shuffled. Not bit-identical to the literal port (the parity test
/// pins the literal port; a unit test checks this agrees with it on the
/// selected distance multiset).
fn web_fill_nearest<F: FnMut() -> u32>(
    chain: &ChainModel,
    band: &[RouteCandidate],
    (min_age, max_age): (u64, u64),
    real_key: [u8; 32],
    real_age: u64,
    count: usize,
    next_u32: &mut F,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let in_band = |a: u64| min_age <= max_age && a >= min_age && a <= max_age;
    let mut selected: Vec<[u8; 32]> = band.iter().map(|c| c.key).collect();
    let mut d = 0u64;
    while selected.len() < count {
        let mut group: Vec<[u8; 32]> = Vec::new();
        let below = (d <= real_age).then(|| real_age - d);
        let above = (d > 0).then(|| real_age + d);
        for age in below.into_iter().chain(above) {
            if age < MIN_DECOY_AGE_BLOCKS || age > chain.max_age() || in_band(age) {
                continue;
            }
            for j in 0..chain.outputs_per_block {
                let key = ChainModel::key(chain.id_at(age, j));
                if key != real_key {
                    group.push(key);
                }
            }
        }
        let need = count - selected.len();
        if group.len() <= need {
            selected.extend(group);
        } else {
            web_shuffle(&mut group, next_u32);
            selected.extend(group.into_iter().take(need));
        }
        d += 1;
    }
    web_shuffle(&mut selected, next_u32);
    Ok(selected)
}

// ============================================================================
// Route `web-pre-1735`: the chain-ordered send.ts window (historical)
// ============================================================================

/// Port of the `buildSendTransaction` decoy window that
/// `web/packages/wasm-signer/src/send.ts` used before #1735 replaced it with
/// [`web_select_decoys_for_input`]. Historical: no production code runs this
/// any more; it backs the `web-pre-1735` comparison route.
///
/// `chain_ordered` is the `chain_getOutputs(0, height)` result in chain order
/// (ascending height). The route keeps the first occurrence of each target
/// key, drops the transaction's real inputs and the all-zero placeholder, and
/// gives input `i` the decoys `pool[(i * count + j) % pool.len()]` — no age
/// band, no confirmation floor, no randomness.
///
/// Passing only a prefix of the chain is equivalent whenever the prefix still
/// holds more than `(input_index + 1) * count` usable rows (the modulo never
/// wraps); the simulation relies on that to avoid materialising the chain.
pub fn web_chain_order_decoys(
    chain_ordered: &[RouteCandidate],
    input_keys: &[[u8; 32]],
    input_index: usize,
    count: usize,
) -> Result<Vec<[u8; 32]>, RouteError> {
    let mut seen = HashSet::new();
    let pool: Vec<[u8; 32]> = chain_ordered
        .iter()
        .filter(|c| seen.insert(c.key))
        .filter(|c| !input_keys.contains(&c.key) && c.key != [0u8; 32])
        .map(|c| c.key)
        .collect();
    if pool.len() < count {
        return Err(RouteError::InsufficientCandidates {
            required: count,
            available: pool.len(),
        });
    }
    Ok((0..count)
        .map(|j| pool[(input_index * count + j) % pool.len()])
        .collect())
}

// ============================================================================
// Chain model
// ============================================================================

/// An explicit UTXO set: `outputs_per_block` outputs at every height
/// `1..=tip_height` (genesis creates no outputs). Output `id` lives at height
/// `id / outputs_per_block + 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainModel {
    pub tip_height: u64,
    pub outputs_per_block: u64,
}

impl Default for ChainModel {
    fn default() -> Self {
        Self {
            tip_height: 1_200_000,
            outputs_per_block: 1,
        }
    }
}

impl ChainModel {
    /// Oldest age present in the set.
    pub fn max_age(&self) -> u64 {
        self.tip_height.saturating_sub(1)
    }

    /// Target key for output `id` (never all-zero).
    pub fn key(id: u64) -> [u8; 32] {
        let mut k = [0u8; 32];
        k[..8].copy_from_slice(&(id + 1).to_le_bytes());
        k
    }

    /// Inverse of [`Self::key`].
    pub fn id_of(key: &[u8; 32]) -> u64 {
        u64::from_le_bytes(key[..8].try_into().expect("8 bytes")) - 1
    }

    /// Age of output `id`.
    pub fn age_of(&self, id: u64) -> u64 {
        self.tip_height - (id / self.outputs_per_block + 1)
    }

    /// Output id of the `j`-th output created `age` blocks ago.
    pub fn id_at(&self, age: u64, j: u64) -> u64 {
        (self.tip_height - age - 1) * self.outputs_per_block + j
    }

    fn candidate(&self, id: u64) -> RouteCandidate {
        RouteCandidate {
            key: Self::key(id),
            age_blocks: self.age_of(id),
        }
    }

    /// Every output with `lo <= age <= hi`, ascending age.
    pub fn candidates_by_age(&self, lo: u64, hi: u64) -> Vec<RouteCandidate> {
        let hi = hi.min(self.max_age());
        if lo > hi {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(((hi - lo + 1) * self.outputs_per_block) as usize);
        for age in lo..=hi {
            for j in 0..self.outputs_per_block {
                out.push(self.candidate(self.id_at(age, j)));
            }
        }
        out
    }

    /// The first `n` outputs in chain (RPC) order, oldest first.
    pub fn chain_order_prefix(&self, n: usize) -> Vec<RouteCandidate> {
        let total = self.tip_height * self.outputs_per_block;
        (0..(n as u64).min(total))
            .map(|id| self.candidate(id))
            .collect()
    }

    /// Number of outputs at least [`MIN_DECOY_AGE_BLOCKS`] deep.
    pub fn eligible_count(&self) -> usize {
        (self.tip_height.saturating_sub(MIN_DECOY_AGE_BLOCKS) * self.outputs_per_block) as usize
    }
}

// ============================================================================
// Route simulation
// ============================================================================

/// A production ring producer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecoyRoute {
    Node,
    Cli,
    /// `decoys.ts` `selectDecoysForInput` (#1735) — what web/Snap/claim links
    /// run today.
    Web,
    /// The chain-ordered window `send.ts` used before #1735. Historical
    /// comparison only; not part of [`DecoyRoute::PRODUCTION`].
    WebPre1735,
}

impl DecoyRoute {
    /// Every production route (what ring producers on `main` run today).
    pub const PRODUCTION: [DecoyRoute; 3] = [DecoyRoute::Node, DecoyRoute::Cli, DecoyRoute::Web];

    /// Short name used on the command line and in reports.
    pub fn name(&self) -> &'static str {
        match self {
            DecoyRoute::Node => "node",
            DecoyRoute::Cli => "cli",
            DecoyRoute::Web => "web",
            DecoyRoute::WebPre1735 => "web-pre-1735",
        }
    }

    /// The production code this route ports.
    pub fn producer(&self) -> &'static str {
        match self {
            DecoyRoute::Node => {
                "GammaDecoySelector::select_decoys_for_input (botho/src/decoy_selection.rs) — \
                 node ledger/wallet and detached signer"
            }
            DecoyRoute::Cli => {
                "select_rpc_decoys_from_history -> select_rpc_decoy_pool \
                 (botho-wallet/src/ring_builder.rs) — thin CLI wallet"
            }
            DecoyRoute::Web => {
                "selectDecoysForInput (web/packages/wasm-signer/src/decoys.ts, #1735) — \
                 web wallet, Snap, claim links"
            }
            DecoyRoute::WebPre1735 => {
                "HISTORICAL chain-ordered decoyPool[(i*19+j) % len] window that \
                 web/packages/wasm-signer/src/send.ts used before #1735 — no longer run"
            }
        }
    }

    /// Whether this producer publishes the real input's (decayed) cluster tags
    /// on its outputs. The native wallets do; the wasm signer emits empty tags.
    pub fn publishes_inherited_tags(&self) -> bool {
        matches!(self, DecoyRoute::Node | DecoyRoute::Cli)
    }
}

/// How the real input's age is chosen for a report row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RealAgeSpec {
    /// Every ring spends an output exactly this many blocks old.
    Fixed(u64),
    /// Real ages drawn from the node's gamma spend model (k = 19.28,
    /// θ = 1.61 days at 17,280 blocks/day; mean ≈ 536k blocks ≈ 31 days).
    GammaSpend,
}

impl RealAgeSpec {
    /// Report label.
    pub fn label(&self) -> String {
        match self {
            RealAgeSpec::Fixed(a) => a.to_string(),
            RealAgeSpec::GammaSpend => "gamma-spend".to_string(),
        }
    }

    /// Parse `"gamma"` / `"gamma-spend"` or a block count.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        match s {
            "gamma" | "gamma-spend" => Ok(RealAgeSpec::GammaSpend),
            _ => s
                .replace('_', "")
                .parse::<u64>()
                .map(RealAgeSpec::Fixed)
                .map_err(|e| format!("invalid real age {s:?}: {e}")),
        }
    }
}

/// Configuration for the production-route simulation.
#[derive(Debug, Clone)]
pub struct RouteSimConfig {
    /// Evaluation rings per `(route, real age)` row. The same number of
    /// independent training rings is drawn for the `Age-Rank` adversary.
    pub rings: usize,
    /// The UTXO set.
    pub chain: ChainModel,
    /// Cluster-tag profile mix (only the type fractions, `num_clusters` and
    /// `decay_rate` are used).
    pub pool: PoolConfig,
    /// Master seed; every row is reproducible from it.
    pub seed: u64,
    /// Fraction of outputs carrying EMPTY cluster tags (background value,
    /// e.g. settlement outputs or web-signer outputs). Empty-tagged ring
    /// members are indistinguishable to the cluster adversary, so this is the
    /// main knob on the cluster-fingerprint rate. The legacy type mix alone
    /// tags every output.
    pub background_fraction: f64,
}

impl Default for RouteSimConfig {
    fn default() -> Self {
        Self {
            rings: 10_000,
            chain: ChainModel::default(),
            pool: PoolConfig::default(),
            seed: 1700,
            background_fraction: 0.0,
        }
    }
}

/// Adversaries reported, in column order.
pub const ROUTE_ADVERSARIES: [&str; 7] = [
    "Naive",
    "Age-Heuristic",
    "Age-Rank",
    "Band-Center",
    "Window-Likelihood",
    "Cluster-Fingerprint",
    "Combined",
];

/// Result of one `(route, real age)` row.
#[derive(Debug, Clone)]
pub struct RouteRowResult {
    pub route: DecoyRoute,
    pub real_age: RealAgeSpec,
    /// Evaluation rings successfully built.
    pub rings: usize,
    /// Evaluation rings the picker refused (insufficient decoys / too young).
    pub failures: usize,
    /// Real input's age-rank histogram over evaluation rings; index 0 = rank 1
    /// (youngest). Equal ages split their mass evenly across the tied ranks.
    pub rank_histogram: [f64; RING_SIZE],
    /// χ² of `rank_histogram` against uniform (19 degrees of freedom).
    pub chi_squared: f64,
    /// The rank (1-based) the `Age-Rank` adversary guesses, learned from the
    /// training rings.
    pub age_rank_guess: usize,
    /// Argmax identification rate per adversary, in [`ROUTE_ADVERSARIES`]
    /// order.
    pub id_rates: [f64; 7],
}

impl RouteRowResult {
    /// Fraction of rings where the real input is the strictly youngest member.
    pub fn youngest_rate(&self) -> f64 {
        self.rank_fraction(1)
    }

    /// Fraction of rings where the real input is the strictly oldest member.
    pub fn oldest_rate(&self) -> f64 {
        self.rank_fraction(RING_SIZE)
    }

    /// Fraction of rings where the real input has age rank `rank` (1-based).
    pub fn rank_fraction(&self, rank: usize) -> f64 {
        if self.rings == 0 {
            return 0.0;
        }
        self.rank_histogram[rank - 1] / self.rings as f64
    }

    /// Identification rate for a named adversary.
    pub fn id_rate(&self, adversary: &str) -> Option<f64> {
        ROUTE_ADVERSARIES
            .iter()
            .position(|a| *a == adversary)
            .map(|i| self.id_rates[i])
    }
}

fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn row_seed(seed: u64, route: DecoyRoute, spec: RealAgeSpec, phase: u64) -> u64 {
    let route_tag = route as u64 + 1;
    let spec_tag = match spec {
        RealAgeSpec::Fixed(a) => a.wrapping_add(17),
        RealAgeSpec::GammaSpend => u64::MAX,
    };
    splitmix64(seed ^ splitmix64(route_tag ^ splitmix64(spec_tag ^ splitmix64(phase))))
}

/// Per-row context: the real input and, for a fixed real age, the age-sorted
/// candidates of its window envelope (cached once per row; every ring's
/// random-offset window is a slice of it).
struct RowContext {
    real_id: u64,
    envelope: Option<Vec<RouteCandidate>>,
}

impl RowContext {
    /// `cache_envelope`: materialise the envelope once (fixed-age rows). A
    /// gamma-spend row builds a fresh context per ring and only materialises
    /// the drawn window.
    fn new(chain: &ChainModel, real_age: u64, j: u64, cache_envelope: bool) -> Self {
        let real_id = chain.id_at(real_age, j);
        let envelope = cache_envelope.then(|| {
            let real_key = ChainModel::key(real_id);
            let (lo, hi) = age_similarity_envelope(real_age);
            chain
                .candidates_by_age(lo, hi)
                .into_iter()
                .filter(|c| c.key != real_key)
                .collect()
        });
        Self { real_id, envelope }
    }

    /// The window's members (age-sorted, real input excluded).
    fn window_band<'a>(
        &'a self,
        chain: &ChainModel,
        window: (u64, u64),
    ) -> std::borrow::Cow<'a, [RouteCandidate]> {
        match &self.envelope {
            Some(envelope) => std::borrow::Cow::Borrowed(window_slice(envelope, window)),
            None => {
                if window.0 > window.1 {
                    return std::borrow::Cow::Owned(Vec::new());
                }
                let real_key = ChainModel::key(self.real_id);
                std::borrow::Cow::Owned(
                    chain
                        .candidates_by_age(window.0, window.1)
                        .into_iter()
                        .filter(|c| c.key != real_key)
                        .collect(),
                )
            }
        }
    }
}

/// Build one ring on `route` for `ctx`'s real input; returns decoy ids.
///
/// Every production route draws its random-offset window (#1692) from the
/// ring's RNG, then samples inside it with a fast path that is
/// distribution-equivalent to (node, CLI) or bit-identical with (web) the
/// literal port.
fn build_ring<R: Rng>(
    chain: &ChainModel,
    route: DecoyRoute,
    ctx: &RowContext,
    rng: &mut R,
) -> Result<Vec<u64>, RouteError> {
    let real_key = ChainModel::key(ctx.real_id);
    let real_age = chain.age_of(ctx.real_id);
    let real_eligible = usize::from(real_age >= MIN_DECOY_AGE_BLOCKS);
    let eligible_total = chain.eligible_count() - real_eligible;
    let keys = match route {
        DecoyRoute::Node => {
            if eligible_total < DECOY_COUNT {
                return Err(RouteError::InsufficientCandidates {
                    required: DECOY_COUNT,
                    available: eligible_total,
                });
            }
            let window = draw_age_similarity_window(real_age, rng);
            let band = ctx.window_band(chain, window);
            match node_select_decoys_banded(&band, eligible_total, DECOY_COUNT, rng) {
                Some(result) => result?,
                None => {
                    node_fill_nearest(chain, &band, window, real_key, real_age, DECOY_COUNT, rng)?
                }
            }
        }
        DecoyRoute::Cli => {
            if real_age < MIN_DECOY_AGE_BLOCKS {
                return Err(RouteError::InputTooYoung);
            }
            let window = draw_age_similarity_window(real_age, rng);
            let band = ctx.window_band(chain, window);
            cli_sample_window_fast(&band, DECOY_COUNT, rng)?
        }
        DecoyRoute::Web => {
            if eligible_total < DECOY_COUNT {
                return Err(web_insufficient(DECOY_COUNT, eligible_total));
            }
            let mut next_u32 = || rng.next_u32();
            let window = web_draw_window(real_age, &mut next_u32);
            let band = ctx.window_band(chain, window);
            match web_select_decoys_banded(&band, DECOY_COUNT, &mut next_u32) {
                Some(keys) => keys,
                None => web_fill_nearest(
                    chain,
                    &band,
                    window,
                    real_key,
                    real_age,
                    DECOY_COUNT,
                    &mut next_u32,
                )?,
            }
        }
        DecoyRoute::WebPre1735 => {
            let prefix = chain.chain_order_prefix(DECOY_COUNT + 2);
            web_chain_order_decoys(&prefix, &[real_key], 0, DECOY_COUNT)?
        }
    };
    Ok(keys.iter().map(ChainModel::id_of).collect())
}

/// Argmax identification: probability that the adversary's top-scored member
/// (ties split uniformly) is index 0, the real input.
fn argmax_share(probs: &[f64]) -> f64 {
    let max = probs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let tol = max.abs() * 1e-12;
    let ties = probs.iter().filter(|&&p| p >= max - tol).count();
    if probs[0] >= max - tol {
        1.0 / ties as f64
    } else {
        0.0
    }
}

/// `Band-Center` adversary: before #1692 every picker centred its ±10% age
/// band on the real input's age, so the midrange of the ring's ages estimated
/// the real age (#1755). Score each member by closeness to that midrange (the
/// closest member is the argmax). Uses only public ring ages. Against the
/// random-offset window the midrange estimates the window's centre, not the
/// real age.
fn band_center_scores(ring: &[SimulatedOutput]) -> Vec<f64> {
    let min = ring.iter().map(|o| o.age_blocks).min().unwrap_or(0) as f64;
    let max = ring.iter().map(|o| o.age_blocks).max().unwrap_or(0) as f64;
    let mid = (min + max) / 2.0;
    ring.iter()
        .map(|o| -(o.age_blocks as f64 - mid).abs())
        .collect()
}

fn log_gamma_spend_prior(age_blocks: u64) -> f64 {
    let age = (age_blocks as f64).clamp(1.0, super::privacy::MAX_AGE_BLOCKS as f64);
    let k = NODE_GAMMA_SHAPE;
    let theta = NODE_GAMMA_SCALE_DAYS * NODE_BLOCKS_PER_DAY;
    (k - 1.0) * age.ln() - age / theta
}

/// Exact normalizing constant `Z(a) = Σ_{u = DEN·a}^{NUM·a - 1} 2 / (2u + 1)`
/// of [`draw_age_similarity_window`] via the 3-term Euler–Maclaurin midpoint
/// expansion (`< 1e-16` error for every `a >= MIN_DECOY_AGE_BLOCKS`).
fn geometric_window_norm(real_age: u64) -> f64 {
    let a = (BPS_DENOM * real_age as u128) as f64;
    let b = (WINDOW_RATIO_NUM * real_age as u128) as f64;
    let ratio_ln = (WINDOW_RATIO_NUM as f64 / BPS_DENOM as f64).ln();
    let inv_a2 = 1.0 / (a * a);
    let inv_b2 = 1.0 / (b * b);
    ratio_ln + (inv_b2 - inv_a2) / 24.0 - 7.0 * (inv_b2 * inv_b2 - inv_a2 * inv_a2) / 960.0
}

fn log_probs_to_weights(logs: &[f64]) -> Vec<f64> {
    let max_log = logs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !max_log.is_finite() {
        return vec![1.0 / logs.len() as f64; logs.len()];
    }
    logs.iter().map(|&l| (l - max_log).exp()).collect()
}

/// `Window-Likelihood` adversary (#1862): Bayes-optimal picker-aware posterior
/// `L(a) ∝ prior(a) × P_window(ring_ages | real = a)` under the production
/// fixed log-width (geometric) window.
///
/// For any ring whose `[a_min, a_max]` fits inside at least one
/// `DECOY_COUNT`-full geometric window, the valid sub-block range `u ∈
/// [DEN·a_max, NUM·a_min − 1]` and per-window decoy combinatorial density `1 /
/// C(n_window(u), 19)` are identical across all hypotheses `a ∈ ring`, leaving
/// only `prior(a) / Z(a)`. When no single phase-1 geometric window covers the
/// ring (e.g. nearest-age fallback on a thin young window, or `web-pre-1735`),
/// falls back to the spend-age prior `prior(a)`.
pub fn window_likelihood_scores(chain: &ChainModel, ring: &[SimulatedOutput]) -> Vec<f64> {
    let a_min = ring.iter().map(|o| o.age_blocks).min().unwrap_or(0);
    let a_max = ring.iter().map(|o| o.age_blocks).max().unwrap_or(0);
    let max_chain_age = chain.max_age();
    let window_cands = |u: u128| -> u64 {
        let lo = ((u / WINDOW_RATIO_NUM) + 1).max(MIN_DECOY_AGE_BLOCKS as u128) as u64;
        let hi = ((u / BPS_DENOM) as u64).min(max_chain_age);
        if lo > hi {
            0
        } else {
            ((hi - lo + 1) * chain.outputs_per_block).saturating_sub(1)
        }
    };
    let phase1_feasible = a_min >= MIN_DECOY_AGE_BLOCKS && a_max <= max_chain_age && {
        let u_lo = BPS_DENOM * (a_max as u128);
        let u_hi = (WINDOW_RATIO_NUM * (a_min as u128)).saturating_sub(1);
        if u_lo > u_hi {
            false
        } else {
            let u_top_mult = (u_hi / BPS_DENOM) * BPS_DENOM;
            window_cands(u_hi) >= DECOY_COUNT as u64
                || window_cands(u_lo) >= DECOY_COUNT as u64
                || (u_top_mult >= u_lo && window_cands(u_top_mult) >= DECOY_COUNT as u64)
        }
    };
    let logs: Vec<f64> = ring
        .iter()
        .map(|o| {
            let lp = log_gamma_spend_prior(o.age_blocks);
            if phase1_feasible && o.age_blocks >= MIN_DECOY_AGE_BLOCKS {
                lp - geometric_window_norm(o.age_blocks).ln()
            } else {
                lp
            }
        })
        .collect();
    log_probs_to_weights(&logs)
}

fn ln_factorial(n: u64) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    if n <= 64 {
        return (2..=n).map(|x| (x as f64).ln()).sum();
    }
    // Stirling + Bernoulli B2, B4 terms (< 1e-13 for n > 64).
    let x = n as f64;
    0.5 * (2.0 * std::f64::consts::PI * x).ln() + x * (x.ln() - 1.0) + 1.0 / (12.0 * x)
        - 1.0 / (360.0 * x * x * x)
}

fn log_binom(n: u64, k: u64) -> f64 {
    if k > n {
        return f64::NEG_INFINITY;
    }
    ln_factorial(n) - ln_factorial(k) - ln_factorial(n - k)
}

/// Exact Bayes-optimal picker-aware posterior for the pre-#1862 (#1809) linear
/// random-offset window `W(a) = 2 × floor(a × spread / 10_000)`:
///
/// `L(a) ∝ prior(a) × Σ_{s ∈ valid(a)} 1 / ((W(a) + 1) × C(n_window(s, s +
/// W(a)), 19))`
///
/// When `use_gamma_prior` is `true`, `prior(a)` is the node's gamma spend pdf;
/// when `false`, `prior(a) ∝ 1 / a` (scale-invariant log-uniform prior). Kept
/// so unit tests can pin the ~8.5% leak on #1809 linear-window rings and verify
/// it disappears on the fixed log-width geometric replacement (#1862).
pub fn linear_1809_window_likelihood_scores(
    chain: &ChainModel,
    ring_ages: &[u64],
    use_gamma_prior: bool,
) -> Vec<f64> {
    let a_min = ring_ages.iter().copied().min().unwrap_or(0);
    let a_max = ring_ages.iter().copied().max().unwrap_or(0);
    let max_chain_age = chain.max_age();
    let prior_log = |a: u64| -> f64 {
        if use_gamma_prior {
            log_gamma_spend_prior(a)
        } else {
            -(a.max(1) as f64).ln()
        }
    };
    if a_min < MIN_DECOY_AGE_BLOCKS || a_max > max_chain_age {
        let logs: Vec<f64> = ring_ages.iter().map(|&a| prior_log(a)).collect();
        return log_probs_to_weights(&logs);
    }
    let logs: Vec<f64> = ring_ages
        .iter()
        .map(|&a| {
            if a < MIN_DECOY_AGE_BLOCKS {
                return f64::NEG_INFINITY;
            }
            let w = 2 * ((a as u128 * AGE_SIMILARITY_SPREAD_BPS as u128 / 10_000) as u64);
            let s_min = (a as i128 - w as i128).max(a_max as i128 - w as i128);
            let s_max = (a as i128).min(a_min as i128);
            if s_min > s_max {
                return f64::NEG_INFINITY;
            }
            let lp = prior_log(a);
            let log_w1 = ((w + 1) as f64).ln();
            if s_min >= MIN_DECOY_AGE_BLOCKS as i128 && (s_max as u64) + w <= max_chain_age {
                let n_win = ((w + 1) * chain.outputs_per_block).saturating_sub(1);
                if n_win < DECOY_COUNT as u64 {
                    return f64::NEG_INFINITY;
                }
                let count_s = (s_max - s_min + 1) as f64;
                lp + count_s.ln() - log_w1 - log_binom(n_win, DECOY_COUNT as u64)
            } else {
                let mut terms = Vec::with_capacity((s_max - s_min + 1) as usize);
                for s in s_min..=s_max {
                    let lo = s.max(MIN_DECOY_AGE_BLOCKS as i128) as u64;
                    let hi = ((s + w as i128) as u64).min(max_chain_age);
                    if lo <= hi {
                        let n_win = ((hi - lo + 1) * chain.outputs_per_block).saturating_sub(1);
                        if n_win >= DECOY_COUNT as u64 {
                            terms.push(-log_binom(n_win, DECOY_COUNT as u64));
                        }
                    }
                }
                if terms.is_empty() {
                    f64::NEG_INFINITY
                } else {
                    let m = terms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let sum_exp: f64 = terms.iter().map(|&t| (t - m).exp()).sum();
                    lp + m + sum_exp.ln() - log_w1
                }
            }
        })
        .collect();
    if logs.iter().all(|l| !l.is_finite()) {
        let fallback: Vec<f64> = ring_ages.iter().map(|&a| prior_log(a)).collect();
        return log_probs_to_weights(&fallback);
    }
    log_probs_to_weights(&logs)
}

/// Add the real input's (fractional, tie-split) age rank to `hist`.
fn add_rank(hist: &mut [f64; RING_SIZE], real_age: u64, decoy_ages: &[u64]) {
    let younger = decoy_ages.iter().filter(|&&a| a < real_age).count();
    let equal = decoy_ages.iter().filter(|&&a| a == real_age).count();
    let share = 1.0 / (equal + 1) as f64;
    for slot in &mut hist[younger..=younger + equal] {
        *slot += share;
    }
}

fn chi_squared(hist: &[f64; RING_SIZE], n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let expected = n as f64 / RING_SIZE as f64;
    hist.iter()
        .map(|&o| (o - expected).powi(2) / expected)
        .sum()
}

struct RingScore {
    hist: [f64; RING_SIZE],
    id: [f64; 7],
}

/// Simulate `n` rings and accumulate rank histogram plus per-adversary argmax
/// shares (the `Age-Rank` slot is filled by the caller from the histogram).
fn simulate_rings(
    config: &RouteSimConfig,
    route: DecoyRoute,
    spec: RealAgeSpec,
    n: usize,
    rng: &mut ChaCha8Rng,
) -> (RingScore, usize, usize) {
    let chain = &config.chain;
    let tags = OutputPoolGenerator::new(config.pool.clone());
    let gamma = node_gamma().expect("valid gamma");
    let fixed_ctx = match spec {
        RealAgeSpec::Fixed(a) => Some(RowContext::new(chain, a.min(chain.max_age()), 0, true)),
        RealAgeSpec::GammaSpend => None,
    };
    let output_with = |r: &mut ChaCha8Rng, id: u64| -> SimulatedOutput {
        let background = r.random::<f64>() < config.background_fraction;
        let mut output = tags.output_with_age(r, id, chain.age_of(id));
        if background {
            output.cluster_tags.clear();
        }
        output
    };
    // Decoys are fixed chain outputs: their tags are a deterministic function
    // of the output id.
    let output_for = |id: u64| -> SimulatedOutput {
        let mut r = ChaCha8Rng::seed_from_u64(splitmix64(config.seed ^ splitmix64(id)));
        output_with(&mut r, id)
    };
    let age_adv = AgeAdversary::default();
    let cluster_adv = ClusterAdversary::default();
    let combined_adv = CombinedAdversary::default();
    let empty_tags: HashMap<u64, u32> = HashMap::new();

    let mut score = RingScore {
        hist: [0.0; RING_SIZE],
        id: [0.0; 7],
    };
    let mut ok = 0usize;
    let mut failures = 0usize;

    for _ in 0..n {
        let gamma_ctx;
        let ctx = match &fixed_ctx {
            Some(ctx) => ctx,
            None => {
                let age = (gamma.sample(rng) as u64).clamp(MIN_DECOY_AGE_BLOCKS, chain.max_age());
                let j = rng.random_range(0..chain.outputs_per_block);
                gamma_ctx = RowContext::new(chain, age, j, false);
                &gamma_ctx
            }
        };
        let decoys = match build_ring(chain, route, ctx, rng) {
            Ok(d) => d,
            Err(_) => {
                failures += 1;
                continue;
            }
        };
        ok += 1;

        // The spender is a fresh draw each ring (a fixed-age row would
        // otherwise spend the same output, with the same tags, every time).
        let mut ring = Vec::with_capacity(RING_SIZE);
        ring.push(output_with(rng, ctx.real_id));
        ring.extend(decoys.iter().map(|&id| output_for(id)));

        let decoy_ages: Vec<u64> = ring[1..].iter().map(|o| o.age_blocks).collect();
        add_rank(&mut score.hist, ring[0].age_blocks, &decoy_ages);

        let output_tags = if route.publishes_inherited_tags() {
            inherited_output_tags(&ring[0])
        } else {
            empty_tags.clone()
        };
        score.id[0] += argmax_share(&NaiveAdversary.analyze(&ring, &output_tags));
        score.id[1] += argmax_share(&age_adv.analyze(&ring, &output_tags));
        score.id[3] += argmax_share(&band_center_scores(&ring));
        score.id[4] += argmax_share(&window_likelihood_scores(chain, &ring));
        score.id[5] += argmax_share(&cluster_adv.analyze(&ring, &output_tags));
        score.id[6] += argmax_share(&combined_adv.analyze(&ring, &output_tags));
    }
    (score, ok, failures)
}

/// Run one `(route, real age)` row: training rings for the `Age-Rank`
/// adversary, then evaluation rings.
pub fn run_route_row(
    config: &RouteSimConfig,
    route: DecoyRoute,
    spec: RealAgeSpec,
) -> RouteRowResult {
    let mut train_rng = ChaCha8Rng::seed_from_u64(row_seed(config.seed, route, spec, 0));
    let (train, _, _) = simulate_rings(config, route, spec, config.rings, &mut train_rng);
    let guess_idx =
        train.hist.iter().enumerate().fold(
            0usize,
            |best, (i, &v)| if v > train.hist[best] { i } else { best },
        );

    let mut eval_rng = ChaCha8Rng::seed_from_u64(row_seed(config.seed, route, spec, 1));
    let (eval, rings, failures) = simulate_rings(config, route, spec, config.rings, &mut eval_rng);

    let mut id_rates = [0.0; 7];
    if rings > 0 {
        for (i, rate) in id_rates.iter_mut().enumerate() {
            *rate = eval.id[i] / rings as f64;
        }
        id_rates[2] = eval.hist[guess_idx] / rings as f64;
    }

    RouteRowResult {
        route,
        real_age: spec,
        rings,
        failures,
        rank_histogram: eval.hist,
        chi_squared: chi_squared(&eval.hist, rings),
        age_rank_guess: guess_idx + 1,
        id_rates,
    }
}

/// Ages of one ring built by a production route: the real input's age and its
/// decoys' ages, in blocks (#1801 redesign study).
#[derive(Debug, Clone)]
pub struct RouteRingAges {
    pub real_age: u64,
    pub decoy_ages: Vec<u64>,
}

/// Build `n` rings on `route` for real inputs of `spec` with the same pickers
/// and real-age draws as [`run_route_row`], and return only their ages.
/// Rings the picker refuses are skipped. Deterministic in `seed` (an
/// independent stream from the report's training and evaluation rings).
pub fn sample_route_ring_ages(
    chain: &ChainModel,
    route: DecoyRoute,
    spec: RealAgeSpec,
    n: usize,
    seed: u64,
) -> Vec<RouteRingAges> {
    let mut rng = ChaCha8Rng::seed_from_u64(row_seed(seed, route, spec, 2));
    let gamma = node_gamma().expect("valid gamma");
    let fixed_ctx = match spec {
        RealAgeSpec::Fixed(a) => Some(RowContext::new(chain, a.min(chain.max_age()), 0, true)),
        RealAgeSpec::GammaSpend => None,
    };
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let gamma_ctx;
        let ctx = match &fixed_ctx {
            Some(ctx) => ctx,
            None => {
                let age =
                    (gamma.sample(&mut rng) as u64).clamp(MIN_DECOY_AGE_BLOCKS, chain.max_age());
                let j = rng.random_range(0..chain.outputs_per_block);
                gamma_ctx = RowContext::new(chain, age, j, false);
                &gamma_ctx
            }
        };
        if let Ok(decoys) = build_ring(chain, route, ctx, &mut rng) {
            out.push(RouteRingAges {
                real_age: chain.age_of(ctx.real_id),
                decoy_ages: decoys.iter().map(|&id| chain.age_of(id)).collect(),
            });
        }
    }
    out
}

/// Run every `(route, real age)` row sequentially. The CLI parallelises over
/// rows itself; every row is independently seeded, so the order of execution
/// does not change the results.
pub fn run_route_simulation(
    config: &RouteSimConfig,
    routes: &[DecoyRoute],
    real_ages: &[RealAgeSpec],
) -> Vec<RouteRowResult> {
    routes
        .iter()
        .flat_map(|&route| {
            real_ages
                .iter()
                .map(move |&spec| run_route_row(config, route, spec))
        })
        .collect()
}

fn pct(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

/// Format results as Markdown (one table per route plus a rank-histogram
/// table), suitable for pasting into the privacy docs verbatim.
pub fn format_route_report(config: &RouteSimConfig, results: &[RouteRowResult]) -> String {
    let mut s = String::new();
    s.push_str("## Production decoy routes: real-input identifiability\n\n");
    s.push_str(&format!(
        "Ring size {RING_SIZE} (1 real + {DECOY_COUNT} decoys). Chain model: {} outputs/block at \
         heights 1..={} (UTXO ages 0..={}). {} evaluation rings + {} training rings per row, \
         seed {}. Background (empty-tag) output fraction: {:.0}%.\n\n",
        config.chain.outputs_per_block,
        config.chain.tip_height,
        config.chain.max_age(),
        config.rings,
        config.rings,
        config.seed,
        config.background_fraction * 100.0,
    ));
    s.push_str(
        "ID = argmax identification rate (adversary's single top suspect is the real input; \
         ties split; uniform = 5.0%). Age rank 1 = youngest ring member. \
         χ² is the real input's age-rank histogram against uniform (df 19); \
         above 36.19 it is distinguishable from uniform at p = 0.01.\n",
    );

    let mut routes: Vec<DecoyRoute> = Vec::new();
    for r in results {
        if !routes.contains(&r.route) {
            routes.push(r.route);
        }
    }

    for route in routes {
        s.push_str(&format!("\n### Route `{}`\n\n", route.name()));
        s.push_str(&format!("Ports: {}.\n", route.producer()));
        s.push_str(if route.publishes_inherited_tags() {
            "Outputs carry the real input's tags decayed one hop (plaintext).\n\n"
        } else {
            "Outputs carry empty cluster tags.\n\n"
        });
        s.push_str(
            "| real age | rings | fail | youngest | oldest | rank χ² | ID Naive | ID Age-Heuristic \
             | ID Age-Rank (guess) | ID Band-Center | ID Window-Likelihood | ID Cluster-Fingerprint | ID Combined |\n",
        );
        s.push_str("|---|---|---|---|---|---|---|---|---|---|---|---|---|\n");
        for r in results.iter().filter(|r| r.route == route) {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} | {:.0} | {} | {} | {} (r{}) | {} | {} | {} | {} |\n",
                r.real_age.label(),
                r.rings,
                r.failures,
                pct(r.youngest_rate()),
                pct(r.oldest_rate()),
                r.chi_squared,
                pct(r.id_rates[0]),
                pct(r.id_rates[1]),
                pct(r.id_rates[2]),
                r.age_rank_guess,
                pct(r.id_rates[3]),
                pct(r.id_rates[4]),
                pct(r.id_rates[5]),
                pct(r.id_rates[6]),
            ));
        }
    }

    s.push_str("\n### Real-input age-rank histogram (% of rings at each rank)\n\n");
    s.push_str("| route | real age |");
    for rank in 1..=RING_SIZE {
        s.push_str(&format!(" {rank} |"));
    }
    s.push_str("\n|---|---|");
    for _ in 0..RING_SIZE {
        s.push_str("---|");
    }
    s.push('\n');
    for r in results {
        s.push_str(&format!("| {} | {} |", r.route.name(), r.real_age.label()));
        for rank in 1..=RING_SIZE {
            s.push_str(&format!(" {:.0} |", r.rank_fraction(rank) * 100.0));
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;

    fn k(id: u64) -> [u8; 32] {
        ChainModel::key(id)
    }

    #[test]
    fn band_matches_production_policy() {
        assert_eq!(age_similarity_band(100), (95, 105));
        assert_eq!(age_similarity_band(1_000_000), (950_000, 1_050_000));
        // Degenerate band for an input below the confirmation floor.
        assert_eq!(age_similarity_band(5), (10, 5));
        // Fixed log-width (geometric) window (#1862).
        assert_eq!(age_similarity_window_width(100), 10);
        assert_eq!(age_similarity_window(100, 0), (100, 109));
        assert_eq!(age_similarity_window(100, 99_999), (91, 100));
        assert_eq!(age_similarity_window(100, 49_999), (96, 105));
        assert_eq!(age_similarity_window(100, 999_999), (91, 100));
        assert_eq!(age_similarity_envelope(100), (91, 109));
        assert!(age_similarity_window(5, 0).0 > age_similarity_window(5, 0).1);
    }

    /// `randomInteger` above 2^32: two words, the first shifted right by 11.
    #[test]
    fn web_random_integer_uses_53_bit_draws_above_2_pow_32() {
        let mut words = vec![0u32, 5].into_iter();
        let mut next = || words.next().expect("draw");
        assert_eq!(web_random_integer((1 << 32) + 1, &mut next), 5);
        let mut one = || 7u32;
        assert_eq!(web_random_integer(3, &mut one), 1);
    }

    /// Age-sorted pool whose distinct ages step by `1..=max_step` and each
    /// carry `1..=max_mult` outputs, so same-age ties are common.
    fn tie_heavy_pool(
        gen: &mut StdRng,
        first_age: u64,
        last_age: u64,
        max_step: u64,
        max_mult: u64,
    ) -> Vec<RouteCandidate> {
        let mut out = Vec::new();
        let mut age = first_age;
        while age <= last_age {
            for _ in 0..gen.random_range(1..=max_mult) {
                out.push(RouteCandidate {
                    key: k(out.len() as u64),
                    age_blocks: age,
                });
            }
            age += gen.random_range(1..=max_step);
        }
        out
    }

    /// The node fast path (sparse partial Fisher–Yates over the drawn window)
    /// must be distribution-equivalent to the literal port (shuffle the whole
    /// eligible set, take the first in-window members), selection order
    /// included. For every (slot, candidate) cell the frequency must agree
    /// between the two paths within several binomial sigmas (Z = 5 on top of
    /// a 3/N slack; 20k seeded rings per path) on tie-heavy pools. Both paths
    /// draw the window from their own RNG; thin windows fall back to the
    /// literal port with the same window, as in the simulation.
    #[test]
    fn banded_node_path_is_distribution_equivalent_to_literal_port() {
        const TRIALS: u64 = 20_000;
        // Pooled two-proportion test: |p1 - p2| <= Z * sigma + slack.
        const Z: f64 = 5.0;
        let mut gen = StdRng::seed_from_u64(1700);

        for (real_age, first, last, max_step, max_mult) in [
            (100u64, 78u64, 122u64, 1u64, 3u64),
            (1_000, 790, 1_210, 6, 4),
        ] {
            let mut all = tie_heavy_pool(&mut gen, first, last, max_step, max_mult);
            let real_key = k(1_000_000);
            all.push(RouteCandidate {
                key: real_key,
                age_blocks: real_age,
            });
            all.sort_by_key(|c| c.age_blocks);
            let envelope: Vec<RouteCandidate> =
                all.iter().filter(|c| c.key != real_key).copied().collect();
            let eligible_total = all.len() - 1;
            let slot_of: HashMap<[u8; 32], usize> =
                all.iter().enumerate().map(|(i, c)| (c.key, i)).collect();

            // counts[slot][candidate]
            let tally = |fast: bool| {
                let mut counts = vec![vec![0u64; all.len()]; DECOY_COUNT];
                for trial in 0..TRIALS {
                    let seed = if fast { 1 << 32 } else { 0 } + trial;
                    let mut rng = StdRng::seed_from_u64(seed);
                    let ring = if fast {
                        let window = draw_age_similarity_window(real_age, &mut rng);
                        let band = window_slice(&envelope, window);
                        match node_select_decoys_banded(band, eligible_total, DECOY_COUNT, &mut rng)
                        {
                            Some(r) => r.unwrap(),
                            None => node_select_decoys_in_window(
                                &all,
                                DECOY_COUNT,
                                &[real_key],
                                real_age,
                                window,
                                &mut rng,
                            )
                            .unwrap(),
                        }
                    } else {
                        node_select_decoys_for_input(
                            &all,
                            DECOY_COUNT,
                            &[real_key],
                            real_age,
                            &mut rng,
                        )
                        .unwrap()
                    };
                    assert_eq!(ring.iter().collect::<HashSet<_>>().len(), DECOY_COUNT);
                    for (slot, key) in ring.iter().enumerate() {
                        counts[slot][slot_of[key]] += 1;
                    }
                }
                counts
            };
            let literal = tally(false);
            let fast = tally(true);

            let n = TRIALS as f64;
            let mut worst = 0.0f64;
            let mut mixed_cells = 0;
            for slot in 0..DECOY_COUNT {
                for c in 0..all.len() {
                    let (a, b) = (literal[slot][c] as f64 / n, fast[slot][c] as f64 / n);
                    let p = (a + b) / 2.0;
                    let sigma = (p * (1.0 - p) * 2.0 / n).sqrt();
                    let excess = (a - b).abs() - (Z * sigma + 3.0 / n);
                    worst = worst.max((a - b).abs() / sigma.max(1.0 / n));
                    assert!(
                        excess <= 0.0,
                        "real age {real_age}, slot {slot}, candidate {c} (age {}): \
                         literal {a:.4} vs fast {b:.4} (sigma {sigma:.4})",
                        all[c].age_blocks
                    );
                    if a > 0.002 {
                        mixed_cells += 1;
                    }
                }
            }
            assert!(
                mixed_cells > 100,
                "real age {real_age}: only {mixed_cells} exercised cells"
            );
            eprintln!("real age {real_age}: worst |z| = {worst:.2}, cells {mixed_cells}");
        }
    }

    /// The CLI fast path (sparse partial Fisher–Yates over the drawn window)
    /// is distribution-equivalent to the literal port (sort the window by
    /// key, shuffle, truncate): per-candidate inclusion frequencies agree.
    #[test]
    fn cli_fast_path_is_distribution_equivalent_to_literal_port() {
        const TRIALS: u64 = 10_000;
        let mut gen = StdRng::seed_from_u64(1692);
        let real_age = 500u64;
        let mut all = tie_heavy_pool(&mut gen, 390, 610, 3, 2);
        all.sort_by_key(|c| c.age_blocks);
        let tally = |fast: bool| {
            let mut counts = vec![0u64; all.len()];
            for trial in 0..TRIALS {
                let mut rng = StdRng::seed_from_u64(if fast { 1 << 32 } else { 0 } + trial);
                let ring = if fast {
                    let window = draw_age_similarity_window(real_age, &mut rng);
                    cli_sample_window_fast(window_slice(&all, window), DECOY_COUNT, &mut rng)
                } else {
                    cli_select_rpc_decoys_for_input(&all, real_age, &[], DECOY_COUNT, &mut rng)
                }
                .unwrap();
                for key in ring {
                    counts[all.iter().position(|c| c.key == key).unwrap()] += 1;
                }
            }
            counts
        };
        let (literal, fast) = (tally(false), tally(true));
        let n = TRIALS as f64;
        for c in 0..all.len() {
            let (a, b) = (literal[c] as f64 / n, fast[c] as f64 / n);
            let p = (a + b) / 2.0;
            let sigma = (p * (1.0 - p) * 2.0 / n).sqrt();
            assert!(
                (a - b).abs() <= 5.0 * sigma + 3.0 / n,
                "candidate {c} (age {}): literal {a:.4} vs fast {b:.4}",
                all[c].age_blocks
            );
        }
    }

    /// The `web-pre-1735` port reproduces every ring the pre-#1735 `send.ts`
    /// route recorded in `scripts/research/ct-economics/web-selection.json`
    /// BEFORE #1735 re-recorded that file (`git show
    /// 596f64c0:scripts/research/ct-economics/web-selection.json`; pools from
    /// `pools.json`; inputs are keys 10000/10001 listed first by the RPC mock).
    /// The constants below are from that historical recording, not the current
    /// file: the 16 scenarios reduce to these four pool shapes, each checked
    /// for one- and two-input spends. The current recording pins the `web`
    /// route instead (`botho/tests/privacy_sim_route_parity.rs`).
    #[test]
    fn web_pre_1735_port_matches_pre_1735_recording() {
        // The RPC mock lists the spend's owned outputs (keys 10000, 10001, ...)
        // first, then the pool rows in order.
        let rows = |n_inputs: u64, ids: &[u64]| -> Vec<RouteCandidate> {
            (10_000..10_000 + n_inputs)
                .chain(ids.iter().copied())
                .map(|i| RouteCandidate {
                    key: k(i),
                    age_blocks: 100,
                })
                .collect()
        };
        let inputs = [k(10_000), k(10_001)];
        let ids_of = |ring: Vec<[u8; 32]>| ring.iter().map(ChainModel::id_of).collect::<Vec<_>>();
        // Rings the recorded route produced for a one-input and a two-input
        // spend over `ids`.
        let rings = |ids: &[u64]| -> (Vec<u64>, Vec<u64>, Vec<u64>) {
            let one = rows(1, ids);
            let two = rows(2, ids);
            (
                ids_of(web_chain_order_decoys(&one, &inputs[..1], 0, 19).unwrap()),
                ids_of(web_chain_order_decoys(&two, &inputs, 0, 19).unwrap()),
                ids_of(web_chain_order_decoys(&two, &inputs, 1, 19).unwrap()),
            )
        };

        // background / old-input / sparse-age / ...: ids 1..=512 in order.
        let forward: Vec<u64> = (1..=512).collect();
        let first: Vec<u64> = (1..=19).collect();
        assert_eq!(
            rings(&forward),
            (first.clone(), first.clone(), (20..=38).collect())
        );

        // rpc-reversed: ids 512..=1.
        let reversed: Vec<u64> = (1..=512).rev().collect();
        let first: Vec<u64> = (494..=512).rev().collect();
        assert_eq!(
            rings(&reversed),
            (first.clone(), first.clone(), (475..=493).rev().collect())
        );

        // nineteen-decoys: the second input wraps onto the same 19.
        let nineteen: Vec<u64> = (1..=19).collect();
        assert_eq!(
            rings(&nineteen),
            (nineteen.clone(), nineteen.clone(), nineteen.clone())
        );

        // eighteen-decoys: insufficient_decoys for both spends.
        let eighteen: Vec<u64> = (1..=18).collect();
        for n in 1..=2u64 {
            assert_eq!(
                web_chain_order_decoys(&rows(n, &eighteen), &inputs[..n as usize], 0, 19),
                Err(RouteError::InsufficientCandidates {
                    required: 19,
                    available: 18
                })
            );
        }
    }

    #[test]
    fn chain_model_round_trips() {
        let chain = ChainModel {
            tip_height: 1_000,
            outputs_per_block: 3,
        };
        for age in [0u64, 1, 10, 500, 999] {
            for j in 0..3 {
                let id = chain.id_at(age, j);
                assert_eq!(chain.age_of(id), age);
                assert_eq!(ChainModel::id_of(&ChainModel::key(id)), id);
            }
        }
        let band = chain.candidates_by_age(90, 110);
        assert_eq!(band.len(), 21 * 3);
        assert!(band.windows(2).all(|w| w[0].age_blocks <= w[1].age_blocks));
        // Chain order is oldest first.
        assert_eq!(chain.chain_order_prefix(1)[0].age_blocks, 999);
        assert_eq!(chain.eligible_count(), 990 * 3);
    }

    #[test]
    fn argmax_share_splits_ties() {
        assert_eq!(argmax_share(&[0.05; 20]), 0.05);
        assert_eq!(argmax_share(&[0.5, 0.5, 0.0]), 0.5);
        assert_eq!(argmax_share(&[0.2, 0.8]), 0.0);
        assert_eq!(argmax_share(&[0.9, 0.1]), 1.0);
    }

    fn small_config() -> RouteSimConfig {
        RouteSimConfig {
            rings: 300,
            chain: ChainModel {
                tip_height: 60_000,
                outputs_per_block: 1,
            },
            pool: PoolConfig::default(),
            seed: 1700,
            background_fraction: 0.0,
        }
    }

    /// With every output tagged, the native routes' plaintext inherited tags
    /// identify the real input; background (empty-tag) outputs dilute it.
    #[test]
    fn cluster_fingerprint_depends_on_background_fraction() {
        let tagged = run_route_row(&small_config(), DecoyRoute::Cli, RealAgeSpec::Fixed(5_000));
        assert!(
            tagged.id_rate("Cluster-Fingerprint").unwrap() > 0.95,
            "cluster ID {}",
            tagged.id_rate("Cluster-Fingerprint").unwrap()
        );
        let half = RouteSimConfig {
            background_fraction: 0.5,
            ..small_config()
        };
        let diluted = run_route_row(&half, DecoyRoute::Cli, RealAgeSpec::Fixed(5_000));
        assert!(
            diluted.id_rate("Cluster-Fingerprint").unwrap()
                < tagged.id_rate("Cluster-Fingerprint").unwrap()
        );
        assert!(
            diluted.id_rate("Cluster-Fingerprint").unwrap() > 0.4,
            "cluster ID {}",
            diluted.id_rate("Cluster-Fingerprint").unwrap()
        );
        // The web signer publishes empty output tags: nothing to match.
        let web = run_route_row(&small_config(), DecoyRoute::Web, RealAgeSpec::Fixed(5_000));
        assert!(
            web.id_rate("Cluster-Fingerprint").unwrap() < 0.2,
            "web cluster ID {}",
            web.id_rate("Cluster-Fingerprint").unwrap()
        );
    }

    /// #1692 / #1755 / #1862: with the fixed log-width geometric window the
    /// real input's age rank is uniform on every production route, neither
    /// `Band-Center` nor `Window-Likelihood` beats the `Age-Heuristic` floor,
    /// and the ~8.5% width-likelihood leak of #1809's linear window is gone.
    #[test]
    fn production_routes_rank_is_uniform() {
        for (route, age) in [
            (DecoyRoute::Cli, 5_000u64),
            (DecoyRoute::Node, 1_000),
            (DecoyRoute::Web, 5_000),
        ] {
            let r = run_route_row(&small_config(), route, RealAgeSpec::Fixed(age));
            let name = route.name();
            assert_eq!(r.failures, 0, "{name}");
            assert!(
                (r.id_rates[0] - 0.05).abs() < 1e-9,
                "{name}: Naive must be exactly 1/20"
            );
            assert!(
                r.chi_squared < CHI2_CRIT_DF19_P01,
                "{name}: χ² = {}",
                r.chi_squared
            );
            assert!(
                r.youngest_rate() < 0.12,
                "{name}: youngest {}",
                r.youngest_rate()
            );
            assert!(r.oldest_rate() < 0.12, "{name}: oldest {}", r.oldest_rate());
            assert!(
                r.id_rates[2] < 0.12,
                "{name}: Age-Rank ID {}",
                r.id_rates[2]
            );
            assert!(
                r.id_rates[3] < 0.12,
                "{name}: Band-Center ID {}",
                r.id_rates[3]
            );
            assert!(
                (r.id_rate("Window-Likelihood").unwrap() - r.id_rate("Age-Heuristic").unwrap())
                    .abs()
                    < 1e-9,
                "{name}: Window-Likelihood {} must equal Age-Heuristic {}",
                r.id_rate("Window-Likelihood").unwrap(),
                r.id_rate("Age-Heuristic").unwrap()
            );
        }
        // Empty web output tags: the cluster adversary has nothing to match.
        let web = run_route_row(&small_config(), DecoyRoute::Web, RealAgeSpec::Fixed(5_000));
        assert!(
            web.id_rate("Cluster-Fingerprint").unwrap() < 0.2,
            "cluster ID {}",
            web.id_rate("Cluster-Fingerprint").unwrap()
        );
    }

    /// #1862 acceptance: the picker-aware likelihood adversary scores ~8.5% on
    /// #1809's linear-width window (`W = 2 × floor(real × 500 / 10_000)`) under
    /// both the gamma spend model and a log-uniform prior, and collapses to the
    /// Age-Heuristic prior floor (~5.5% gamma, ~5.1% log-uniform) on the fixed
    /// log-width geometric replacement.
    #[test]
    fn picker_likelihood_scores_8_5_pct_on_1809_linear_and_collapses_on_geometric() {
        let chain = ChainModel::default();
        let gamma = node_gamma().unwrap();
        let trials = 12_000usize;
        let mut rng = ChaCha8Rng::seed_from_u64(1862);

        let mut linear_gamma_lik = 0.0;
        let mut linear_gamma_prior = 0.0;
        let mut linear_logunif_lik = 0.0;
        let mut geom_gamma_lik = 0.0;
        let mut geom_gamma_prior = 0.0;
        let mut geom_flat_lik = 0.0;

        for _ in 0..trials {
            // 1. Gamma spend prior: compare #1809 linear vs #1862 geometric.
            let real_g = (gamma.sample(&mut rng) as u64).clamp(1_000, chain.max_age() - 150_000);
            let w_lin = 2 * ((real_g as u128 * AGE_SIMILARITY_SPREAD_BPS as u128 / 10_000) as u64);
            let o_lin = rng.random_range(0..=w_lin);
            let lo_lin = real_g - o_lin;
            let picked_lin = sparse_partial_fisher_yates(w_lin as usize, DECOY_COUNT, |n| {
                rng.random_range(0..n)
            });
            let mut ring_lin = Vec::with_capacity(RING_SIZE);
            ring_lin.push(real_g);
            for idx in picked_lin {
                let cand = lo_lin + idx as u64;
                ring_lin.push(if cand >= real_g { cand + 1 } else { cand });
            }
            linear_gamma_lik += argmax_share(&linear_1809_window_likelihood_scores(
                &chain, &ring_lin, true,
            ));
            let prior_scores: Vec<f64> =
                ring_lin.iter().map(|&a| log_gamma_spend_prior(a)).collect();
            linear_gamma_prior += argmax_share(&log_probs_to_weights(&prior_scores));

            // 2. Log-uniform over [1e4, 1e6] on #1809 linear window.
            let u01: f64 = rng.random();
            let real_lu = (1e4_f64.ln() + u01 * (1e6_f64.ln() - 1e4_f64.ln())).exp() as u64;
            let w_lu = 2 * ((real_lu as u128 * AGE_SIMILARITY_SPREAD_BPS as u128 / 10_000) as u64);
            let lo_lu = real_lu - rng.random_range(0..=w_lu);
            let picked_lu =
                sparse_partial_fisher_yates(w_lu as usize, DECOY_COUNT, |n| rng.random_range(0..n));
            let mut ring_lu = Vec::with_capacity(RING_SIZE);
            ring_lu.push(real_lu);
            for idx in picked_lu {
                let cand = lo_lu + idx as u64;
                ring_lu.push(if cand >= real_lu { cand + 1 } else { cand });
            }
            linear_logunif_lik += argmax_share(&linear_1809_window_likelihood_scores(
                &chain, &ring_lu, false,
            ));

            // 3. Geometric window (#1862) on the same gamma real age `real_g`.
            let (lo_g, hi_g) = draw_age_similarity_window(real_g, &mut rng);
            let n_g = (hi_g - lo_g) as usize;
            let picked_g =
                sparse_partial_fisher_yates(n_g, DECOY_COUNT, |n| rng.random_range(0..n));
            let mut ring_g = Vec::with_capacity(RING_SIZE);
            ring_g.push(SimulatedOutput {
                id: 0,
                age_blocks: real_g,
                output_type: super::super::privacy::OutputType::Standard,
                cluster_tags: HashMap::new(),
                hops_since_mint: 1,
            });
            for idx in picked_g {
                let cand = lo_g + idx as u64;
                let age = if cand >= real_g { cand + 1 } else { cand };
                ring_g.push(SimulatedOutput {
                    id: 1,
                    age_blocks: age,
                    output_type: super::super::privacy::OutputType::Standard,
                    cluster_tags: HashMap::new(),
                    hops_since_mint: 1,
                });
            }
            geom_gamma_lik += argmax_share(&window_likelihood_scores(&chain, &ring_g));
            let g_prior: Vec<f64> = ring_g
                .iter()
                .map(|o| log_gamma_spend_prior(o.age_blocks))
                .collect();
            geom_gamma_prior += argmax_share(&log_probs_to_weights(&g_prior));
            let g_flat: Vec<f64> = ring_g
                .iter()
                .map(|o| -geometric_window_norm(o.age_blocks).ln())
                .collect();
            geom_flat_lik += argmax_share(&log_probs_to_weights(&g_flat));
        }

        let lin_g = linear_gamma_lik / trials as f64;
        let lin_gp = linear_gamma_prior / trials as f64;
        let lin_lu = linear_logunif_lik / trials as f64;
        let geo_g = geom_gamma_lik / trials as f64;
        let geo_gp = geom_gamma_prior / trials as f64;
        let geo_flat = geom_flat_lik / trials as f64;

        eprintln!(
            "linear #1809: gamma lik {:.2}% (prior {:.2}%), log-uniform lik {:.2}% | \
             geometric #1862: gamma lik {:.2}% (prior {:.2}%), prior-free lik {:.2}%",
            lin_g * 100.0,
            lin_gp * 100.0,
            lin_lu * 100.0,
            geo_g * 100.0,
            geo_gp * 100.0,
            geo_flat * 100.0,
        );

        assert!(
            (0.078..=0.092).contains(&lin_g),
            "expected ~8.5% on #1809 linear window (gamma prior), got {:.2}%",
            lin_g * 100.0
        );
        assert!(
            (0.078..=0.092).contains(&lin_lu),
            "expected ~8.5% on #1809 linear window (log-uniform prior), got {:.2}%",
            lin_lu * 100.0
        );
        assert!(
            (geo_g - geo_gp).abs() < 1e-12,
            "geometric window likelihood {:.4}% must collapse to Age-Heuristic floor {:.4}%",
            geo_g * 100.0,
            geo_gp * 100.0
        );
        assert!(
            (0.043..=0.057).contains(&geo_flat),
            "prior-free geometric window likelihood {:.2}% must stay at uniform 5.0%",
            geo_flat * 100.0
        );
    }

    /// The pre-#1735 web route always uses the chain's oldest outputs.
    #[test]
    fn web_pre_1735_route_pins_chain_order() {
        let r = run_route_row(
            &small_config(),
            DecoyRoute::WebPre1735,
            RealAgeSpec::Fixed(1_000),
        );
        assert_eq!(r.youngest_rate(), 1.0);
        assert_eq!(r.id_rates[2], 1.0);
    }

    /// Same outputs as the TypeScript mulberry32 stub
    /// (`ct-economics-selection.test.ts`, seed 1306 * 2 + 1).
    #[test]
    fn mulberry32_matches_typescript_stub() {
        let mut m = Mulberry32::new(1306 * 2 + 1);
        let got: Vec<u32> = (0..4).map(|_| m.next_u32()).collect();
        assert_eq!(got, [3_491_642_415, 324_970_104, 922_888_339, 560_157_628]);
    }

    /// `randomIndex` rejection sampling: draws at or above the largest
    /// multiple of `n` are rejected; `n == 1` consumes nothing.
    #[test]
    fn web_random_index_rejects_biased_draws() {
        let mut draws = vec![u32::MAX, 7].into_iter();
        let mut next = || draws.next().expect("draw");
        // 2^32 % 3 == 1, so u32::MAX is rejected and 7 % 3 == 1 accepted.
        assert_eq!(web_random_index(3, &mut next), 1);
        let mut none = || -> u32 { panic!("n == 1 must not draw") };
        assert_eq!(web_random_index(1, &mut none), 0);
        let mut one = || 5u32;
        assert_eq!(web_random_index(1 << 32, &mut one), 5);
    }

    fn aged_pool(gen: &mut StdRng, trial: u64) -> Vec<RouteCandidate> {
        let mut out = Vec::new();
        let mut age = gen.random_range(0..15u64);
        let len = 50 + gen.random_range(0..400usize);
        for i in 0..len {
            out.push(RouteCandidate {
                key: k(i as u64 + trial * 10_000),
                age_blocks: age,
            });
            age += gen.random_range(0..4u64);
        }
        // Shuffle so pool order is not age order.
        out.shuffle(gen);
        out
    }

    /// The banded fast path (window draw, then sparse-swap partial
    /// Fisher–Yates) is bit-identical to the literal `selectDecoysForInput`
    /// port, RNG consumption included, whenever the window fills the ring.
    #[test]
    fn web_banded_path_equals_literal_port() {
        let mut gen = StdRng::seed_from_u64(1735);
        let mut checked = 0;
        // 160 trials: the ±5% window fills a ring less often than ±10% did.
        for trial in 0..160u64 {
            let pool = aged_pool(&mut gen, trial);
            let real_age = pool[gen.random_range(0..pool.len())].age_blocks;
            for seed in 0..4u32 {
                let mut a = Mulberry32::new(seed);
                let mut b = Mulberry32::new(seed);
                let literal =
                    web_select_decoys_for_input(&pool, DECOY_COUNT, real_age, &mut || a.next_u32());
                // The fast path's caller draws the window from the same stream
                // (after the eligibility check, as the literal port does).
                let (lo, hi) = web_draw_window(real_age, &mut || b.next_u32());
                let band: Vec<RouteCandidate> = pool
                    .iter()
                    .filter(|c| {
                        c.age_blocks >= MIN_DECOY_AGE_BLOCKS
                            && lo <= hi
                            && c.age_blocks >= lo
                            && c.age_blocks <= hi
                    })
                    .copied()
                    .collect();
                let fast = web_select_decoys_banded(&band, DECOY_COUNT, &mut || b.next_u32());
                if let Some(fast) = fast {
                    assert_eq!(Ok(fast), literal, "trial {trial} seed {seed}");
                    // Both consumed the same number of draws.
                    assert_eq!(a.next_u32(), b.next_u32());
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "fast path exercised only {checked} times");
    }

    /// Thin window on the chain model: given the same window (same seed for
    /// the window draw), the simulation's nearest-age fill picks the same
    /// multiset of age distances as the literal port (only the random choice
    /// within the straddling distance group differs).
    #[test]
    fn web_thin_band_fill_matches_literal_distances() {
        let chain = ChainModel {
            tip_height: 400,
            outputs_per_block: 2,
        };
        let all = chain.candidates_by_age(0, chain.max_age());
        for real_age in [0u64, 5, 9, 10, 12, 20, 40] {
            let real_key = ChainModel::key(chain.id_at(real_age, 0));
            let pool: Vec<RouteCandidate> =
                all.iter().filter(|c| c.key != real_key).copied().collect();
            for seed in 0..5u32 {
                let mut a = Mulberry32::new(seed);
                let mut b = Mulberry32::new(seed);
                let window = web_draw_window(real_age, &mut || b.next_u32());
                let (lo, hi) = window;
                let band: Vec<RouteCandidate> = pool
                    .iter()
                    .filter(|c| {
                        c.age_blocks >= MIN_DECOY_AGE_BLOCKS
                            && lo <= hi
                            && c.age_blocks >= lo
                            && c.age_blocks <= hi
                    })
                    .copied()
                    .collect();
                assert!(band.len() < DECOY_COUNT, "age {real_age} window not thin");
                let dists = |keys: Vec<[u8; 32]>| {
                    let mut d: Vec<u64> = keys
                        .iter()
                        .map(|key| chain.age_of(ChainModel::id_of(key)).abs_diff(real_age))
                        .collect();
                    d.sort();
                    d
                };
                let literal =
                    web_select_decoys_for_input(&pool, DECOY_COUNT, real_age, &mut || a.next_u32())
                        .unwrap();
                let fast = web_fill_nearest(
                    &chain,
                    &band,
                    window,
                    real_key,
                    real_age,
                    DECOY_COUNT,
                    &mut || b.next_u32(),
                )
                .unwrap();
                assert_eq!(fast.iter().collect::<HashSet<_>>().len(), DECOY_COUNT);
                assert!(!fast.contains(&real_key));
                assert_eq!(dists(fast), dists(literal), "age {real_age} seed {seed}");
            }
        }
    }

    /// Thin window on the chain model (node route): given the same drawn
    /// window, `node_fill_nearest` selects the exact same multiset of age
    /// distances as the literal `node_select_decoys_in_window` port over
    /// the full chain.
    #[test]
    fn node_thin_band_fill_matches_literal_distances() {
        let chain = ChainModel {
            tip_height: 400,
            outputs_per_block: 2,
        };
        let all = chain.candidates_by_age(0, chain.max_age());
        for real_age in [0u64, 5, 9, 10, 12, 20, 40] {
            let real_key = ChainModel::key(chain.id_at(real_age, 0));
            for seed in 0..5u64 {
                let mut r_win = StdRng::seed_from_u64(seed);
                let window = draw_age_similarity_window(real_age, &mut r_win);
                let (lo, hi) = window;
                let band: Vec<RouteCandidate> = all
                    .iter()
                    .filter(|c| {
                        c.key != real_key
                            && c.age_blocks >= MIN_DECOY_AGE_BLOCKS
                            && lo <= hi
                            && c.age_blocks >= lo
                            && c.age_blocks <= hi
                    })
                    .copied()
                    .collect();
                assert!(band.len() < DECOY_COUNT, "age {real_age} window not thin");
                let dists = |keys: Vec<[u8; 32]>| {
                    let mut d: Vec<u64> = keys
                        .iter()
                        .map(|key| chain.age_of(ChainModel::id_of(key)).abs_diff(real_age))
                        .collect();
                    d.sort();
                    d
                };
                let literal = node_select_decoys_in_window(
                    &all,
                    DECOY_COUNT,
                    &[real_key],
                    real_age,
                    window,
                    &mut StdRng::seed_from_u64(seed ^ 0xA5A5),
                )
                .unwrap();
                let fast = node_fill_nearest(
                    &chain,
                    &band,
                    window,
                    real_key,
                    real_age,
                    DECOY_COUNT,
                    &mut StdRng::seed_from_u64(seed ^ 0x5A5A),
                )
                .unwrap();
                assert_eq!(fast.iter().collect::<HashSet<_>>().len(), DECOY_COUNT);
                assert!(!fast.contains(&real_key));
                assert_eq!(dists(fast), dists(literal), "age {real_age} seed {seed}");
            }
        }
    }

    #[test]
    fn rows_are_reproducible() {
        let cfg = RouteSimConfig {
            rings: 50,
            ..small_config()
        };
        let a = run_route_row(&cfg, DecoyRoute::Cli, RealAgeSpec::GammaSpend);
        let b = run_route_row(&cfg, DecoyRoute::Cli, RealAgeSpec::GammaSpend);
        assert_eq!(a.rank_histogram, b.rank_histogram);
        assert_eq!(a.id_rates, b.id_rates);
    }

    #[test]
    fn signature_size_matches_production_layout() {
        // c_zero (32) + 20 responses (640) + key image (32) + D (32).
        assert_eq!(super::super::privacy::signature_size_bytes(RING_SIZE), 736);
    }

    #[test]
    fn real_age_spec_parses() {
        assert_eq!(RealAgeSpec::parse("gamma"), Ok(RealAgeSpec::GammaSpend));
        assert_eq!(RealAgeSpec::parse("1_000"), Ok(RealAgeSpec::Fixed(1000)));
        assert!(RealAgeSpec::parse("x").is_err());
    }
}
