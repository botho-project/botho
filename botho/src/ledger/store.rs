//! LMDB-backed ledger store.
//!
//! # LMDB locking on macOS (#1725, #1811)
//!
//! On Apple targets botho builds heed with the `posix-sem` feature (see the
//! `target_vendor = "apple"` table in `botho/Cargo.toml`), so LMDB uses POSIX
//! semaphores instead of its Apple default, SysV semaphores. The SysV key comes
//! from `ftok(lock.mdb)`, which keeps only the low 16 bits of the lock file's
//! inode. Two environments on one host can therefore share a semaphore set,
//! and closing either one removes it (`IPC_RMID`), breaking the other's write
//! locks with EINVAL. POSIX semaphore names hash the full device and inode.
//! Linux uses pthread mutexes and is unaffected.
//!
//! The two schemes do not interoperate. LMDB records the lock type in the lock
//! file, so a process built the other way (for example a Homebrew `mdb_stat` or
//! `mdb_copy`, which use SysV on macOS) cannot open a ledger that a macOS node
//! holds open: it fails with `MDB_VERSION_MISMATCH` rather than locking
//! unsafely. Once every process has closed the environment, the next opener
//! reinitializes the lock region, so either build can open it again.

#[cfg(test)]
#[path = "store/block_validation_tests.rs"]
mod block_validation_tests;
#[cfg(test)]
#[path = "store/complete_output_signing_tests.rs"]
mod complete_output_signing_tests;
#[cfg(test)]
#[path = "store/lottery_seed_tests.rs"]
mod lottery_seed_tests;
#[cfg(test)]
#[path = "store/map_full_tests.rs"]
mod map_full_tests;
#[cfg(test)]
#[path = "store/mtp_tests.rs"]
mod mtp_tests;
#[cfg(test)]
#[path = "store/ring_admission_tests.rs"]
mod ring_admission_tests;
#[cfg(test)]
#[path = "store/snapshot_v2_tests.rs"]
mod snapshot_v2_tests;
#[cfg(test)]
#[path = "store/structure_consensus_tests.rs"]
mod structure_consensus_tests;
#[cfg(test)]
#[path = "store/v2_activation_tests.rs"]
mod v2_activation_tests;
#[cfg(test)]
#[path = "store/v2_tests.rs"]
mod v2_tests;

pub(super) mod snapshot_v2;
pub(super) mod v2;
pub(super) mod validation;
pub(super) mod writer;
use bth_account_keys::{AccountKey, PublicAddress};
use bth_cluster_tax::{LotteryCandidate, LotteryDrawConfig, TagVector};
use bth_transaction_types::{ClusterTagVector, Network, TAG_WEIGHT_SCALE};
use heed::{
    types::{Bytes, U64},
    Database, Env, EnvOpenOptions, RwTxn,
};
use rand::Rng;
use std::{collections::BTreeMap, fs, path::Path};
use tracing::{debug, info, warn};

use super::{ChainState, LedgerError};
use crate::{
    block::{calculate_block_reward, Block},
    consensus::MAX_TX_AGE,
    decoy_selection::{DecoySelectionError, GammaDecoySelector, OutputCandidate},
    transaction::{RingMember, Transaction as BothoTransaction, TxOutput, Utxo, UtxoId},
};

/// Fixed LMDB map size for the ledger (#1535): 64 GiB on 64-bit hosts.
///
/// LMDB does not grow the map on its own: once the data file's high-water
/// mark reaches this size, every write fails with `MDB_MAP_FULL` (see
/// [`LedgerError::is_map_full`]). The map is address space, not memory or
/// disk: without `MDB_WRITEMAP` the data file grows only as pages are used,
/// and only touched pages count toward RSS. A 72 h stress fleet grew its
/// ledger about 4.5 MiB/h (#1535), which put the former 1 GiB cap about 8
/// days out; 64 GiB is years at that rate. [`Ledger::storage_usage`] reports
/// the high-water mark against this size in `node_getStatus` and metrics.
///
/// The map size is NOT a consensus parameter: it decides only whether this
/// node can store a block, never whether the block is valid. A node that hits
/// it fails loudly (`MDB_MAP_FULL` is a local storage fault, never an invalid
/// block) and recovers by restarting with a larger map.
#[cfg(target_pointer_width = "64")]
pub(in crate::ledger) const LEDGER_MAP_SIZE: usize = 64 * 1024 * 1024 * 1024;
#[cfg(target_pointer_width = "64")]
const _: () = assert!(LEDGER_MAP_SIZE >= 64 * 1024 * 1024 * 1024);
/// 32-bit hosts cannot map 64 GiB; keep the former 1 GiB map there.
#[cfg(not(target_pointer_width = "64"))]
pub(in crate::ledger) const LEDGER_MAP_SIZE: usize = 1024 * 1024 * 1024;

/// Map size of ledgers opened by `Ledger::open` / `open_for_network`.
///
/// Unit-test builds keep the former 1 GiB map: the lib suite opens hundreds
/// of LMDB environments concurrently, and there is no need to reserve 64x
/// more address space for each one. (The #1725 parallel-open failures were
/// SysV semaphore collisions on macOS, not map size; see the module docs.) A
/// dedicated test opens a ledger at the full [`LEDGER_MAP_SIZE`].
#[cfg(not(test))]
const OPEN_MAP_SIZE: usize = LEDGER_MAP_SIZE;
#[cfg(test)]
const OPEN_MAP_SIZE: usize = 1024 * 1024 * 1024;

/// How full the ledger's LMDB map is (#1535), for `node_getStatus` and the
/// Prometheus exporter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LedgerStorageUsage {
    /// The LMDB map size: the most the data file can ever hold.
    pub map_size_bytes: u64,
    /// The data file's high-water mark: `(last used page + 1) * page size`.
    /// `MDB_MAP_FULL` is raised when a write needs a page past the map, so
    /// this is the figure to compare against `map_size_bytes` (free pages
    /// below it are reused, so it never shrinks).
    pub used_bytes: u64,
    /// True once a block write has failed with `MDB_MAP_FULL` on this open
    /// ledger. Sticky until restart: the node cannot store another block
    /// until it is restarted with a larger map.
    pub map_full: bool,
}

impl LedgerStorageUsage {
    /// `used_bytes / map_size_bytes`, in `[0, 1]` (0 for an empty map).
    pub fn used_fraction(&self) -> f64 {
        if self.map_size_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.map_size_bytes as f64).min(1.0)
        }
    }
}

/// Maximum allowed clock skew for a block timestamp relative to local time.
///
/// Matches the bound enforced on minting transactions in the SCP proposal
/// path (`consensus::validation::MAX_FUTURE_TIMESTAMP_SECS`; the assertion
/// below keeps the two copies equal).
///
/// Protocol 8.0.0 (#1848, operator ruling B): 60 s, down from 2 h. Under the
/// median-time-past rule a forward-dated block can then pull the median at
/// most about a minute ahead, so the stretch in which honest minters must
/// stamp `MTP + 1` (and difficulty sees floored gaps) lasts at most about a
/// minute. Every validator and minter clock must be within ~60 s of real time.
const MAX_FUTURE_TIMESTAMP_SECS: u64 = 60;
const _: () = assert!(
    MAX_FUTURE_TIMESTAMP_SECS == crate::consensus::MAX_FUTURE_TIMESTAMP_SECS,
    "ledger and consensus future-timestamp bounds must agree"
);

/// Deterministic height-based staleness backstop (issue #451).
///
/// Returns the index of the first transfer tx in `block` that is too old
/// relative to the block's OWN height (`created_at_height + MAX_TX_AGE <
/// block.height()`), or `None` if all transfer txs are fresh enough.
///
/// This mirrors the staleness rule that the SCP transfer-validity gate used to
/// enforce against the local *current tip* (removed in #451 because tip-
/// dependence is the #417-class fork condition). Evaluated against the block's
/// own height — identical on every honest node applying block N — it is
/// deterministic and cannot diverge across nodes. Honest block-builders filter
/// these out at build time, so this is a defense-in-depth check that never
/// fires for blocks we build (no externalize-then-reject halt).
fn first_stale_transfer_tx(block: &Block) -> Option<usize> {
    let block_height = block.height();
    // `created_at_height` is attacker-influenced (it arrives in a gossiped
    // block, before signature validation), so the age bound must saturate:
    // with `overflow-checks = true` on the release profile (#663) an unchecked
    // `+` here would let a crafted `created_at_height` near `u64::MAX` panic
    // every validating node. Saturation preserves the rule's semantics — a
    // saturated sum is `u64::MAX`, which is never `< block_height`, so such a
    // tx is simply "not stale" here and is rejected by the later gates (C3
    // ring resolution) instead.
    block
        .transactions
        .iter()
        .position(|tx| is_stale_transfer_at(tx, block_height))
}

/// The per-transaction staleness predicate behind [`first_stale_transfer_tx`]:
/// `created_at_height + MAX_TX_AGE < block_height`, saturating. Shared with the
/// per-transaction block check (`ValidationReads::verify_transfer_for_block`,
/// #1920) so the block validator and the block builder's skip agree exactly.
fn is_stale_transfer_at(tx: &BothoTransaction, block_height: u64) -> bool {
    tx.created_at_height.saturating_add(MAX_TX_AGE) < block_height
}

/// Protocol 10.0.0 (#1740 option b): a transfer whose `created_at_height` is
/// above the including block's height. Checked against the block's own
/// height, so it is deterministic like the staleness rule, and shared by block
/// validation, `verify_transfer_for_block` (SCP and the builder's skip), the
/// block builder and mempool admission (`crate::consensus::is_future_dated`).
fn is_future_dated_transfer_at(tx: &BothoTransaction, block_height: u64) -> bool {
    crate::consensus::is_future_dated(tx.created_at_height, block_height)
}

/// Consensus decay rate for the cluster-tag inflation guard (issue #576).
///
/// Fixed at 0 (no decay credit) on purpose. The per-cluster bound this yields
/// — output mass <= input mass — is the *most permissive* conservation-of-mass
/// bound, so it never false-rejects an honestly built block regardless of how
/// much decay that block's wallet actually applied. Decay credit legitimately
/// ranges from 0 (no entropy proof / proof-required height) up to the base
/// rate depending on the entropy proof, so any nonzero rate here could reject a
/// valid zero-decay-credit block and halt consensus. The guard's sole job is to
/// reject *inflation* — outputs claiming more cluster mass than the inputs can
/// supply — which `decay_rate = 0` captures exactly. The opposite bound, how
/// much weight a spend may *shed*, is the separate protocol 10.0.0 rule
/// `ValidationReads::verify_cluster_tag_retention` (95% retained per spend,
/// `bth_cluster_tax::CONSENSUS_MIN_TAG_RETENTION`, #1687).
const CONSENSUS_TAG_DECAY_RATE: u32 = 0;

/// Cluster-tag inflation guard (issue #576, decomposition item H2-B3;
/// input-bound tightened in issue #581).
///
/// Ports the integer/`BTreeMap` conservation-of-mass logic of
/// `bth_transaction_core::validation::validate_cluster_tag_inheritance` to the
/// node's `(ClusterTagVector, value)` representation so it can run at block
/// validation time. For each cluster present on the inputs, the summed output
/// tag *mass* (`Σ value · weight / TAG_WEIGHT_SCALE`) may not exceed the
/// (decayed) input mass plus a small rounding tolerance; otherwise the block is
/// rejected.
///
/// # Output-only clusters (Rule 2, issue #1857, protocol 8.0.0)
///
/// Before 8.0.0 a cluster that appeared only on the outputs was permitted
/// (as in the upstream validator), so a spender could name any third party's
/// cluster on an output and credit it with up to the output's value per entry
/// (#1857). An output entry may now name a cluster absent from every ring
/// member of every input only if it is `import_cluster`, the bridge-import
/// cluster of the including block's epoch
/// (`bth_cluster_tax::import_cluster_id_for_height(block height)`, ADR 0007):
/// the one sanctioned fresh attribution, an unwrap's minted output. A cluster
/// "appears" on the ring when some member carries an entry for it, whatever
/// its rounded mass, so a member whose `value * weight / SCALE` rounds to 0
/// still admits it (the honest wallet is never false-rejected). See
/// [`check_output_clusters_on_ring`]. Rule 1 (every output's vector is
/// `ClusterTagVector::is_valid`) runs before this in `validate_ordinary_body`.
///
/// # Input bound: per-ring maximum, not global sum (issue #581)
///
/// `input_rings` is the set of resolved `(tags, value)` members grouped **by
/// ring** — one inner slice per transaction input. Exactly one member of each
/// ring is the real spent input; the rest are decoys. The node cannot tell
/// which, so it needs a node-agnostic upper bound on the real input's
/// per-cluster mass.
///
/// The bound used is, per cluster `c`,
/// `Σ over rings ( max over that ring's members of member.mass(c) )`.
/// Since the real input is one member of its ring, its cluster-`c` mass is
/// `≤` that ring's maximum, so the sum-of-per-ring-maxima is a valid upper
/// bound and the guard **never false-rejects a valid block** (liveness-safe).
/// It is also the *tightest* sound node-agnostic bound: a ring's contribution
/// cannot be lowered below its maximum without risking a false-reject in the
/// case where the real input *is* the maximum member.
///
/// This replaces the original bound (`Σ over ALL ring members`), which let an
/// attacker sourcing real cluster-`c`-tagged UTXOs as decoys inflate cluster
/// `c`'s ceiling to roughly `ring_size ×` the decoy mass and thereby attribute
/// more cluster mass to their output than their real input supplied. The
/// per-ring maximum removes the `ring_size` multiplier entirely: filling a
/// ring with `R` cluster-`c` decoys of mass `M` now raises the ceiling to `M`,
/// not `R·M`. The residual (a single decoy whose cluster-`c` mass exceeds the
/// real input's) is bounded by one UTXO's mass and can only be closed by a
/// consensus-visible binding to the real input (Phase-2 Pedersen-committed
/// tags with ZK inheritance proofs; see `cluster_tags.rs`).
///
/// Determinism (consensus fork safety): this is a pure function of the
/// transaction plus committed UTXO state. All accumulation uses `BTreeMap`
/// (sorted, deterministic iteration order) and integer arithmetic in `u128`
/// (overflow-safe vs. the upstream `u64` accumulation, since summed ring-member
/// mass can exceed `u64::MAX`). No `HashMap`/`HashSet` iteration order, no
/// `f64`, and no node-local state enter the computation, so a proposer and a
/// validator applying the same block reach an identical verdict.
pub(in crate::ledger) fn check_cluster_tag_inheritance(
    input_rings: &[Vec<(ClusterTagVector, u64)>],
    outputs: &[TxOutput],
    import_cluster: u64,
) -> Result<(), LedgerError> {
    // Rule 2 (#1857): no output-only cluster except the epoch import cluster.
    check_output_clusters_on_ring(
        input_rings.iter().flatten().map(|(tags, _)| tags),
        outputs,
        import_cluster,
    )
    .map_err(LedgerError::InvalidBlock)?;

    fn accumulate<'a>(
        items: impl Iterator<Item = (u64, &'a ClusterTagVector)>,
    ) -> BTreeMap<u64, u128> {
        let mut masses: BTreeMap<u64, u128> = BTreeMap::new();
        for (value, tags) in items {
            for entry in &tags.entries {
                let mass = (value as u128) * (entry.weight as u128) / (TAG_WEIGHT_SCALE as u128);
                *masses.entry(entry.cluster_id.0).or_insert(0) += mass;
            }
        }
        masses
    }

    // Input bound (#581): sum over rings of the per-ring, per-cluster MAXIMUM
    // member mass. The real input is one member of its ring, so its cluster
    // mass is at most the ring's maximum for that cluster — a sound upper
    // bound that does not carry the old `ring_size` inflation multiplier.
    //
    // The maximum is taken over MEMBERS, and a single member's cluster mass is
    // the SUM of that member's entries for the cluster. Computing the
    // per-member mass first (rather than folding the max over raw entries)
    // keeps the bound correct — and never too low, which would false-reject a
    // valid block — even if a member's tag vector were to carry duplicate
    // cluster-id entries. We do not depend on the tag-vector uniqueness
    // invariant here: this is a consensus liveness property.
    let mut input_masses: BTreeMap<u64, u128> = BTreeMap::new();
    for ring in input_rings {
        let mut ring_max: BTreeMap<u64, u128> = BTreeMap::new();
        for (tags, value) in ring {
            // This member's total mass per cluster (sum of its own entries).
            let mut member_mass: BTreeMap<u64, u128> = BTreeMap::new();
            for entry in &tags.entries {
                let mass = (*value as u128) * (entry.weight as u128) / (TAG_WEIGHT_SCALE as u128);
                *member_mass.entry(entry.cluster_id.0).or_insert(0) += mass;
            }
            // Fold this member into the ring's per-cluster maximum.
            for (cluster, mass) in member_mass {
                let slot = ring_max.entry(cluster).or_insert(0);
                *slot = (*slot).max(mass);
            }
        }
        for (cluster, mass) in ring_max {
            *input_masses.entry(cluster).or_insert(0) += mass;
        }
    }

    let output_masses = accumulate(outputs.iter().map(|o| (o.amount, &o.cluster_tags)));

    let decay_factor = TAG_WEIGHT_SCALE.saturating_sub(CONSENSUS_TAG_DECAY_RATE) as u128;
    let scale = TAG_WEIGHT_SCALE as u128;

    for (cluster, &input_mass) in &input_masses {
        let expected = input_mass * decay_factor / scale;
        let actual = output_masses.get(cluster).copied().unwrap_or(0);
        // Allow some tolerance for per-entry integer rounding (mirrors upstream).
        let tolerance = (input_mass / 1000).max(1);

        if actual > expected + tolerance {
            return Err(LedgerError::InvalidBlock(format!(
                "cluster {} tag inflation: output mass {} exceeds expected {} (input mass {}, tolerance {})",
                cluster, actual, expected, input_mass, tolerance
            )));
        }
    }

    Ok(())
}

/// Rule 1 (issue #1857, protocol 8.0.0): the index of the first output whose
/// cluster-tag vector fails [`ClusterTagVector::is_valid`] (more than
/// `MAX_CLUSTER_TAGS` entries, a weight below `MIN_STORED_WEIGHT`, unsorted,
/// a duplicate cluster id, or total weight above `TAG_WEIGHT_SCALE`).
///
/// Bounding every output's total weight by `TAG_WEIGHT_SCALE` bounds the
/// cluster wealth any one output can credit by its value. Pure function of the
/// outputs, so it is both a block-validity rule (`validate_ordinary_body`) and
/// an SCP-intrinsic one (`TransactionValidator::validate_transfer_tx`).
pub(crate) fn first_malformed_output_tags(outputs: &[TxOutput]) -> Option<usize> {
    outputs.iter().position(|o| !o.cluster_tags.is_valid())
}

/// Rule 2 (issue #1857, protocol 8.0.0): every cluster named on an output
/// must appear on some entry of some ring member, or be `import_cluster`.
///
/// `ring_tags` is every resolved ring member's tag vector, of every input
/// (decoys included: the real input is hidden among them, so the union is
/// the only node-agnostic set, and it always contains the real input's
/// clusters, so an honest `merge_weighted` spend is never rejected). A
/// cluster "appears" when an entry for it is present, whatever its weight or
/// rounded mass. `import_cluster` is
/// `bth_cluster_tax::import_cluster_id_for_height(H).0` for the including
/// block's height `H` (the same height
/// `record_bridge_import_clusters_for_output` uses), so the clusters admitted
/// here are exactly the ones the ledger records as import clusters and floors
/// at `F`.
///
/// Deterministic: `BTreeSet` membership over committed UTXO tags only.
/// Returns a human-readable reason on rejection.
pub(crate) fn check_output_clusters_on_ring<'a>(
    ring_tags: impl IntoIterator<Item = &'a ClusterTagVector>,
    outputs: &[TxOutput],
    import_cluster: u64,
) -> Result<(), String> {
    let ring_clusters: std::collections::BTreeSet<u64> = ring_tags
        .into_iter()
        .flat_map(|tags| tags.entries.iter().map(|e| e.cluster_id.0))
        .collect();
    for (i, output) in outputs.iter().enumerate() {
        for entry in &output.cluster_tags.entries {
            let cluster = entry.cluster_id.0;
            if cluster != import_cluster && !ring_clusters.contains(&cluster) {
                return Err(format!(
                    "output {} names cluster {} absent from every ring (not the epoch import cluster)",
                    i, cluster
                ));
            }
        }
    }
    Ok(())
}

/// The bridge **wrap-eligibility** predicate (issues #831 / #822 / #824).
///
/// The wrap on-ramp (the bridge chain watcher, #824) admits a deposit output
/// for wrapping to wBTH ONLY if it was produced by an accepted
/// demurrage-settlement transaction AND carries a background/factor-1 tag. Both
/// conditions are necessary:
///
/// - **`producing_tx.is_settlement()`** — the transaction that created the
///   output was an explicit settlement, which block acceptance only admits
///   after the capitalized settlement charge was paid (C7 fee floor) and the
///   tag- rewrite rule held (C8, [`Ledger::verify_settlement`]). Binding to the
///   FLAG, not merely to background tags, is what closes the cheap-escape: a
///   normal spend-to-background is trivially background-tagged but is **not**
///   wrap-eligible, so a wealthy holder cannot bypass the capitalized charge by
///   an ordinary spend.
/// - **`output.cluster_tags.is_empty()`** — the output itself reads as
///   factor-1/background, so a settled-then-wrapped coin is peg-neutral (#825):
///   it carries no residual cluster provenance into the bridge reserve.
///
/// Pure comparison — no ledger read, no node-local state — so every node (and
/// the bridge) evaluates it identically.
pub fn wrap_eligible(output: &TxOutput, producing_tx: &BothoTransaction) -> bool {
    producing_tx.is_settlement() && output.cluster_tags.is_empty()
}

/// Congestion-free deterministic fee base for the consensus fee floor
/// (issue #578, design #574 item H1-B4).
///
/// The mempool floor multiplies the size fee by a *dynamic* base
/// (`DynamicFeeBase::compute_base`) that reflects local congestion. That base
/// carries a node-local f64 EMA, so it MUST NOT enter consensus (a node with a
/// hot vs. cold congestion EMA would otherwise accept a different set of blocks
/// — audit cycle 6 M1). This constant is the neutral, no-congestion value:
/// `DynamicFeeBase::default().base_min` (the fee-per-byte floor the dynamic
/// controller returns whenever the network is uncongested — i.e. not at
/// minimum block time, or below the target fullness; see
/// `DynamicFeeBase::compute_base`). Using it makes the consensus floor a
/// congestion-independent lower bound; the mempool's dynamic base can only ever
/// raise a node's local admission threshold ABOVE this floor, never below it
/// (Bitcoin's min-relay-fee vs. consensus-validity split, design #574 Q1/Q2).
const CONSENSUS_FEE_BASE: u64 = 1;

/// Quantile (in basis points) of the ring members' ages used by the consensus
/// demurrage clock. `10_000` == the maximum age (issue #578, design #574 item
/// H2/B1; empirical sweep #577/#595 selected `@max`). The max is the one order
/// statistic guaranteed to surface a lone old real input regardless of how many
/// fresh decoys pad the ring — p75/p90 miss it because a single old input in an
/// 11-ring needs `q > (n-1)/n = 90.9%`. See
/// `bth_cluster_tax::ring_elapsed_quantile`.
const CONSENSUS_RING_AGE_QUANTILE_BPS: u32 = 10_000;

/// Emission-controller state to persist atomically alongside a block.
///
/// The difficulty/reward/epoch counters are a pure function of the applied
/// block, so they can be written inside the *same* LMDB write transaction as
/// the block itself. Folding them into one txn (via
/// [`Ledger::add_block_with_emission`]) closes the crash-atomicity gap (audit
/// cycle-6 **H3**, issue #558): a crash between two separate commits would
/// otherwise advance the chain height while leaving the difficulty/epoch state
/// stale, causing the node to compute a hard-validated difficulty that diverges
/// permanently from its peers.
///
/// Field semantics mirror [`Ledger::update_emission_state`] exactly — this is
/// only a *when* change (one commit instead of two), never a *what* change to
/// the persisted values.
#[derive(Debug, Clone, Copy)]
pub struct EmissionStateUpdate {
    /// New PoW difficulty (chain state; hard-validated on the next block).
    pub difficulty: u64,
    /// Cumulative transaction count.
    pub total_tx: u64,
    /// Transactions accumulated in the current adjustment epoch.
    pub epoch_tx: u64,
    /// Emission accumulated in the current adjustment epoch.
    pub epoch_emission: u64,
    /// Burns accumulated in the current adjustment epoch.
    pub epoch_burns: u64,
    /// Current block reward (informational).
    pub current_reward: u64,
}

/// LMDB-backed ledger storage using heed
pub struct Ledger {
    env: Env,
    /// The network this ledger belongs to
    network: Network,
    /// blocks: height (u64) -> Block (bytes)
    blocks_db: Database<U64<heed::byteorder::LE>, Bytes>,
    /// metadata: key (bytes) -> value (bytes)
    meta_db: Database<Bytes, Bytes>,
    /// utxos: UtxoId (36 bytes) -> Utxo (bytes)
    utxo_db: Database<Bytes, Bytes>,
    /// address_index: target_key (32 bytes) -> [UtxoId (36 bytes), ...]
    /// Maps target keys to their UTXOs for efficient lookups
    address_index_db: Database<Bytes, Bytes>,
    /// key_images: key_image (32 bytes) -> height (8 bytes)
    /// Tracks spent key images to prevent double-spending with ring signatures.
    key_images_db: Database<Bytes, Bytes>,
    /// tx_index: tx_hash (32 bytes) -> TxLocation (12 bytes: height u64 +
    /// tx_index u32) Maps transaction hashes to their location for fast
    /// lookups (exchange integration).
    tx_index_db: Database<Bytes, Bytes>,
    /// cluster_wealth: cluster_id (8 bytes) -> wealth (16 bytes, u128 LE)
    /// Tracks total value per cluster tag across all UTXOs for progressive fee
    /// calculation. Note: This is an approximation - with ring signatures,
    /// we cannot know which UTXO was actually spent, so spent UTXOs still
    /// contribute to cluster wealth until eventually removed by UTXO
    /// pruning (if implemented).
    ///
    /// PROTOCOL 4.0.0 (#626): the value widened `u64` -> `u128` (16-byte LE) so
    /// cumulative tagged wealth can exceed the former `u64::MAX` pico ceiling
    /// (18.44M BTH), which the log-domain factor curve now maps across the full
    /// supply range. See [`decode_cluster_wealth`] for the reject-legacy read
    /// contract.
    cluster_wealth_db: Database<Bytes, Bytes>,
    /// bridge_import_clusters: cluster_id (8 bytes) -> [] (presence-only set)
    ///
    /// PROTOCOL 5.0.0 (ADR 0007, #938): the set of cluster ids that are
    /// bridge-import clusters `c_import(m) = H("bridge-import" ‖ m)`. An id is
    /// recorded when a block whose height falls in epoch `m` creates an output
    /// tagged to `import_cluster_id(m)` — i.e. an unwrap's minted output (the
    /// bridge tags it; see `bridge/service/src/bth_scan.rs`). Membership is
    /// what makes the ≥F import floor enforceable at spend time: a coin
    /// whose tag references a recorded import cluster is priced at
    /// `max(curve, F)` on that tagged fraction, whether it is a fresh
    /// unwrap output or a forwarded import tag on a later spend. Recording
    /// is a pure function of block height
    /// + output tag (the id must equal this-epoch's `import_cluster_id`), so
    /// every node builds the identical set — no fork, and the rebuild path
    /// reconstructs it byte-identically from the block store.
    bridge_import_clusters_db: Database<Bytes, Bytes>,
    /// derivation_contexts: UtxoId (36 bytes) -> encoded `StoredContext`
    /// (45 B Direct / 49 B Lottery).
    ///
    /// `botho.ledger.2` (#1286 P2): every output written by the block writer
    /// gets its derivation context in the same LMDB transaction. Reads are
    /// strict: a missing context is an error, never a default.
    contexts_db: Database<Bytes, Bytes>,
    /// Set when a block write fails with `MDB_MAP_FULL` (#1535); reported by
    /// [`Ledger::storage_usage`]. Node-local observability only: it never
    /// affects what the ledger accepts.
    map_full: std::sync::atomic::AtomicBool,
}

/// Serialized width of a `cluster_wealth_db` value: 16-byte little-endian
/// `u128` (protocol 4.0.0, #626).
const CLUSTER_WEALTH_LEN: usize = 16;

/// Decode a `cluster_wealth_db` value, enforcing the 16-byte LE `u128`
/// serialization contract (#626 determinism section).
///
/// Fresh genesis is ASSUMED: a legacy 8-byte (`u64`) value written by a
/// pre-4.0.0 node is REJECTED with a hard error, never silently reinterpreted
/// as a truncated/zero-padded `u128`. This fails CLOSED (consistent with the
/// M7 discipline): a wrong-width value surfaces as a `LedgerError` rather than
/// a bogus wealth that would mis-price the progressive fee / lottery tilt.
/// There is no in-place migration because the widening rides the 4.0.0 testnet
/// reset.
#[inline]
fn decode_cluster_wealth(bytes: &[u8]) -> Result<u128, LedgerError> {
    if bytes.len() != CLUSTER_WEALTH_LEN {
        return Err(LedgerError::Database(format!(
            "cluster_wealth value has {} bytes, expected {} (16-byte LE u128); \
             legacy 8-byte values are rejected — fresh genesis (protocol 4.0.0) assumed",
            bytes.len(),
            CLUSTER_WEALTH_LEN
        )));
    }
    let mut arr = [0u8; CLUSTER_WEALTH_LEN];
    arr.copy_from_slice(bytes);
    Ok(u128::from_le_bytes(arr))
}

// Metadata keys
const META_HEIGHT: &[u8] = b"height";
const META_TIP_HASH: &[u8] = b"tip_hash";

/// Location of a transaction in the blockchain.
/// Used for fast transaction lookups (exchange integration).
#[derive(Debug, Clone, Copy)]
pub struct TxLocation {
    /// Block height containing the transaction
    pub block_height: u64,
    /// Index of the transaction within the block
    pub tx_index: u32,
}
const META_TOTAL_MINED: &[u8] = b"total_mined";
const META_FEES_BURNED: &[u8] = b"fees_burned";
const META_DIFFICULTY: &[u8] = b"difficulty";

// EmissionController state
const META_TOTAL_TX: &[u8] = b"total_tx";
const META_EPOCH_TX: &[u8] = b"epoch_tx";
const META_EPOCH_EMISSION: &[u8] = b"epoch_emission";
const META_EPOCH_BURNS: &[u8] = b"epoch_burns";
const META_CURRENT_REWARD: &[u8] = b"current_reward";
// Redistribution lottery carryover pool (consensus state)
const META_LOTTERY_POOL: &[u8] = b"lottery_pool";
/// Median-time-past window (protocol 8.0.0, #1848): the header timestamps of
/// the last <= `MTP_WINDOW` non-genesis blocks, oldest first, as concatenated
/// u64 LE. Written in the block write txn; absent only on a genesis-only
/// store (empty window).
pub(in crate::ledger) const META_RECENT_TIMESTAMPS: &[u8] = b"recent_timestamps";

/// Strict decode of a [`META_RECENT_TIMESTAMPS`] value (`None` = absent =
/// empty window).
pub(in crate::ledger) fn decode_recent_timestamps(
    bytes: Option<&[u8]>,
) -> Result<Vec<u64>, LedgerError> {
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    if bytes.len() % 8 != 0 || bytes.len() > crate::ledger::MTP_WINDOW * 8 {
        return Err(LedgerError::StorageEncoding(format!(
            "recent_timestamps has {} bytes, expected a multiple of 8 up to {}",
            bytes.len(),
            crate::ledger::MTP_WINDOW * 8
        )));
    }
    Ok(bytes
        .chunks_exact(8)
        .map(|c| u64::from_le_bytes(c.try_into().expect("chunk of 8")))
        .collect())
}

/// Encode a timestamp window for [`META_RECENT_TIMESTAMPS`].
pub(in crate::ledger) fn encode_recent_timestamps(window: &[u64]) -> Vec<u8> {
    window.iter().flat_map(|t| t.to_le_bytes()).collect()
}

/// Sum a block's per-transaction fees, rejecting on `u64` overflow.
///
/// Per-tx fees are attacker-influenced, so a naive `.sum::<u64>()` would wrap
/// silently under `overflow-checks = false` (release) or panic (debug) for a
/// crafted block whose fees total past `u64::MAX`. We accumulate with
/// `checked_add` and return `LedgerError::FeeOverflow` instead, matching the
/// per-tx balance overflow guard from issue #340. See issue #599.
fn checked_block_fees(block: &Block) -> Result<u64, LedgerError> {
    block
        .transactions
        .iter()
        .try_fold(0u64, |acc, tx| acc.checked_add(tx.fee))
        .ok_or(LedgerError::FeeOverflow)
}

impl Ledger {
    fn write_tables(&self) -> writer::WriteTables {
        writer::WriteTables {
            blocks_db: self.blocks_db,
            meta_db: self.meta_db,
            utxo_db: self.utxo_db,
            address_index_db: self.address_index_db,
            key_images_db: self.key_images_db,
            tx_index_db: self.tx_index_db,
            cluster_wealth_db: self.cluster_wealth_db,
            bridge_import_clusters_db: self.bridge_import_clusters_db,
        }
    }

    /// Open or create a ledger at the given path (defaults to Testnet for
    /// backward compatibility)
    pub fn open(path: &Path) -> Result<Self, LedgerError> {
        Self::open_for_network(path, Network::Testnet)
    }

    /// Test-only: open a ledger whose LMDB reader table holds exactly one slot.
    /// Holding a single live `RoTxn` then exhausts the table, so the next
    /// `read_txn()` (e.g. inside `is_key_image_spent`) fails with
    /// `MdbError::ReadersFull`. Used by the M7 fail-closed tests to inject a DB
    /// error on the consensus double-spend check.
    #[cfg(test)]
    pub fn open_single_reader(path: &Path) -> Result<Self, LedgerError> {
        Self::open_internal(path, Network::Testnet, Some(1), OPEN_MAP_SIZE)
    }

    /// Test-only: open a ledger with a small LMDB map so tests can drive it to
    /// `MDB_MAP_FULL` without writing a gigabyte. `map_size` must be a multiple
    /// of the OS page size.
    #[cfg(test)]
    pub fn open_with_map_size(path: &Path, map_size: usize) -> Result<Self, LedgerError> {
        Self::open_internal(path, Network::Testnet, None, map_size)
    }

    /// Test-only: open a read transaction against the private LMDB environment.
    /// Combined with `open_single_reader`, holding the returned `RoTxn`
    /// exhausts the reader table so subsequent lookups fail closed (used by
    /// M7 tests in sibling modules such as the mempool).
    #[cfg(test)]
    pub fn read_txn_for_test(&self) -> Result<heed::RoTxn<'_, heed::WithTls>, LedgerError> {
        self.env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))
    }

    /// Test-only: set the total wealth attributed to a cluster directly,
    /// bypassing the per-output accumulation path. Used to seed cluster wealth
    /// for the ring-centroid factor-floor tests.
    #[cfg(test)]
    pub fn set_cluster_wealth_for_test(
        &self,
        cluster_id: u64,
        wealth: u128,
    ) -> Result<(), LedgerError> {
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;
        let cluster_key = cluster_id.to_le_bytes();
        self.cluster_wealth_db
            .put(&mut wtxn, cluster_key.as_slice(), &wealth.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to set cluster wealth: {}", e)))?;
        wtxn.commit().map_err(|e| {
            LedgerError::Database(format!("Failed to commit cluster wealth: {}", e))
        })?;
        Ok(())
    }

    /// Test-only: record a cluster id in the bridge-import set directly (ADR
    /// 0007, #938), bypassing the block-apply recording path. Used by the
    /// consensus import-floor tests to seed an import cluster without minting a
    /// full block at the matching epoch height.
    #[cfg(test)]
    pub fn record_bridge_import_cluster_for_test(
        &self,
        cluster_id: u64,
    ) -> Result<(), LedgerError> {
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;
        self.bridge_import_clusters_db
            .put(&mut wtxn, cluster_id.to_le_bytes().as_slice(), &[])
            .map_err(|e| {
                LedgerError::Database(format!("Failed to record bridge-import cluster: {}", e))
            })?;
        wtxn.commit().map_err(|e| {
            LedgerError::Database(format!("Failed to commit bridge-import cluster: {}", e))
        })?;
        Ok(())
    }

    /// Open or create a ledger at the given path for a specific network.
    ///
    /// The ledger will be initialized with the appropriate genesis block
    /// for the specified network if it's empty.
    pub fn open_for_network(path: &Path, network: Network) -> Result<Self, LedgerError> {
        Self::open_internal(path, network, None, OPEN_MAP_SIZE)
    }

    /// Internal constructor shared by `open_for_network` and test helpers.
    ///
    /// `max_readers`, when `Some`, caps the LMDB reader-slot table. Production
    /// callers pass `None` (LMDB's default of 126). Tests pass a small value so
    /// they can deterministically exhaust the reader table and force read
    /// transactions to return `MdbError::ReadersFull` — the only practical way
    /// to inject a DB failure for the M7 fail-closed tests.
    fn open_internal(
        path: &Path,
        network: Network,
        max_readers: Option<u32>,
        map_size: usize,
    ) -> Result<Self, LedgerError> {
        // Create directory if needed
        fs::create_dir_all(path)
            .map_err(|e| LedgerError::Database(format!("Failed to create directory: {}", e)))?;

        // SAFETY: LMDB environment opening is marked unsafe in heed because:
        // 1. The same LMDB environment must not be opened multiple times concurrently
        // 2. The path must exist and be accessible
        // 3. The environment must not outlive the filesystem path
        // We satisfy these by: only opening once per LedgerStore, creating the
        // directory first, and storing the Env in the struct which owns it for
        // its lifetime.
        let env = unsafe {
            let mut opts = EnvOpenOptions::new();
            // +bridge_import_clusters_db (ADR 0007, #938)
            // +derivation_contexts (botho.ledger.2, #1286 P2)
            opts.max_dbs(9).map_size(map_size);
            if let Some(readers) = max_readers {
                opts.max_readers(readers);
            }
            opts.open(path)
        }
        .map_err(|e| LedgerError::Database(format!("Failed to open environment: {}", e)))?;

        // Create/open databases
        let mut wtxn = env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;

        // botho.ledger.2 (#1286 P2): classify under the exclusive writer and
        // BEFORE any table creation. Unmarked non-empty (V1) stores and every
        // foreign/experimental marker are refused; the aborted txn leaves the
        // store untouched. Replaces the former V1-only `require_v1_schema`.
        let schema = v2::classify(&env, &wtxn, path)?;

        let blocks_db = env
            .create_database(&mut wtxn, Some("blocks"))
            .map_err(|e| LedgerError::Database(format!("Failed to create blocks db: {}", e)))?;
        let meta_db = env
            .create_database(&mut wtxn, Some("meta"))
            .map_err(|e| LedgerError::Database(format!("Failed to create meta db: {}", e)))?;
        let utxo_db = env
            .create_database(&mut wtxn, Some("utxos"))
            .map_err(|e| LedgerError::Database(format!("Failed to create utxos db: {}", e)))?;
        let address_index_db = env
            .create_database(&mut wtxn, Some("address_index"))
            .map_err(|e| {
                LedgerError::Database(format!("Failed to create address_index db: {}", e))
            })?;
        let key_images_db = env
            .create_database(&mut wtxn, Some("key_images"))
            .map_err(|e| LedgerError::Database(format!("Failed to create key_images db: {}", e)))?;
        let tx_index_db = env
            .create_database(&mut wtxn, Some("tx_index"))
            .map_err(|e| LedgerError::Database(format!("Failed to create tx_index db: {}", e)))?;
        let cluster_wealth_db = env
            .create_database(&mut wtxn, Some("cluster_wealth"))
            .map_err(|e| {
                LedgerError::Database(format!("Failed to create cluster_wealth db: {}", e))
            })?;
        let bridge_import_clusters_db = env
            .create_database(&mut wtxn, Some("bridge_import_clusters"))
            .map_err(|e| {
                LedgerError::Database(format!("Failed to create bridge_import_clusters db: {}", e))
            })?;
        let contexts_db = env
            .create_database(&mut wtxn, Some(v2::CONTEXTS_TABLE))
            .map_err(|e| {
                LedgerError::Database(format!("Failed to create derivation_contexts db: {}", e))
            })?;
        if schema == v2::StoreSchema::Fresh {
            // Same txn as table creation: a crash leaves either nothing or a
            // marked, empty V2 store (genesis is (re)initialized below).
            meta_db
                .put(&mut wtxn, v2::SCHEMA_KEY, v2::LEDGER_SCHEMA_V2)
                .map_err(|e| {
                    LedgerError::Database(format!("Failed to write schema marker: {}", e))
                })?;
            info!(path = %path.display(), "Initialized botho.ledger.2 ledger store");
        }

        // Check the persisted block before committing any changes. Initialize a
        // new store under the same writer so concurrent openers cannot replace
        // a genesis block selected by the other process.
        let genesis = Block::genesis_for_network(network);
        match blocks_db
            .get(&wtxn, &0u64)
            .map_err(|e| LedgerError::Database(format!("read genesis: {e}")))?
        {
            Some(bytes) => {
                let stored: Block = super::experimental::decode(bytes)?;
                if stored.hash() != genesis.hash() {
                    return Err(LedgerError::InconsistentRecord(format!(
                        "ledger genesis {} differs from {} genesis {}",
                        hex::encode(stored.hash()),
                        network,
                        hex::encode(genesis.hash())
                    )));
                }
            }
            None => {
                // A previous version could commit the schema before genesis.
                // Recover that empty store, but never reset an existing chain.
                let mut has_records = meta_db.len(&wtxn).map_err(|e| {
                    LedgerError::Database(format!("check genesis metadata count: {e}"))
                })? != 1; // Only the verified schema marker belongs to an empty store.
                for table in [
                    blocks_db.remap_types::<Bytes, Bytes>(),
                    utxo_db,
                    address_index_db,
                    key_images_db,
                    tx_index_db,
                    cluster_wealth_db,
                    bridge_import_clusters_db,
                    contexts_db,
                ] {
                    has_records |= !table.is_empty(&wtxn).map_err(|e| {
                        LedgerError::Database(format!("check empty genesis tables: {e}"))
                    })?;
                }
                if has_records {
                    return Err(LedgerError::InconsistentRecord(
                        "missing genesis block".into(),
                    ));
                }
                info!(network = %network, "Initializing ledger with genesis block");
                Self::init_genesis(&mut wtxn, blocks_db, meta_db, &genesis)?;
            }
        }

        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;

        Ok(Self {
            env,
            network,
            blocks_db,
            meta_db,
            utxo_db,
            address_index_db,
            key_images_db,
            tx_index_db,
            cluster_wealth_db,
            bridge_import_clusters_db,
            contexts_db,
            map_full: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Get the network this ledger belongs to.
    pub fn network(&self) -> Network {
        self.network
    }

    fn init_genesis(
        wtxn: &mut RwTxn<'_>,
        blocks_db: Database<U64<heed::byteorder::LE>, Bytes>,
        meta_db: Database<Bytes, Bytes>,
        genesis: &Block,
    ) -> Result<(), LedgerError> {
        // Store genesis block
        let block_bytes =
            bincode::serialize(genesis).map_err(|e| LedgerError::Serialization(e.to_string()))?;
        blocks_db
            .put(wtxn, &0u64, &block_bytes)
            .map_err(|e| LedgerError::Database(format!("Failed to put block: {}", e)))?;

        // Initialize metadata
        let genesis_hash = genesis.hash();
        meta_db
            .put(wtxn, META_HEIGHT, &0u64.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put height: {}", e)))?;
        meta_db
            .put(wtxn, META_TIP_HASH, &genesis_hash)
            .map_err(|e| LedgerError::Database(format!("Failed to put tip_hash: {}", e)))?;
        meta_db
            .put(wtxn, META_TOTAL_MINED, &0u64.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put total_mined: {}", e)))?;
        meta_db
            .put(wtxn, META_FEES_BURNED, &0u64.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put fees_burned: {}", e)))?;
        meta_db
            .put(
                wtxn,
                META_DIFFICULTY,
                &crate::node::minter::INITIAL_DIFFICULTY.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put difficulty: {}", e)))?;

        Ok(())
    }

    /// Get the current chain state
    pub fn get_chain_state(&self) -> Result<ChainState, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        self.chain_state_in(&rtxn)
    }

    /// [`Ledger::get_chain_state`] inside an existing read transaction, so a
    /// caller (the V2 snapshot export, #1646) can read the chain state and the
    /// tables it describes from one consistent LMDB snapshot.
    fn chain_state_in(&self, rtxn: &heed::RoTxn<'_>) -> Result<ChainState, LedgerError> {
        let height = self
            .meta_db
            .get(rtxn, META_HEIGHT)
            .map_err(|e| LedgerError::Database(format!("Failed to get height: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(0);

        let tip_hash = self
            .meta_db
            .get(rtxn, META_TIP_HASH)
            .map_err(|e| LedgerError::Database(format!("Failed to get tip_hash: {}", e)))?
            .map(|b| b.try_into().unwrap_or([0u8; 32]))
            .unwrap_or([0u8; 32]);

        let total_mined = self
            .meta_db
            .get(rtxn, META_TOTAL_MINED)
            .map_err(|e| LedgerError::Database(format!("Failed to get total_mined: {}", e)))?
            .map(|b| u128::from_le_bytes(b.try_into().unwrap_or([0; 16])))
            .unwrap_or(0);

        let total_fees_burned = self
            .meta_db
            .get(rtxn, META_FEES_BURNED)
            .map_err(|e| LedgerError::Database(format!("Failed to get fees_burned: {}", e)))?
            .map(|b| u128::from_le_bytes(b.try_into().unwrap_or([0; 16])))
            .unwrap_or(0);

        let difficulty = self
            .meta_db
            .get(rtxn, META_DIFFICULTY)
            .map_err(|e| LedgerError::Database(format!("Failed to get difficulty: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(crate::node::minter::INITIAL_DIFFICULTY);

        // Get tip timestamp from the tip block (if exists)
        let tip_timestamp = if height > 0 {
            self.blocks_db
                .get(rtxn, &height)
                .ok()
                .flatten()
                .and_then(|bytes| bincode::deserialize::<Block>(bytes).ok())
                .map(|block| block.header.timestamp)
                .unwrap_or(0)
        } else {
            0
        };

        // EmissionController state
        let total_tx = self
            .meta_db
            .get(rtxn, META_TOTAL_TX)
            .map_err(|e| LedgerError::Database(format!("Failed to get total_tx: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(0);

        let epoch_tx = self
            .meta_db
            .get(rtxn, META_EPOCH_TX)
            .map_err(|e| LedgerError::Database(format!("Failed to get epoch_tx: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(0);

        let epoch_emission = self
            .meta_db
            .get(rtxn, META_EPOCH_EMISSION)
            .map_err(|e| LedgerError::Database(format!("Failed to get epoch_emission: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(0);

        let epoch_burns = self
            .meta_db
            .get(rtxn, META_EPOCH_BURNS)
            .map_err(|e| LedgerError::Database(format!("Failed to get epoch_burns: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(0);

        let current_reward = self
            .meta_db
            .get(rtxn, META_CURRENT_REWARD)
            .map_err(|e| LedgerError::Database(format!("Failed to get current_reward: {}", e)))?
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            .unwrap_or(crate::block::difficulty::INITIAL_REWARD);

        // Median-time-past window (#1848): one small meta row, not 11 block
        // decodes (this read is hot: RPC, minter work, validation).
        let recent_timestamps =
            decode_recent_timestamps(self.meta_db.get(rtxn, META_RECENT_TIMESTAMPS).map_err(
                |e| LedgerError::Database(format!("Failed to get recent_timestamps: {}", e)),
            )?)?;

        Ok(ChainState {
            height,
            tip_hash,
            tip_timestamp,
            total_mined,
            total_fees_burned,
            difficulty,
            total_tx,
            epoch_tx,
            epoch_emission,
            epoch_burns,
            current_reward,
            recent_timestamps,
        })
    }

    /// Get a block by height
    pub fn get_block(&self, height: u64) -> Result<Block, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        let bytes = match self
            .blocks_db
            .get(&rtxn, &height)
            .map_err(|e| LedgerError::Database(format!("Failed to get block: {}", e)))?
        {
            Some(bytes) => bytes,
            None => return Err(self.missing_block_error(&rtxn, height)?),
        };

        bincode::deserialize(bytes).map_err(|e| LedgerError::Serialization(e.to_string()))
    }

    /// Recent committed headers and transfer counts, oldest first.
    /// Genesis never enters the live activity window. A snapshot supplies its
    /// base block and later blocks, even when earlier bodies are unavailable.
    pub(crate) fn recent_block_activity(
        &self,
        limit: usize,
    ) -> Result<Vec<(crate::block::BlockHeader, usize)>, LedgerError> {
        let txn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(e.to_string()))?;
        let tip = self.chain_state_in(&txn)?.height;
        let base = self.snapshot_base_in(&txn)?.unwrap_or(1).max(1);
        let mut samples = Vec::new();
        for height in (base..=tip).rev().take(limit) {
            let bytes = self
                .blocks_db
                .get(&txn, &height)
                .map_err(|e| LedgerError::Database(e.to_string()))?
                .ok_or(LedgerError::BlockNotFound(height))?;
            // The stored Block starts with its header, minting transaction,
            // and the fixint u64 length of the transfer Vec. Reading this
            // prefix avoids loading every ring signature and lottery payout.
            let (header, _, count): (crate::block::BlockHeader, crate::block::MintingTx, u64) =
                bincode::deserialize(bytes).map_err(|e| {
                    LedgerError::StorageEncoding(format!("block {height} activity: {e}"))
                })?;
            if header.height != height {
                return Err(LedgerError::InconsistentRecord(format!(
                    "block {height} activity header height"
                )));
            }
            if count > bytes.len() as u64 {
                return Err(LedgerError::StorageEncoding(format!(
                    "block {height} transfer count exceeds row size"
                )));
            }
            let count = count as usize;
            samples.push((header, count));
        }
        samples.reverse();
        Ok(samples)
    }

    /// Get the tip (latest) block
    pub fn get_tip(&self) -> Result<Block, LedgerError> {
        let state = self.get_chain_state()?;
        self.get_block(state.height)
    }

    /// Get a block by its hash.
    ///
    /// Searches recent blocks (up to `lookback` blocks from tip) for a matching
    /// hash. This is used for compact block reconstruction when responding
    /// to GetBlockTxn requests.
    ///
    /// Returns `Ok(None)` if the block is not found within the lookback window.
    pub fn get_block_by_hash(
        &self,
        hash: &[u8; 32],
        lookback: u64,
    ) -> Result<Option<Block>, LedgerError> {
        let state = self.get_chain_state()?;

        // Quick check: is it the tip?
        if &state.tip_hash == hash {
            return self.get_block(state.height).map(Some);
        }

        // Search recent blocks
        let start_height = state.height.saturating_sub(lookback);
        for height in (start_height..state.height).rev() {
            match self.get_block(height) {
                Ok(block) => {
                    if &block.hash() == hash {
                        return Ok(Some(block));
                    }
                }
                Err(LedgerError::BlockNotFound(_) | LedgerError::BelowSnapshotBase { .. }) => {
                    continue
                }
                Err(e) => return Err(e),
            }
        }

        Ok(None)
    }

    /// Add a new block to the chain
    pub fn add_block(&self, block: &Block) -> Result<(), LedgerError> {
        self.note_map_full(self.add_block_inner(block, None))
    }

    /// Record a `MDB_MAP_FULL` block-write failure for
    /// [`Ledger::storage_usage`] and pass the result through unchanged.
    fn note_map_full(&self, result: Result<(), LedgerError>) -> Result<(), LedgerError> {
        if let Err(error) = &result {
            if error.is_map_full() {
                self.map_full
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        result
    }

    /// How full the LMDB map is (#1535): map size, the data file's
    /// high-water mark, and whether a block write has hit `MDB_MAP_FULL`.
    /// Cheap (two `mdb_env_*` calls, no transaction).
    pub fn storage_usage(&self) -> LedgerStorageUsage {
        let info = self.env.info();
        let page_size = u64::from(self.env.stat().page_size);
        LedgerStorageUsage {
            map_size_bytes: info.map_size as u64,
            used_bytes: (info.last_page_number as u64)
                .saturating_add(1)
                .saturating_mul(page_size),
            map_full: self.map_full.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// Add a block AND persist the emission-controller state in a SINGLE LMDB
    /// write transaction (audit cycle-6 **H3**, issue #558).
    ///
    /// This is the crash-atomic block-acceptance path used by the network
    /// integration. The block writes (UTXO set, key images, height/tip/total
    /// meta, lottery pool) and the emission writes (difficulty/reward/epoch
    /// counters) commit together or not at all, so a crash can never advance
    /// the chain height while leaving difficulty/epoch state stale (which
    /// would make the node compute a hard-validated difficulty that
    /// diverges from peers).
    ///
    /// The emission values must be the pure function of `block` that the caller
    /// would otherwise have passed to [`Ledger::update_emission_state`]; this
    /// method changes only *when* they are committed, never *what* is
    /// committed.
    pub fn add_block_with_emission(
        &self,
        block: &Block,
        emission: EmissionStateUpdate,
    ) -> Result<(), LedgerError> {
        self.note_map_full(self.add_block_inner(block, Some(emission)))
    }

    /// Shared implementation for [`Ledger::add_block`] and
    /// [`Ledger::add_block_with_emission`]. When `emission` is `Some`, the
    /// emission-controller meta keys are written into the same `wtxn` as the
    /// block, before the single commit (issue #558).
    fn add_block_inner(
        &self,
        block: &Block,
        emission: Option<EmissionStateUpdate>,
    ) -> Result<(), LedgerError> {
        // Protocol 7.0.0 (#1286 P3, #1640): every block is validated under the
        // V2 lottery rules from genesis. This replaces P2's interim refusal of
        // lottery-bearing blocks and the V1 pair `validate_block_lottery` +
        // `validate_lottery_output_bindings` (the latter REQUIRED payouts to
        // copy the winner's one-time target, the #1286 aliased-key-image
        // defect; both stay in `consensus::lottery` for their unit/fuzz
        // coverage but no block path calls them). A V1-shaped payout cannot
        // equal its V2 record, so it is invalid.

        // Acquire the exclusive writer FIRST, then pin the read snapshot: no
        // commit can land between the validated pre-state and the write, and
        // every validation read (ordinary rules, drawing, payout sources,
        // derivation contexts, transaction verification) comes from that ONE
        // snapshot. No other ledger read txn may be opened on this thread
        // while `rtxn` is live, so validation reads only through `view`.
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        let view = self.production_view(&rtxn);
        // The pre-state `ChainState` (height, tip, difficulty, totals) comes
        // from the SAME pinned snapshot as every other validation read
        // (#1670 §3), not from a separate read txn taken before the writer.
        let state = self.chain_state_in(&rtxn)?;

        // Header checks first (inside `validate_block`), then draw once, re-derive the
        // canonical V2 payout records, bind the block's payouts to them, then
        // run the shared ordinary checks with `RootRule::BodyV2` (the
        // recomputed body root) and the per-record V2 validation.
        let (records, new_lottery_pool) =
            match super::lottery_v2::validate_block(&view, block, &state) {
                Ok(result) => result,
                Err(e) => {
                    warn!(
                        block_height = block.height(),
                        error = %e,
                        "V2 block validation failed"
                    );
                    return Err(e);
                }
            };
        let block_fees = block.total_fees();

        let block_bytes =
            bincode::serialize(block).map_err(|e| LedgerError::Serialization(e.to_string()))?;
        self.write_tables().block_effects(
            &mut wtxn,
            block,
            &state,
            new_lottery_pool,
            emission,
            &block_bytes,
            // Every output gets its derivation context in this same txn:
            // Direct for coinbase/transaction outputs, Lottery (from the
            // validated records) for payouts.
            writer::Representation::Production {
                contexts: self.contexts_db,
                records: &records,
            },
            &mut |tx| validation::ValidationReads::verify_transaction(&view, tx),
            &mut || Ok(()),
        )?;
        drop(rtxn);
        let new_hash = block.hash();
        let new_height = block.height();

        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;

        info!(
            "Added block {} with hash {} ({} txs, {} fees burned)",
            new_height,
            hex::encode(&new_hash[0..8]),
            block.transactions.len(),
            block_fees
        );

        Ok(())
    }

    /// Get the redistribution lottery carryover pool balance.
    ///
    /// Consensus state: the pool accumulates the fee pool share plus the
    /// height-scheduled emission share, and drains via capped per-block
    /// payouts. Missing key (fresh/pre-upgrade ledger) means zero.
    ///
    /// The balance is the cumulative carryover and can grow without bound under
    /// sustained high-fee inflow, so it is `u128` (persisted as 16-byte LE).
    pub fn get_lottery_pool(&self) -> Result<u128, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        match self.meta_db.get(&rtxn, META_LOTTERY_POOL) {
            // Cumulative carryover persists as 16-byte LE u128 (widened from
            // 8-byte u64 to prevent saturation; rides the testnet reset #323).
            Ok(Some(bytes)) if bytes.len() == 16 => {
                Ok(u128::from_le_bytes(bytes.try_into().unwrap_or([0u8; 16])))
            }
            Ok(_) => Ok(0),
            Err(e) => Err(LedgerError::Database(format!(
                "Failed to get lottery_pool: {}",
                e
            ))),
        }
    }

    /// Update the difficulty in chain state
    pub fn set_difficulty(&self, difficulty: u64) -> Result<(), LedgerError> {
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;
        self.meta_db
            .put(&mut wtxn, META_DIFFICULTY, &difficulty.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put difficulty: {}", e)))?;
        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    /// Update emission controller state in chain state in its OWN write txn.
    ///
    /// NOTE (#558): the network block-acceptance path no longer uses this — it
    /// now folds the emission writes into the block's write txn via
    /// [`Ledger::add_block_with_emission`] so block + emission state are
    /// crash-atomic. This standalone two-commit variant is retained (rather
    /// than deleted, per the project's code-preservation guideline) for any
    /// out-of-band state correction and as the reference for the field
    /// encoding, which `add_block_with_emission` mirrors exactly.
    pub fn update_emission_state(
        &self,
        difficulty: u64,
        total_tx: u64,
        epoch_tx: u64,
        epoch_emission: u64,
        epoch_burns: u64,
        current_reward: u64,
    ) -> Result<(), LedgerError> {
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;

        self.meta_db
            .put(&mut wtxn, META_DIFFICULTY, &difficulty.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put difficulty: {}", e)))?;
        self.meta_db
            .put(&mut wtxn, META_TOTAL_TX, &total_tx.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put total_tx: {}", e)))?;
        self.meta_db
            .put(&mut wtxn, META_EPOCH_TX, &epoch_tx.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_tx: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_EPOCH_EMISSION,
                &epoch_emission.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_emission: {}", e)))?;
        self.meta_db
            .put(&mut wtxn, META_EPOCH_BURNS, &epoch_burns.to_le_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_burns: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_CURRENT_REWARD,
                &current_reward.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put current_reward: {}", e)))?;

        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    /// Get blocks in a range (for syncing)
    pub fn get_blocks(&self, start_height: u64, count: usize) -> Result<Vec<Block>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        let mut blocks = Vec::with_capacity(count);

        for height in start_height..(start_height + count as u64) {
            match self.blocks_db.get(&rtxn, &height) {
                Ok(Some(bytes)) => {
                    let block: Block = bincode::deserialize(bytes)
                        .map_err(|e| LedgerError::Serialization(e.to_string()))?;
                    blocks.push(block);
                }
                // A snapshot-restored ledger does not hold (0, base): report
                // that instead of a silently short range (#1646).
                Ok(None) => match self.missing_block_error(&rtxn, height)? {
                    e @ LedgerError::BelowSnapshotBase { .. } => return Err(e),
                    _ => break,
                },
                Err(e) => return Err(LedgerError::Database(format!("Failed to get block: {}", e))),
            }
        }

        Ok(blocks)
    }

    /// Get a specific UTXO by ID
    pub fn get_utxo(&self, id: &UtxoId) -> Result<Option<Utxo>, LedgerError> {
        self.get_utxo_by_id(&id.to_bytes())
    }

    /// Get a specific UTXO by raw 36-byte ID (tx_hash || output_index)
    pub fn get_utxo_by_id(&self, id: &[u8; 36]) -> Result<Option<Utxo>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        match self.utxo_db.get(&rtxn, id) {
            Ok(Some(bytes)) => {
                let utxo: Utxo = bincode::deserialize(bytes)
                    .map_err(|e| LedgerError::Serialization(e.to_string()))?;
                Ok(Some(utxo))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(LedgerError::Database(format!("Failed to get utxo: {}", e))),
        }
    }

    /// Get all UTXOs belonging to an address (using address index)
    pub fn get_utxos_for_address(&self, address: &PublicAddress) -> Result<Vec<Utxo>, LedgerError> {
        let view_key = address.view_public_key().to_bytes();
        let spend_key = address.spend_public_key().to_bytes();
        let addr_key = Self::address_key(&view_key, &spend_key);

        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        // Look up UTXO IDs from the address index
        let id_bytes = match self.address_index_db.get(&rtxn, &addr_key) {
            Ok(Some(bytes)) => bytes.to_vec(),
            Ok(None) => return Ok(Vec::new()),
            Err(e) => {
                return Err(LedgerError::Database(format!(
                    "Failed to get address index: {}",
                    e
                )))
            }
        };

        // Parse each 36-byte UTXO ID and fetch the corresponding UTXO
        let mut utxos = Vec::new();
        for chunk in id_bytes.chunks(36) {
            if chunk.len() == 36 {
                if let Some(utxo_id) = UtxoId::from_bytes(chunk) {
                    // Fetch the UTXO by ID
                    if let Ok(Some(utxo_bytes)) = self.utxo_db.get(&rtxn, &utxo_id.to_bytes()) {
                        if let Ok(utxo) = bincode::deserialize::<Utxo>(utxo_bytes) {
                            utxos.push(utxo);
                        }
                    }
                }
            }
        }

        Ok(utxos)
    }

    /// Get balance for an address (sum of all UTXOs)
    pub fn get_balance(&self, address: &PublicAddress) -> Result<u64, LedgerError> {
        let utxos = self.get_utxos_for_address(address)?;
        Ok(utxos.iter().map(|u| u.output.amount).sum())
    }

    /// Scan all UTXOs and return candidate outputs for the given account key.
    ///
    /// This is a fast pre-filter: it returns every UTXO whose classical
    /// view-key stealth check matches, plus every hybrid UTXO (one carrying
    /// an ML-KEM ciphertext). Hybrid outputs cannot be confirmed with the
    /// view key alone — ownership additionally requires ML-KEM
    /// decapsulation with the wallet's KEM secret (issue #970) — so they
    /// are returned as candidates for the caller to verify via
    /// [`crate::wallet::Wallet::scan_output`]. Over- including hybrid
    /// candidates here (rather than silently dropping them) is what keeps
    /// the live scan path from missing hybrid funds; every caller
    /// re-verifies ownership before use.
    pub fn scan_utxos_for_account(
        &self,
        account_key: &AccountKey,
    ) -> Result<Vec<Utxo>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        let mut owned_utxos = Vec::new();

        // Iterate over all UTXOs
        let iter = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;

        for result in iter {
            if let Ok((_, value)) = result {
                if let Ok(utxo) = bincode::deserialize::<Utxo>(value) {
                    // Classical view-key match, OR a hybrid output (KEM
                    // ciphertext present) that only the caller — holding the
                    // ML-KEM secret — can confirm. Include both so hybrid funds
                    // are never silently missed; callers re-verify ownership.
                    let is_candidate = utxo.output.belongs_to(account_key).is_some()
                        || utxo.output.kem_ciphertext.is_some();
                    if is_candidate {
                        owned_utxos.push(utxo);
                    }
                }
            }
        }

        Ok(owned_utxos)
    }

    /// Check if a UTXO exists (for transaction validation)
    pub fn utxo_exists(&self, id: &UtxoId) -> Result<bool, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        match self.utxo_db.get(&rtxn, &id.to_bytes()) {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(e) => Err(LedgerError::Database(format!("Failed to get utxo: {}", e))),
        }
    }

    /// Get a UTXO by its target_key (one-time stealth public key)
    pub fn get_utxo_by_target_key(
        &self,
        target_key: &[u8; 32],
    ) -> Result<Option<Utxo>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        // Look up UTXO IDs from the target_key index
        let id_bytes = match self.address_index_db.get(&rtxn, target_key.as_slice()) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(e) => {
                return Err(LedgerError::Database(format!(
                    "Failed to get address index: {}",
                    e
                )))
            }
        };

        // Preserve canonical first-index resolution, including legacy lottery
        // aliases. An existing but malformed/dangling index is a storage error,
        // never an absent output that callers may silently skip.
        if id_bytes.is_empty() || id_bytes.len() % 36 != 0 {
            return Err(LedgerError::Database(
                "Malformed target-key UTXO index".to_string(),
            ));
        }
        let utxo_id = UtxoId::from_bytes(&id_bytes[..36])
            .ok_or_else(|| LedgerError::Database("Invalid first target-key UTXO id".to_string()))?;
        let utxo_bytes = self
            .utxo_db
            .get(&rtxn, &utxo_id.to_bytes())
            .map_err(|e| LedgerError::Database(format!("Failed to get indexed UTXO: {}", e)))?
            .ok_or_else(|| {
                LedgerError::Database("Target-key index references missing UTXO".to_string())
            })?;
        let utxo = bincode::deserialize::<Utxo>(utxo_bytes).map_err(|e| {
            LedgerError::Serialization(format!("Failed to decode indexed UTXO: {}", e))
        })?;
        Ok(Some(utxo))
    }

    /// Compute address key from view and spend keys for index lookup
    fn address_key(view_key: &[u8; 32], spend_key: &[u8; 32]) -> [u8; 64] {
        let mut key = [0u8; 64];
        key[0..32].copy_from_slice(view_key);
        key[32..64].copy_from_slice(spend_key);
        key
    }

    /// Add a UTXO ID to the address index (fixture seeding and tests; the
    /// block writer and the V2 snapshot loader write the index directly).
    #[cfg(any(test, feature = "test-fixtures"))]
    fn add_to_address_index(&self, wtxn: &mut RwTxn, utxo: &Utxo) -> Result<(), LedgerError> {
        self.write_tables()
            .add_to_address_index(wtxn, utxo, &mut || Ok(()))
    }

    /// Remove a UTXO ID from the address index
    fn remove_from_address_index(&self, wtxn: &mut RwTxn, utxo: &Utxo) -> Result<(), LedgerError> {
        let target_key = &utxo.output.target_key;

        // Get existing IDs
        let existing = match self.address_index_db.get(wtxn, target_key.as_slice()) {
            Ok(Some(bytes)) => bytes.to_vec(),
            Ok(None) => return Ok(()), // Nothing to remove
            Err(e) => {
                return Err(LedgerError::Database(format!(
                    "Failed to get address index: {}",
                    e
                )))
            }
        };

        // Filter out the removed UTXO ID
        let utxo_id_bytes = utxo.id.to_bytes();
        let filtered: Vec<u8> = existing
            .chunks(36)
            .filter(|chunk| chunk != &utxo_id_bytes)
            .flat_map(|chunk| chunk.iter().copied())
            .collect();

        if filtered.is_empty() {
            // No more UTXOs for this target key, remove the entry
            let _ = self.address_index_db.delete(wtxn, target_key.as_slice());
        } else {
            self.address_index_db
                .put(wtxn, target_key.as_slice(), &filtered)
                .map_err(|e| {
                    LedgerError::Database(format!("Failed to put address index: {}", e))
                })?;
        }

        Ok(())
    }

    /// Verify all signatures in a transaction
    pub fn verify_transaction(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_transaction(self, tx)
    }

    /// Verify every CLSAG ring member of `tx` resolves to a UTXO and matches
    /// the stored output's (target_key, public_key, commitment).
    ///
    /// CLSAG signs over the *claimed* ring data, so without this check a
    /// producer can include ring members with a target_key they control and
    /// an arbitrary amount-commitment: the signature still verifies and the
    /// balance check passes against the fabricated amount, minting value.
    /// Shared by mempool admission and block validation so a valid signature
    /// cannot admit a ring that block application will reject.
    pub(crate) fn verify_ring_members(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_ring_members(self, tx)
    }

    /// C6 (issue #576, H2-B3): reject a transaction whose outputs inflate
    /// cluster-tag mass beyond what its inputs can supply.
    ///
    /// Resolves the transaction's ring members against the committed UTXO set
    /// and applies the conservation-of-mass logic in
    /// [`check_cluster_tag_inheritance`]. Runs after C3
    /// (`verify_ring_members`), which already guarantees every ring member
    /// resolves to a real UTXO; a member that fails to resolve here is simply
    /// skipped (C3 would have aborted the block first). The resolved ring
    /// members are the only deterministic, node-agnostic input set — the real
    /// input is hidden among the decoys — and the real inputs are a subset of
    /// the ring, so this never false-rejects a valid block. See the
    /// determinism note on [`check_cluster_tag_inheritance`].
    ///
    /// Members are grouped **per ring** (#581): the tag-inheritance bound uses
    /// the sum over rings of each ring's per-cluster maximum member mass, so
    /// the input structure must preserve which members belong to which input.
    ///
    /// `height` is the including block's height: it selects the epoch
    /// bridge-import cluster that Rule 2 (#1857) admits as an output-only
    /// cluster.
    #[cfg(test)]
    fn verify_cluster_tag_inheritance(
        &self,
        tx: &BothoTransaction,
        height: u64,
    ) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_cluster_tag_inheritance(self, tx, height)
    }

    /// C8 (issue #831): structural validity of an explicit demurrage-settlement
    /// transaction — the sanctioned wrap on-ramp (#822/#825).
    ///
    /// The *price* of a settlement (the capitalized future demurrage over
    /// `SETTLEMENT_HORIZON_BLOCKS`) is enforced by the consensus fee floor
    /// (`consensus_fee_floor`/`verify_consensus_fee_floor`, C7): a settlement
    /// declares background outputs, so the shared `spend_demurrage_charge`
    /// fires its `capitalized_reset_charge` term — identical to
    /// [`bth_cluster_tax::demurrage_settlement_charge`] — at the ring-floored
    /// input class the spender cannot rewrite. This method enforces the
    /// STRUCTURAL rules so the `settlement` flag certifies exactly what
    /// [`wrap_eligible`] trusts:
    ///
    /// - **Tag-rewrite rule:** every output MUST carry a background
    ///   (`ClusterTagVector::empty`) tag. A settlement reclassifies *all* value
    ///   to factor-1; this is the ONE sanctioned place cluster mass drops to
    ///   background, and it is bounded to a FULL drop — never a partial/cheap
    ///   laundering of provenance, which would leave a wealthy tag on a
    ///   supposedly-settled output.
    /// - **Certified value:** `settled_value == Σ output amounts`. The balance
    ///   equation already bounds the output sum by the resolved input value, so
    ///   this ties the flag's certified figure to the actual reclassified
    ///   value.
    ///
    /// Non-settlement transactions return `Ok(())` unchanged. Pure tag/integer
    /// comparison — no node-local state — so proposer and validator agree.
    #[cfg(test)]
    fn verify_settlement(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_settlement(self, tx)
    }

    /// H1-B4 (issue #578, design #574): reject a transfer tx whose `fee` is
    /// below the deterministic consensus fee floor.
    ///
    /// The floor mirrors the mempool's per-tx minimum-fee computation
    /// (`Mempool::validate_transaction`) EXACTLY, minus the one
    /// non-deterministic term:
    ///
    /// ```text
    /// consensus_floor(tx) = base_minimum_fee(tx_size, num_outputs, num_memos,
    ///                                        cluster_wealth,  // NO congestion
    ///                                        CONSENSUS_FEE_BASE)
    ///                     + spend_demurrage_charge(output_sum,
    ///                                        floored_factor,  // composed input floor
    ///                                        claimed_factor,  // declared output
    ///                                        ring_elapsed_quantile@max,
    ///                                        rate_bps(height), blocks_per_year)
    /// require: tx.fee >= consensus_floor(tx)
    /// ```
    ///
    /// where `spend_demurrage_charge = max(accrued_to_date, capitalized_reset)`
    /// (issue #925): the capitalized term prices a genuine class downgrade
    /// (`claimed_factor < floored_factor`) at capitalized future demurrage over
    /// the shared `SETTLEMENT_HORIZON_BLOCKS`, closing the #834
    /// background-reset leak. It is zero for in-class and
    /// background→background spends, so it only ever raises the floor on an
    /// actual downgrade.
    ///
    /// # Why this is a pure function of block + chain state (design #574 Q5)
    ///
    /// - `tx_size`/`num_outputs`/`num_memos`/`output_sum` come straight off the
    ///   transaction.
    /// - The fee base is the fixed [`CONSENSUS_FEE_BASE`] constant, NOT the
    ///   mempool's `DynamicFeeBase` (whose node-local f64 EMA must never reach
    ///   consensus — audit cycle 6 M1). Congestion pricing stays a
    ///   mempool-relay-only policy that can only make a node stricter.
    /// - `cluster_wealth` is resolved from the committed per-cluster wealth
    ///   state via [`Ledger::get_cluster_wealth`], fail-closed (a DB error
    ///   propagates as `LedgerError`, never defaults to a lower floor — M7).
    ///   This read happens BEFORE the block's own outputs are applied (they are
    ///   written later in the single `add_block_inner` write txn), so the
    ///   proposer and every validator see the identical pre-block state.
    /// - The demurrage clock uses `ring_elapsed_quantile@max` over the ring
    ///   members' public `(value, created_at)` — an unweighted order statistic,
    ///   value-independent, so fresh high-value decoys cannot dilute it to zero
    ///   (H2/B1). The factor is floored at the ring floor (B2,
    ///   [`Ledger::ring_floored_factor`]; since protocol 10.0.0 the per-input
    ///   max over amount-matched members, #1686) so background-tagged outputs
    ///   cannot escape a wealthy ring's demurrage.
    /// - `rate_bps(height)` and `blocks_per_year` come from
    ///   [`crate::monetary::mainnet_policy`], evaluated at `block_height` (the
    ///   height being applied), identical on every node.
    ///
    /// All arithmetic is integer-only; the only maps used are the `BTreeMap`
    /// inside the reused helpers. No `HashMap`/`HashSet` iteration order feeds
    /// a consensus value. Applies from genesis (height 0) — no soft
    /// activation-height ramp inside the consensus path.
    ///
    /// Returns `Ok(())` when `tx.fee >= floor`,
    /// `Err(LedgerError::InvalidBlock)` when under-fee, and propagates
    /// `LedgerError::Database` on a ledger read error (fail-closed).
    #[cfg(test)]
    fn verify_consensus_fee_floor(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_consensus_fee_floor(self, tx, block_height)
    }

    /// Test-only entry point to the private block-validity gate
    /// [`Ledger::verify_consensus_fee_floor`], so tests in sibling modules
    /// (e.g. the mempool relay-only-tightening invariant, issue #579) can
    /// exercise the real consensus acceptance path rather than re-deriving it.
    #[cfg(test)]
    pub fn verify_consensus_fee_floor_for_test(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<(), LedgerError> {
        self.verify_consensus_fee_floor(tx, block_height)
    }

    /// Compute the deterministic consensus fee floor for a transfer tx.
    ///
    /// Split out from [`Ledger::verify_consensus_fee_floor`] so tests (and any
    /// independent recomputation) can assert the floor is a pure function of
    /// the block plus chain state. See that method for the full determinism
    /// contract.
    pub fn consensus_fee_floor(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<u64, LedgerError> {
        validation::ValidationReads::consensus_fee_floor(self, tx, block_height)
    }

    /// The fee floor for `tx` included at `block_height`, with the size term
    /// priced at `fee_base` picocredits per byte (#2001).
    ///
    /// `fee_base == CONSENSUS_FEE_BASE` gives [`Ledger::consensus_fee_floor`];
    /// the mempool's congestion base (`Mempool::relay_fee_base`) gives the
    /// relay admission minimum. RPC `estimateFee` quotes wallet drafts through
    /// it, so wallets are priced by the same function block validation uses.
    pub fn fee_floor_at_base(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
        fee_base: u64,
    ) -> Result<u64, LedgerError> {
        validation::ValidationReads::fee_floor_at_base(self, tx, block_height, fee_base)
    }

    /// Effective cluster wealth from a transaction's output tags, weighted
    /// against the committed global per-cluster wealth.
    ///
    /// This is the single implementation shared by consensus
    /// (`consensus_fee_floor`) and mempool admission (`mempool.rs`
    /// `effective_cluster_wealth_from_outputs` delegates here, #1876), so relay
    /// and consensus compute the identical claimed wealth. Per-cluster wealth
    /// is read through [`Ledger::get_cluster_wealth`], **fail-closed**: a DB
    /// read error propagates as `LedgerError` rather than defaulting a cluster
    /// to zero wealth (which would lower the progressive fee/factor — the M7
    /// fail-open bug). `effective_wealth = floor(Σ_outputs Σ_tags
    /// (floor(value·weight/SCALE)·W_global) / Σ_outputs value)`, computed
    /// exactly with a 256-bit numerator (`bth_cluster_tax::wide::WeightedMean`,
    /// protocol 9.0.0) and clamped at u128::MAX only at the end; background
    /// (untagged) value contributes zero. Pure integer arithmetic; no float, no
    /// HashMap iteration into the result.
    pub fn effective_cluster_wealth_from_outputs(
        &self,
        outputs: &[TxOutput],
    ) -> Result<u128, LedgerError> {
        validation::ValidationReads::effective_cluster_wealth_from_outputs(self, outputs)
    }

    /// The bridge-import factor floor implied by a transaction's OUTPUT tags
    /// (ADR 0007, #938).
    ///
    /// Returns a value-weighted blend, in FACTOR_SCALE units, of the
    /// bridge-import floor `F` on the value tagged to recorded import clusters
    /// and background `1×` on the rest:
    ///
    /// ```text
    /// import_floor = Σ_outputs Σ_import-tags (value·weight/SCALE)·F
    ///              + (Σ_outputs value − import-tagged value)·1×
    ///              ────────────────────────────────────────────────
    ///                              Σ_outputs value
    /// ```
    ///
    /// This mirrors the calibration sim's value-weighted `effective_factor`
    /// blend (`simulation::bridge_import_sweep`): a coin that is 100% import-
    /// tagged floors at exactly `F`; a coin whose import weight has blended
    /// down through domestic spends floors proportionally lower, decaying
    /// to `1×` as the import weight reaches zero (decay-by-circulation, ADR
    /// 0007 §4). A tx with no import-tagged value returns `1×`
    /// (FACTOR_SCALE), a no-op against the `max` at the call site.
    /// Membership is the recorded-import-cluster set
    /// (`is_bridge_import_cluster`), fail-closed on DB error.
    ///
    /// Pure integer u128 accumulation; no float. `TAG_WEIGHT_SCALE` weights and
    /// `FACTOR_SCALE` factors compose exactly.
    pub fn import_floor_factor_from_outputs(
        &self,
        outputs: &[TxOutput],
    ) -> Result<u64, LedgerError> {
        validation::ValidationReads::import_floor_factor_from_outputs(self, outputs)
    }

    /// The bridge-import factor floor read from a transaction's INPUTS
    /// (protocol 10.0.0, #1687): each input's pseudo-output amount at the
    /// largest import share among its spend candidates (the ring members of
    /// that amount). The consensus fee floor takes the `max` of this and
    /// [`Self::import_floor_factor_from_outputs`]; mempool admission calls the
    /// same function, so relay and consensus agree.
    pub fn import_floor_factor_from_inputs(
        &self,
        tx: &BothoTransaction,
    ) -> Result<u64, LedgerError> {
        validation::ValidationReads::import_floor_factor_from_inputs(self, tx)
    }

    /// The retained-weight floor (protocol 10.0.0, #1687): reject an ordinary
    /// transfer whose outputs keep less than 95% of a cluster weight every
    /// spend candidate of a ring carries. Shared by block validation,
    /// `verify_transfer_for_block` (SCP, block builder) and mempool admission.
    pub fn verify_cluster_tag_retention(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        validation::ValidationReads::verify_cluster_tag_retention(self, tx)
    }

    // ========================================================================
    // Key Image Tracking (for Ring Signature Double-Spend Prevention)
    // ========================================================================

    /// Check if a key image has already been spent.
    pub fn is_key_image_spent(&self, key_image: &[u8; 32]) -> Result<Option<u64>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        match self.key_images_db.get(&rtxn, key_image.as_slice()) {
            Ok(Some(bytes)) if bytes.len() == 8 => {
                let height = u64::from_le_bytes(bytes.try_into().unwrap());
                Ok(Some(height))
            }
            Ok(_) => Ok(None),
            Err(e) => Err(LedgerError::Database(format!(
                "Failed to get key image: {}",
                e
            ))),
        }
    }

    /// Record a key image as spent at the given block height.
    pub fn record_key_image(
        &self,
        wtxn: &mut RwTxn,
        key_image: &[u8; 32],
        height: u64,
    ) -> Result<(), LedgerError> {
        self.write_tables()
            .record_key_image(wtxn, key_image, height, &mut || Ok(()))
    }

    /// Test-only helper: record a key image as spent at the given height in a
    /// self-contained write transaction. Lets tests in sibling modules (e.g.
    /// the RPC layer's `chain_areKeyImagesSpent` test) seed the double-spend
    /// set without reaching into the private LMDB environment.
    #[cfg(test)]
    pub fn record_key_image_for_test(
        &self,
        key_image: &[u8; 32],
        height: u64,
    ) -> Result<(), LedgerError> {
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;
        self.record_key_image(&mut wtxn, key_image, height)?;
        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;
        Ok(())
    }

    /// Only the first indexed outpoint is resolved by ring validation. Legacy
    /// lottery payouts reuse the winner's target key, so later aliases must
    /// never enter a decoy pool, even when the original is outside its age
    /// band.
    fn is_canonical_decoy(&self, rtxn: &heed::RoTxn, utxo: &Utxo) -> Result<bool, LedgerError> {
        let ids = self
            .address_index_db
            .get(rtxn, utxo.output.target_key.as_slice())
            .map_err(|error| {
                LedgerError::Database(format!("Failed to read decoy address index: {}", error))
            })?;
        match ids {
            Some(ids) if ids.is_empty() || ids.len() % 36 != 0 => Err(LedgerError::Database(
                "Malformed target-key UTXO index".to_string(),
            )),
            Some(ids) => Ok(ids[..36] == utxo.id.to_bytes()),
            None => Ok(false),
        }
    }

    /// Get a random sample of UTXOs for use as decoys in ring signatures.
    pub fn get_decoy_outputs(
        &self,
        count: usize,
        exclude: &[[u8; 32]], // target_keys to exclude
        min_confirmations: u64,
    ) -> Result<Vec<TxOutput>, LedgerError> {
        use rand::seq::SliceRandom;

        let state = self.get_chain_state()?;
        let max_height = state.height.saturating_sub(min_confirmations);

        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        // Collect all eligible UTXOs
        let mut candidates: Vec<TxOutput> = Vec::new();

        // Iterate over all UTXOs
        let iter = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;

        for result in iter {
            if let Ok((_, value)) = result {
                if let Ok(utxo) = bincode::deserialize::<Utxo>(value) {
                    // Check confirmations
                    if utxo.created_at <= max_height {
                        // Check exclusion list
                        if !exclude.contains(&utxo.output.target_key)
                            && self.is_canonical_decoy(&rtxn, &utxo)?
                        {
                            candidates.push(utxo.output);
                        }
                    }
                }
            }
        }

        // Randomly sample from candidates
        let mut rng = rand::rng();
        candidates.shuffle(&mut rng);
        candidates.truncate(count);

        Ok(candidates)
    }

    /// Get decoys using OSPEAD-style gamma-weighted selection.
    ///
    /// This method selects decoys to match expected spend age patterns, making
    /// it harder for observers to distinguish real spends from decoys based
    /// on output age. Uses a gamma distribution to model real-world
    /// spending behavior.
    ///
    /// # Arguments
    /// * `count` - Number of decoys to select
    /// * `exclude` - Target keys to exclude (the real inputs)
    /// * `min_confirmations` - Minimum block confirmations required
    /// * `selector` - Optional custom gamma selector (uses default if None)
    ///
    /// # Returns
    /// Selected decoys weighted by age distribution
    pub fn get_decoy_outputs_ospead<R: Rng>(
        &self,
        count: usize,
        exclude: &[[u8; 32]],
        min_confirmations: u64,
        selector: Option<&GammaDecoySelector>,
        rng: &mut R,
    ) -> Result<Vec<TxOutput>, LedgerError> {
        let state = self.get_chain_state()?;
        let current_height = state.height;
        let max_height = current_height.saturating_sub(min_confirmations);

        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        // Collect all eligible UTXOs with age information
        let mut candidates: Vec<OutputCandidate> = Vec::new();

        let iter = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;

        for result in iter {
            if let Ok((_, value)) = result {
                if let Ok(utxo) = bincode::deserialize::<Utxo>(value) {
                    // Check confirmations
                    if utxo.created_at <= max_height {
                        // Check exclusion list
                        if !exclude.contains(&utxo.output.target_key)
                            && self.is_canonical_decoy(&rtxn, &utxo)?
                        {
                            candidates.push(OutputCandidate::from_utxo(&utxo, current_height));
                        }
                    }
                }
            }
        }

        // Use provided selector or create default
        let default_selector = GammaDecoySelector::new();
        let selector = selector.unwrap_or(&default_selector);

        // Use OSPEAD selection
        selector
            .select_decoys(&candidates, count, exclude, current_height, rng)
            .map_err(|e| match e {
                DecoySelectionError::InsufficientCandidates {
                    required,
                    available,
                } => LedgerError::InsufficientDecoys {
                    required,
                    available,
                },
                DecoySelectionError::InvalidDistribution => {
                    LedgerError::InvalidBlock("Invalid gamma distribution parameters".to_string())
                }
            })
    }

    /// Get decoys using OSPEAD selection, targeting specific ages for better
    /// anonymity.
    ///
    /// This version samples decoy ages based on the gamma distribution, then
    /// finds outputs that best match those ages. This creates rings where
    /// the age distribution matches expected real spending patterns.
    ///
    /// # Arguments
    /// * `count` - Number of decoys to select
    /// * `exclude` - Target keys to exclude
    /// * `min_confirmations` - Minimum block confirmations
    /// * `real_input_age` - Age in blocks of the real input being spent
    /// * `selector` - Optional custom gamma selector
    ///
    /// # Returns
    /// Selected decoys with age distribution matching spend patterns
    pub fn get_decoy_outputs_for_input<R: Rng>(
        &self,
        count: usize,
        exclude: &[[u8; 32]],
        min_confirmations: u64,
        real_input_age: u64,
        selector: Option<&GammaDecoySelector>,
        rng: &mut R,
    ) -> Result<Vec<TxOutput>, LedgerError> {
        let state = self.get_chain_state()?;
        let current_height = state.height;
        let max_height = current_height.saturating_sub(min_confirmations);

        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        let mut candidates: Vec<OutputCandidate> = Vec::new();

        let iter = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;

        for result in iter {
            if let Ok((_, value)) = result {
                if let Ok(utxo) = bincode::deserialize::<Utxo>(value) {
                    if utxo.created_at <= max_height {
                        if !exclude.contains(&utxo.output.target_key)
                            && self.is_canonical_decoy(&rtxn, &utxo)?
                        {
                            candidates.push(OutputCandidate::from_utxo(&utxo, current_height));
                        }
                    }
                }
            }
        }

        let default_selector = GammaDecoySelector::new();
        let selector = selector.unwrap_or(&default_selector);

        selector
            .select_decoys_for_input(&candidates, count, exclude, real_input_age, rng)
            .map_err(|e| match e {
                DecoySelectionError::InsufficientCandidates {
                    required,
                    available,
                } => LedgerError::InsufficientDecoys {
                    required,
                    available,
                },
                DecoySelectionError::InvalidDistribution => {
                    LedgerError::InvalidBlock("Invalid gamma distribution parameters".to_string())
                }
            })
    }

    /// Calculate effective anonymity for a ring given member ages.
    ///
    /// Returns a value between 1 (no privacy) and ring_size (perfect privacy).
    /// A value of 10+ with ring size 20 indicates good anonymity (1-in-10 or
    /// better).
    pub fn effective_anonymity(ring_ages: &[u64], selector: Option<&GammaDecoySelector>) -> f64 {
        let default_selector = GammaDecoySelector::new();
        let selector = selector.unwrap_or(&default_selector);
        selector.effective_anonymity(ring_ages)
    }

    // ========================================================================
    // Transaction Index (for Exchange Integration)
    // ========================================================================

    /// Add a transaction to the index.
    #[cfg(test)]
    fn add_tx_to_index(
        &self,
        wtxn: &mut RwTxn,
        tx_hash: &[u8; 32],
        block_height: u64,
        tx_index: u32,
    ) -> Result<(), LedgerError> {
        self.write_tables()
            .add_tx_to_index(wtxn, tx_hash, block_height, tx_index, &mut || Ok(()))
    }

    /// Get the location of a transaction by its hash.
    ///
    /// Returns `Ok(Some(TxLocation))` if found, `Ok(None)` if not found.
    pub fn get_transaction_location(
        &self,
        tx_hash: &[u8; 32],
    ) -> Result<Option<TxLocation>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        match self.tx_index_db.get(&rtxn, tx_hash.as_slice()) {
            Ok(Some(bytes)) if bytes.len() == 12 => {
                let block_height = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                let tx_index = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
                Ok(Some(TxLocation {
                    block_height,
                    tx_index,
                }))
            }
            Ok(_) => Ok(None),
            Err(e) => Err(LedgerError::Database(format!(
                "Failed to get tx location: {}",
                e
            ))),
        }
    }

    /// Get a transaction by its hash.
    ///
    /// Returns the transaction along with its block height and confirmation
    /// count.
    pub fn get_transaction(
        &self,
        tx_hash: &[u8; 32],
    ) -> Result<Option<(BothoTransaction, u64, u64)>, LedgerError> {
        // Look up location in index
        let location = match self.get_transaction_location(tx_hash)? {
            Some(loc) => loc,
            None => return Ok(None),
        };

        // Get the block
        let block = self.get_block(location.block_height)?;

        // Get the transaction from the block
        let tx = block
            .transactions
            .get(location.tx_index as usize)
            .ok_or_else(|| LedgerError::Database("Transaction index out of bounds".to_string()))?;

        // Calculate confirmations
        let chain_state = self.get_chain_state()?;
        let confirmations = chain_state.height.saturating_sub(location.block_height) + 1;

        Ok(Some((tx.clone(), location.block_height, confirmations)))
    }

    /// Get the confirmation count for a transaction.
    ///
    /// Returns `Ok(Some(confirmations))` if found, `Ok(None)` if not found.
    /// Confirmations = current_height - tx_block_height + 1
    pub fn get_transaction_confirmations(
        &self,
        tx_hash: &[u8; 32],
    ) -> Result<Option<u64>, LedgerError> {
        let location = match self.get_transaction_location(tx_hash)? {
            Some(loc) => loc,
            None => return Ok(None),
        };

        let chain_state = self.get_chain_state()?;
        let confirmations = chain_state.height.saturating_sub(location.block_height) + 1;
        Ok(Some(confirmations))
    }

    // ========================================================================
    // Cluster Wealth Tracking (for Progressive Fees)
    // ========================================================================
    //
    // # Privacy Implications
    //
    // Cluster wealth tracking enables progressive transaction fees but has privacy
    // considerations that users should understand:
    //
    // 1. **Cluster IDs are public**: Each transaction output has visible cluster
    //    tags that show what fraction of its value traces back to each cluster
    //    origin. This is inherent to the progressive fee design and visible
    //    on-chain.
    //
    // 2. **Wealth is observable**: Anyone can query cluster wealth from the public
    //    UTXO set. This reveals aggregate wealth concentrations but NOT individual
    //    wallet balances (UTXOs are stealth addresses).
    //
    // 3. **Ring signatures protect spending privacy**: While cluster wealth is
    //    visible, ring signatures hide which UTXO was actually spent in a
    //    transaction. The cluster tags on outputs inherit from the hidden real
    //    input's tags.
    //
    // 4. **Approximation due to ring signatures**: Since we cannot know which UTXO
    //    was spent (ring signature privacy), cluster wealth tracking is an
    //    approximation. Spent UTXOs continue contributing until explicitly pruned.
    //
    // 5. **Decay over time**: Cluster tags decay with each transaction (5% by
    //    default), so wealth attribution naturally fades as coins circulate.
    //
    // The progressive fee system intentionally uses visible cluster wealth to
    // ensure that large holders pay proportionally higher fees. This is a
    // design choice that trades some wealth privacy for fairer fee
    // distribution.

    /// Update cluster wealth when a new output is created.
    ///
    /// Adds the output's weighted cluster contributions to the global wealth
    /// tracker.
    #[cfg(test)]
    fn update_cluster_wealth_for_output(
        &self,
        wtxn: &mut RwTxn,
        output: &TxOutput,
    ) -> Result<(), LedgerError> {
        self.write_tables()
            .update_cluster_wealth_for_output(wtxn, output, &mut || Ok(()))
    }

    /// Record any bridge-import cluster tags carried by an output created at
    /// `height` (ADR 0007, #938).
    ///
    /// An output tag is a genuine bridge-import origin iff its cluster id
    /// equals `import_cluster_id(⌊height/K⌋)` — the deterministic epoch key
    /// for the block that creates it. This is the ONLY way a cluster enters
    /// the import set: the derivation is a pure function of the block
    /// height and the tag, so every node records the identical set (no
    /// fork). A domestic mint or ordinary transfer output can only be
    /// recorded here if its randomly- derived tag id collides with this
    /// exact epoch's hash-derived import id (cryptographically negligible),
    /// and even then the id *is* that epoch's import cluster, so treating
    /// it as one is consistent.
    #[cfg(test)]
    fn record_bridge_import_clusters_for_output(
        &self,
        wtxn: &mut RwTxn,
        output: &TxOutput,
        height: u64,
    ) -> Result<(), LedgerError> {
        self.write_tables()
            .record_bridge_import_clusters_for_output(wtxn, output, height, &mut || Ok(()))
    }

    /// Whether `cluster_id` is a recorded bridge-import cluster (ADR 0007).
    ///
    /// Presence-only lookup; fail-closed on DB error (propagates rather than
    /// defaulting to `false`, which would silently drop the ≥F import floor —
    /// the M7 fail-closed discipline).
    pub fn is_bridge_import_cluster(&self, cluster_id: u64) -> Result<bool, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        let key = cluster_id.to_le_bytes();
        match self.bridge_import_clusters_db.get(&rtxn, key.as_slice()) {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(e) => Err(LedgerError::Database(format!(
                "Failed to read bridge-import cluster: {}",
                e
            ))),
        }
    }

    /// Get the total wealth attributed to a specific cluster.
    ///
    /// Returns the sum of (amount × weight / TAG_WEIGHT_SCALE) for all UTXOs
    /// with tags referencing this cluster.
    pub fn get_cluster_wealth(&self, cluster_id: u64) -> Result<u128, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        let cluster_key = cluster_id.to_le_bytes();
        match self.cluster_wealth_db.get(&rtxn, cluster_key.as_slice()) {
            Ok(Some(bytes)) => decode_cluster_wealth(bytes),
            Ok(None) => Ok(0),
            Err(e) => Err(LedgerError::Database(format!(
                "Failed to get cluster wealth: {}",
                e
            ))),
        }
    }

    /// Floor a spender-claimed cluster factor at the ring floor (audit cycle 6
    /// H2, design #574 item B2; protocol 10.0.0 rule, #1686).
    ///
    /// The `claimed_factor` is derived from a transaction's spender-authored
    /// OUTPUT tags, so on its own it is gameable: a wealthy spender can tag
    /// outputs as background (factor 1x) and pay ~zero demurrage. This raises
    /// it to at least the factor the RING MEMBERS' own (public, inherited)
    /// cluster tags imply, which the spender cannot rewrite. The floor can
    /// only ever RAISE the factor; a background ring leaves a 1x claim
    /// unchanged.
    ///
    /// Since protocol 10.0.0 (#1686) the floor is
    /// [`bth_cluster_tax::amount_matched_ring_floor_factor`]: per input the
    /// MAX member wealth over the members whose amount equals the input's
    /// pseudo-output amount (the spend candidates), value-weighted across
    /// inputs by pseudo-output amount, then the curve. Before 10.0.0 it was
    /// the value-weighted mean over every member of every ring, which
    /// spender-chosen high-value decoys diluted.
    ///
    /// Per-cluster wealth is resolved from the ledger **fail-closed**: a DB
    /// read error propagates as `LedgerError` rather than silently
    /// defaulting to zero wealth (which would lower the floor — matching
    /// the M7 fail-closed fix).
    ///
    /// # Arguments
    /// * `claimed_factor` - The cluster factor implied by the spender's output
    ///   tags, in FACTOR_SCALE units.
    /// * `rings` - One entry per input: its `pseudo_output_amount` and the
    ///   resolved `(value, cluster_tags)` of every ring member (public chain
    ///   data).
    /// * `curve` - The progressive cluster factor curve.
    ///
    /// # Returns
    /// `max(claimed_factor, ring floor)` in FACTOR_SCALE units.
    pub fn ring_floored_factor(
        &self,
        claimed_factor: u64,
        rings: &[(u64, &[(u64, &ClusterTagVector)])],
        curve: &bth_cluster_tax::ClusterFactorCurve,
    ) -> Result<u64, LedgerError> {
        let rings: Vec<validation::SpendInputTags> = rings
            .iter()
            .map(|(pseudo, members)| {
                (
                    *pseudo,
                    members
                        .iter()
                        .map(|(amount, tags)| (*amount, validation::tag_pairs(tags)))
                        .collect(),
                )
            })
            .collect();
        validation::ValidationReads::ring_floored_factor(self, claimed_factor, &rings, curve)
    }

    /// [`Self::ring_floored_factor`] over a transaction's inputs, resolved
    /// from the committed UTXO set exactly as `consensus_fee_floor` resolves
    /// them. Mempool admission calls this, so relay and consensus run the
    /// same rule on the same members.
    pub fn ring_floored_factor_for_tx(
        &self,
        claimed_factor: u64,
        tx: &BothoTransaction,
        curve: &bth_cluster_tax::ClusterFactorCurve,
    ) -> Result<u64, LedgerError> {
        validation::ValidationReads::ring_floored_factor_for_tx(self, claimed_factor, tx, curve)
    }

    /// Compute effective cluster wealth for a set of UTXOs identified by
    /// target keys.
    ///
    /// This is the primary method for wallets to estimate their cluster wealth
    /// for fee calculation. For each UTXO, the effective wealth is the UTXO's
    /// tag weights averaged against the GLOBAL per-cluster wealth tracked by
    /// the ledger (background weight contributes zero). The maximum across the
    /// provided UTXOs is returned, since any of them may fund a transaction.
    ///
    /// This matches mempool fee enforcement, which uses global cluster wealth
    /// rather than per-transaction value — splitting funds does not reduce the
    /// fee rate.
    ///
    /// # Arguments
    /// * `target_keys` - Target keys (stealth addresses) identifying the UTXOs
    ///
    /// # Returns
    /// A `ClusterWealthInfo` containing the maximum effective cluster wealth
    /// and a breakdown of global wealth per referenced cluster
    pub fn compute_cluster_wealth_for_utxos(
        &self,
        target_keys: &[[u8; 32]],
    ) -> Result<ClusterWealthInfo, LedgerError> {
        use std::collections::HashMap;

        let mut global_wealths: HashMap<u64, u128> = HashMap::new();
        let mut max_effective_wealth = 0u128;
        let mut total_value = 0u64;
        let mut utxo_count = 0usize;

        for target_key in target_keys {
            if let Some(utxo) = self.get_utxo_by_target_key(target_key)? {
                total_value = total_value.saturating_add(utxo.output.amount);
                utxo_count += 1;

                let mut weighted = bth_cluster_tax::wide::WeightedMean::new();
                for entry in &utxo.output.cluster_tags.entries {
                    let global = match global_wealths.entry(entry.cluster_id.0) {
                        std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            *e.insert(self.get_cluster_wealth(entry.cluster_id.0)?)
                        }
                    };
                    weighted.add_product(u128::from(entry.weight), global);
                }
                // Divide the exact wide sum by full scale: background weight
                // dilutes toward zero, with only the final quotient clamped.
                weighted.add_weight(u128::from(TAG_WEIGHT_SCALE));
                let effective = weighted.floor();
                max_effective_wealth = max_effective_wealth.max(effective);
            }
        }

        let dominant_cluster = global_wealths
            .iter()
            .max_by_key(|(_, &wealth)| wealth)
            .map(|(&id, _)| id);

        Ok(ClusterWealthInfo {
            max_cluster_wealth: max_effective_wealth,
            total_value,
            utxo_count,
            dominant_cluster_id: dominant_cluster,
            cluster_breakdown: global_wealths.into_iter().collect(),
        })
    }

    /// Get all cluster wealth entries for analytics.
    ///
    /// Returns all tracked cluster IDs and their total wealth.
    /// Useful for network-wide wealth distribution analysis.
    pub fn get_all_cluster_wealth(&self) -> Result<Vec<(u64, u128)>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        let mut result = Vec::new();
        let iter = self.cluster_wealth_db.iter(&rtxn).map_err(|e| {
            LedgerError::Database(format!("Failed to iterate cluster wealth: {}", e))
        })?;

        for item in iter {
            if let Ok((key, value)) = item {
                if key.len() == 8 {
                    let cluster_id = u64::from_le_bytes(key.try_into().unwrap());
                    // 16-byte LE u128, reject-legacy (fail closed on wrong width).
                    let wealth = decode_cluster_wealth(value)?;
                    result.push((cluster_id, wealth));
                }
            }
        }

        Ok(result)
    }

    /// Rebuild cluster wealth index from UTXO set.
    ///
    /// Scans all UTXOs and rebuilds the cluster wealth index from scratch.
    /// Useful for database repair or migration.
    pub fn rebuild_cluster_wealth_index(&self) -> Result<usize, LedgerError> {
        use std::collections::HashMap;

        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;

        // First pass: compute wealth from all UTXOs, and reconstruct the
        // bridge-import cluster set (ADR 0007, #938) from each UTXO's
        // `created_at` height — an output tag is an import origin iff its id
        // equals `import_cluster_id(⌊created_at/K⌋)`, exactly the incremental
        // `record_bridge_import_clusters_for_output` rule, so the rebuilt set is
        // byte-identical.
        let mut cluster_wealths: HashMap<u64, u128> = HashMap::new();
        let mut import_clusters: std::collections::HashSet<u64> = std::collections::HashSet::new();
        let iter = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to iterate UTXOs: {}", e)))?;

        for item in iter {
            if let Ok((_, value)) = item {
                if let Ok(utxo) = bincode::deserialize::<Utxo>(value) {
                    let epoch_import_id =
                        bth_cluster_tax::import_cluster_id_for_height(utxo.created_at).0;
                    for entry in &utxo.output.cluster_tags.entries {
                        // Full u128 contribution (no down-cast), matching the
                        // incremental path exactly at the new width.
                        let contribution = (utxo.output.amount as u128) * (entry.weight as u128)
                            / (TAG_WEIGHT_SCALE as u128);
                        // Saturating add for determinism parity with the
                        // incremental path (`update_cluster_wealth_for_output`),
                        // which uses `saturating_add`. A rebuilt node must
                        // produce byte-identical cluster wealth to an
                        // incrementally-accumulated one, since progressive-fee /
                        // demurrage inputs read `cluster_wealth_db`. See #604.
                        let e = cluster_wealths.entry(entry.cluster_id.0).or_insert(0u128);
                        *e = e.saturating_add(contribution);

                        if entry.cluster_id.0 == epoch_import_id {
                            import_clusters.insert(epoch_import_id);
                        }
                    }
                }
            }
        }
        drop(rtxn);

        // Second pass: write to database
        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;

        // Clear existing
        self.cluster_wealth_db
            .clear(&mut wtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to clear cluster wealth: {}", e)))?;
        self.bridge_import_clusters_db
            .clear(&mut wtxn)
            .map_err(|e| {
                LedgerError::Database(format!("Failed to clear bridge-import clusters: {}", e))
            })?;

        // Write new values
        for (cluster_id, wealth) in &cluster_wealths {
            self.cluster_wealth_db
                .put(&mut wtxn, &cluster_id.to_le_bytes(), &wealth.to_le_bytes())
                .map_err(|e| {
                    LedgerError::Database(format!("Failed to write cluster wealth: {}", e))
                })?;
        }
        for cluster_id in &import_clusters {
            self.bridge_import_clusters_db
                .put(&mut wtxn, &cluster_id.to_le_bytes(), &[])
                .map_err(|e| {
                    LedgerError::Database(format!("Failed to write bridge-import cluster: {}", e))
                })?;
        }

        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;

        Ok(cluster_wealths.len())
    }

    // ========================================================================
    // Snapshot Support
    // ========================================================================

    /// Create a versioned V2 UTXO snapshot at the current chain height.
    ///
    /// Captures the UTXO set with every output's derivation context, the key
    /// images, cluster wealth, bridge-import clusters, lottery pool, chain
    /// state and the tip block, all from one LMDB read transaction, bound to
    /// the genesis and tip hashes (#1646). Reads are strict: a missing or
    /// corrupt row is an error, never skipped.
    pub fn create_snapshot(&self) -> Result<super::UtxoSnapshotV2, LedgerError> {
        self.create_snapshot_v2()
    }

    /// Load ledger state from a verified V2 snapshot.
    ///
    /// The target must be a genesis-only `botho.ledger.2` ledger with the
    /// snapshot's genesis. The snapshot is fully verified (commitment, every
    /// section root, the context/UTXO bijection, each context against its
    /// output, the tip block against `block_hash`) before the single write
    /// transaction; any failure leaves the ledger untouched. V1 snapshots
    /// cannot be passed here (they carry no derivation contexts) and are
    /// refused by [`Ledger::load_snapshot_from_file`].
    ///
    /// # Arguments
    ///
    /// * `snapshot` - The snapshot to load
    /// * `expected_block_hash` - Optional tip hash to verify against
    ///
    /// # Returns
    ///
    /// The number of UTXOs loaded.
    pub fn load_from_snapshot(
        &self,
        snapshot: &super::UtxoSnapshotV2,
        expected_block_hash: Option<&[u8; 32]>,
    ) -> Result<usize, LedgerError> {
        self.load_snapshot_v2(snapshot, expected_block_hash)
    }

    /// TEST/FIXTURE SEEDING ONLY: not a sync path and not validation.
    ///
    /// Replaces the UTXO/key-image/cluster-wealth state with `snapshot`'s
    /// rows exactly as the former V1 loader did, and additionally writes a
    /// `Direct` derivation context for every seeded output so strict V2 reads
    /// stay consistent. Fixture outputs are asserted, not proven, to be
    /// direct; never call this on operator data (it is what the fail-closed
    /// [`Ledger::load_from_snapshot`] refuses to do). Public only because
    /// integration tests and dependent crates' tests seed ledgers with it;
    /// compiled only for this crate's unit tests or with the non-default
    /// `test-fixtures` feature, so production builds cannot reach it.
    #[cfg(any(test, feature = "test-fixtures"))]
    #[doc(hidden)]
    pub fn seed_fixture_snapshot_unvalidated(
        &self,
        snapshot: &super::UtxoSnapshot,
    ) -> Result<usize, LedgerError> {
        self.load_snapshot_rows(snapshot, None, true)
    }

    /// TEST/FUZZ ONLY: every persisted UTXO, strictly decoded (corruption is
    /// an error, never a skipped row). Replaces the fuzz target's former use of
    /// [`Ledger::create_snapshot`] for supply-conservation sums. Gated like
    /// [`Ledger::seed_fixture_snapshot_unvalidated`].
    #[cfg(any(test, feature = "test-fixtures"))]
    #[doc(hidden)]
    pub fn fixture_utxos(&self) -> Result<Vec<Utxo>, LedgerError> {
        let rtxn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        let rows = self
            .utxo_db
            .iter(&rtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to iterate UTXOs: {}", e)))?;
        let mut utxos = Vec::new();
        for row in rows {
            let (_, value) = row.map_err(|e| LedgerError::Database(e.to_string()))?;
            utxos.push(super::experimental::decode(value)?);
        }
        Ok(utxos)
    }

    /// TEST/FIXTURE ONLY: the persisted output and its committed derivation
    /// context (`base_index` = ORIGINAL index, `tweak` = cumulative V2 payout
    /// tweak), read strictly. Lets integration tests compare contexts across
    /// nodes and replicas (#1640). Gated like
    /// [`Ledger::seed_fixture_snapshot_unvalidated`]; the public RPC-facing
    /// accessor is P4's (#1641) `get_output_derivation_context`.
    #[cfg(any(test, feature = "test-fixtures"))]
    #[doc(hidden)]
    pub fn fixture_derivation_context(
        &self,
        id: &UtxoId,
    ) -> Result<(Utxo, bth_transaction_clsag::lottery_v2::Context), LedgerError> {
        self.spend_recovery_context(id)
    }

    /// Former V1 snapshot loader body, now used only by the fixture seeder.
    /// `direct_contexts` additionally rewrites the derivation-context table
    /// with one `Direct` row per UTXO.
    #[cfg(any(test, feature = "test-fixtures"))]
    fn load_snapshot_rows(
        &self,
        snapshot: &super::UtxoSnapshot,
        expected_block_hash: Option<&[u8; 32]>,
        direct_contexts: bool,
    ) -> Result<usize, LedgerError> {
        // Verify snapshot integrity
        snapshot.verify().map_err(|e| {
            LedgerError::InvalidBlock(format!("Snapshot verification failed: {}", e))
        })?;

        // Verify block hash if provided
        if let Some(expected) = expected_block_hash {
            if &snapshot.block_hash != expected {
                return Err(LedgerError::InvalidBlock("Block hash mismatch".to_string()));
            }
        }

        info!(
            height = snapshot.height,
            utxo_count = snapshot.utxo_count,
            key_image_count = snapshot.key_image_count,
            "Loading ledger from snapshot"
        );

        // Extract data from snapshot
        let utxos = snapshot
            .get_utxos()
            .map_err(|e| LedgerError::Serialization(e.to_string()))?;
        let key_images = snapshot
            .get_key_images()
            .map_err(|e| LedgerError::Serialization(e.to_string()))?;
        let cluster_wealth = snapshot
            .get_cluster_wealth()
            .map_err(|e| LedgerError::Serialization(e.to_string()))?;

        let mut wtxn = self
            .env
            .write_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start write txn: {}", e)))?;

        // Clear existing data
        self.utxo_db
            .clear(&mut wtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to clear UTXO db: {}", e)))?;
        self.key_images_db
            .clear(&mut wtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to clear key images db: {}", e)))?;
        self.address_index_db
            .clear(&mut wtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to clear address index: {}", e)))?;
        self.cluster_wealth_db
            .clear(&mut wtxn)
            .map_err(|e| LedgerError::Database(format!("Failed to clear cluster wealth: {}", e)))?;
        if direct_contexts {
            self.contexts_db.clear(&mut wtxn).map_err(|e| {
                LedgerError::Database(format!("Failed to clear derivation contexts: {}", e))
            })?;
        }

        // Load UTXOs
        let utxo_count = utxos.len();
        for utxo in utxos {
            let utxo_bytes =
                bincode::serialize(&utxo).map_err(|e| LedgerError::Serialization(e.to_string()))?;
            self.utxo_db
                .put(&mut wtxn, &utxo.id.to_bytes(), &utxo_bytes)
                .map_err(|e| LedgerError::Database(format!("Failed to put UTXO: {}", e)))?;

            // Rebuild address index
            self.add_to_address_index(&mut wtxn, &utxo)?;
            if direct_contexts {
                let context = super::lottery_v2::StoredContext::Direct {
                    height: utxo.created_at,
                    base_index: utxo.id.output_index,
                };
                self.contexts_db
                    .put(&mut wtxn, &utxo.id.to_bytes(), &context.encode()?)
                    .map_err(|e| LedgerError::Database(format!("Failed to put context: {}", e)))?;
            }
        }

        // Load key images
        for (ki, height) in key_images {
            self.key_images_db
                .put(&mut wtxn, &ki, &height.to_le_bytes())
                .map_err(|e| LedgerError::Database(format!("Failed to put key image: {}", e)))?;
        }

        // Load cluster wealth
        for (cluster_id, wealth) in cluster_wealth {
            self.cluster_wealth_db
                .put(&mut wtxn, &cluster_id.to_le_bytes(), &wealth.to_le_bytes())
                .map_err(|e| {
                    LedgerError::Database(format!("Failed to put cluster wealth: {}", e))
                })?;
        }

        // Update metadata
        self.meta_db
            .put(
                &mut wtxn,
                META_HEIGHT,
                &snapshot.chain_state.height.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put height: {}", e)))?;
        // FIXTURE ONLY: the V2 lottery seed (#1676) reads the committed tip
        // header strictly (its RandomX output seeds the next draw), and a V1
        // snapshot carries no block. Above genesis, persist a synthetic tip
        // header naming the snapshot block hash as its parent, and make it the
        // tip, so the fixture ledger has a strict, self-consistent tip.
        let tip_hash = if snapshot.chain_state.height > 0 {
            let mut tip = Block::genesis();
            tip.header.height = snapshot.chain_state.height;
            tip.header.prev_block_hash = snapshot.block_hash;
            tip.minting_tx.block_height = snapshot.chain_state.height;
            tip.minting_tx.prev_block_hash = snapshot.block_hash;
            let bytes =
                bincode::serialize(&tip).map_err(|e| LedgerError::Serialization(e.to_string()))?;
            self.blocks_db
                .put(&mut wtxn, &snapshot.chain_state.height, &bytes)
                .map_err(|e| LedgerError::Database(format!("Failed to put tip block: {}", e)))?;
            tip.hash()
        } else {
            snapshot.block_hash
        };
        self.meta_db
            .put(&mut wtxn, META_TIP_HASH, &tip_hash)
            .map_err(|e| LedgerError::Database(format!("Failed to put tip_hash: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_TOTAL_MINED,
                &snapshot.chain_state.total_mined.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put total_mined: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_FEES_BURNED,
                &snapshot.chain_state.total_fees_burned.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put fees_burned: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_DIFFICULTY,
                &snapshot.chain_state.difficulty.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put difficulty: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_TOTAL_TX,
                &snapshot.chain_state.total_tx.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put total_tx: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_EPOCH_TX,
                &snapshot.chain_state.epoch_tx.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_tx: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_EPOCH_EMISSION,
                &snapshot.chain_state.epoch_emission.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_emission: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_EPOCH_BURNS,
                &snapshot.chain_state.epoch_burns.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put epoch_burns: {}", e)))?;
        self.meta_db
            .put(
                &mut wtxn,
                META_CURRENT_REWARD,
                &snapshot.chain_state.current_reward.to_le_bytes(),
            )
            .map_err(|e| LedgerError::Database(format!("Failed to put current_reward: {}", e)))?;
        if direct_contexts {
            // FIXTURE ONLY: a V1 snapshot carries no lottery pool, and the
            // strict V2 pre-state (#1640) refuses a missing pool above
            // genesis. The fixture asserts an empty carryover pool.
            self.meta_db
                .put(&mut wtxn, META_LOTTERY_POOL, &0u128.to_le_bytes())
                .map_err(|e| LedgerError::Database(format!("Failed to put lottery pool: {}", e)))?;
        }

        wtxn.commit()
            .map_err(|e| LedgerError::Database(format!("Failed to commit: {}", e)))?;

        info!(utxo_count = utxo_count, "Snapshot loaded successfully");

        Ok(utxo_count)
    }

    /// Write a snapshot to a file.
    pub fn write_snapshot_to_file(&self, path: &std::path::Path) -> Result<u64, LedgerError> {
        let snapshot = self.create_snapshot()?;

        let file = std::fs::File::create(path)
            .map_err(|e| LedgerError::Database(format!("Failed to create file: {}", e)))?;

        let mut writer = std::io::BufWriter::new(file);
        snapshot
            .write_to(&mut writer)
            .map_err(|e| LedgerError::Serialization(e.to_string()))?;

        let size = writer
            .into_inner()
            .map_err(|e| LedgerError::Database(format!("Failed to flush: {}", e)))?
            .metadata()
            .map_err(|e| LedgerError::Database(format!("Failed to get metadata: {}", e)))?
            .len();

        info!(
            path = %path.display(),
            size_bytes = size,
            "Snapshot written to file"
        );

        Ok(size)
    }

    /// Load a V2 snapshot from a file (see [`Ledger::load_from_snapshot`]).
    ///
    /// A V1 file (`BTHSNAP\x01`) is refused with
    /// [`LedgerError::UnsupportedSchema`] after reading only its magic bytes;
    /// a truncated or otherwise malformed file is a serialization error.
    pub fn load_snapshot_from_file(
        &self,
        path: &std::path::Path,
        expected_block_hash: Option<&[u8; 32]>,
    ) -> Result<usize, LedgerError> {
        let snapshot = Self::read_snapshot_file(path)?;
        self.load_snapshot_v2(&snapshot, expected_block_hash)
    }

    // ========================================================================
    // Lottery Candidate Selection (Block Production AND Validation)
    // ========================================================================

    /// Get all UTXOs eligible for lottery participation.
    ///
    /// This method returns `LotteryCandidate` objects (with real cluster
    /// factors) for all UTXOs that meet the eligibility requirements at the
    /// specified block height. It is the SINGLE source of lottery candidates
    /// for both block production and block validation: verification re-runs
    /// the draw, so any divergence in the candidate set forks consensus.
    /// (Previously the proposer used a separate `get_lottery_candidates`
    /// with different age/value thresholds — a latent consensus bug.)
    ///
    /// # Candidate windowing (anti-grind)
    /// When more than `MAX_LOTTERY_CANDIDATES` UTXOs are eligible, the set is
    /// not the lexicographically lowest 10k UTXO IDs (a fixed prefix that a
    /// vanity-ground low `tx_hash` could permanently occupy). Instead, the
    /// window starts at a deterministic, per-block seed-derived offset into the
    /// UTXO-id keyspace and wraps around to the start. The offset is derived
    /// from the same verifiable-randomness source the draw consumes (the
    /// seed + height), so the proposer and every validator derive an
    /// identical window, while the window rotates each block — grinding a
    /// low hash position no longer guarantees membership. Consensus (the V2
    /// rules, protocol 7.0.0) windows by the PoW-bound
    /// `consensus::lottery_seed_v2` (#1676); this legacy-policy reader takes
    /// any 32-byte seed for the harnesses.
    ///
    /// # Arguments
    /// * `block_height` - The block height being validated (UTXOs must be
    ///   older)
    /// * `seed` - The verifiable-randomness seed used (with height) to derive
    ///   the candidate-window start offset. MUST be the same value the
    ///   draw/verification uses, or proposer and validator diverge.
    /// * `config` - Lottery draw configuration with age/value thresholds
    ///
    /// # Returns
    /// A vector of `LotteryCandidate` for all eligible UTXOs (capped at
    /// `MAX_LOTTERY_CANDIDATES`). When at most that many are eligible, the
    /// result is exactly the full eligible set (only the order differs from a
    /// plain key-order scan; the draw re-seeds, so order is irrelevant).
    pub fn get_lottery_validation_candidates(
        &self,
        block_height: u64,
        seed: &[u8; 32],
        config: &LotteryDrawConfig,
    ) -> Result<Vec<LotteryCandidate>, LedgerError> {
        let txn = self
            .env
            .read_txn()
            .map_err(|e| LedgerError::Database(format!("Failed to start read txn: {}", e)))?;
        validation::lottery_candidates(
            &self.write_tables(),
            &txn,
            block_height,
            seed,
            config,
            validation::ReadPolicy::Legacy,
            &mut |_| Ok(()),
        )
    }

    /// Derive the deterministic 36-byte start offset into the UTXO-id keyspace
    /// for lottery candidate selection.
    ///
    /// UTXO keys are `tx_hash || output_index` (32 + 4 = 36 bytes). The offset
    /// rotates every block via the same verifiable-randomness source the draw
    /// consumes (the lottery `seed` + height), so the proposer and every
    /// validator derive an identical window for the same block, while the
    /// window moves block-to-block. From protocol 7.0.0 the consensus `seed`
    /// is the PoW-bound `consensus::lottery_seed_v2` (#1676), so re-hashing
    /// the parent header (timestamp, coinbase output) without new PoW cannot
    /// move the window. Using SHA-256 (the codebase's
    /// lottery-seed primitive, see `generate_seed` in `cluster-tax`) with
    /// domain separation keeps this offset independent of the draw seed yet
    /// equally deterministic.
    fn lottery_candidate_offset_key(seed: &[u8; 32], block_height: u64) -> [u8; 36] {
        use sha2::{Digest, Sha256};

        // First 32 bytes (tx_hash slot): domain-separated hash over the lottery
        // randomness inputs.
        let mut head_hasher = Sha256::new();
        head_hasher.update(b"LOTTERY_CANDIDATE_OFFSET_V1");
        head_hasher.update(seed);
        head_hasher.update(block_height.to_le_bytes());
        let head: [u8; 32] = head_hasher.finalize().into();

        // Remaining 4 bytes (output_index slot): a second domain-separated hash
        // so the full 36-byte offset is uniformly distributed across the
        // keyspace rather than always landing on a zero index suffix.
        let mut tail_hasher = Sha256::new();
        tail_hasher.update(b"LOTTERY_CANDIDATE_OFFSET_V1_TAIL");
        tail_hasher.update(head);
        let tail: [u8; 32] = tail_hasher.finalize().into();

        let mut key = [0u8; 36];
        key[..32].copy_from_slice(&head);
        key[32..].copy_from_slice(&tail[..4]);
        key
    }

    /// Convert ClusterTagVector (on-chain format) to TagVector (cluster-tax
    /// format).
    ///
    /// This conversion is needed for entropy calculation in lottery selection.
    fn cluster_tags_to_tag_vector(
        cluster_tags: &bth_transaction_types::ClusterTagVector,
    ) -> TagVector {
        let mut tag_vector = TagVector::new();

        for entry in &cluster_tags.entries {
            // ClusterTagVector uses u32 weights, TagVector also uses u32 weights
            tag_vector.set(bth_cluster_tax::ClusterId(entry.cluster_id.0), entry.weight);
        }

        tag_vector
    }
}

/// Information about cluster wealth for a set of UTXOs.
///
/// Used by wallets to understand their cluster profile and estimate fees.
#[derive(Debug, Clone)]
pub struct ClusterWealthInfo {
    /// Maximum cluster wealth across all provided UTXOs (picocredits).
    /// This is the value used for fee calculation (progressive fees).
    /// Widened to u128 with the accumulator (#626); can exceed u64::MAX pico.
    pub max_cluster_wealth: u128,

    /// Total value of the provided UTXOs.
    pub total_value: u64,

    /// Number of UTXOs found.
    pub utxo_count: usize,

    /// The cluster ID with the highest wealth (if any).
    pub dominant_cluster_id: Option<u64>,

    /// Breakdown of wealth by cluster ID: (cluster_id, wealth in picocredits,
    /// u128)
    pub cluster_breakdown: Vec<(u64, u128)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_transaction_types::ClusterTagVector;
    use tempfile::tempdir;

    // ========================================================================
    // Ring-centroid cluster-factor floor (audit cycle 6 H2, design #574 B2)
    // ========================================================================

    fn cluster_tags(cluster_id: u64) -> ClusterTagVector {
        ClusterTagVector::from_pairs(&[(
            bth_transaction_types::ClusterId(cluster_id),
            TAG_WEIGHT_SCALE,
        )])
    }

    /// Cold-start (issue #583): a fresh-genesis chain has no age-eligible
    /// outputs, so decoy gather must fail with the *typed*
    /// `LedgerError::InsufficientDecoys` variant (carrying the structured
    /// required/available counts) rather than a stringly-typed `InvalidBlock`.
    /// This is what lets the faucet RPC match the cold-start condition
    /// precisely and return a graceful "warming up" response.
    #[test]
    fn test_cold_start_decoy_gather_returns_typed_insufficient_decoys() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let mut rng = rand::rng();
        let decoys_needed = 19;

        // get_decoy_outputs_for_input (used by create_private_transaction).
        let result = ledger.get_decoy_outputs_for_input(decoys_needed, &[], 10, 0, None, &mut rng);
        match result {
            Err(LedgerError::InsufficientDecoys {
                required,
                available,
            }) => {
                assert_eq!(required, decoys_needed);
                assert_eq!(available, 0, "fresh chain has no eligible decoys");
            }
            other => panic!("expected typed InsufficientDecoys, got {:?}", other),
        }

        // The sibling OSPEAD gather must map to the same typed variant.
        let result = ledger.get_decoy_outputs_ospead(decoys_needed, &[], 10, None, &mut rng);
        assert!(
            matches!(result, Err(LedgerError::InsufficientDecoys { .. })),
            "ospead gather should also surface the typed variant, got {:?}",
            result
        );
    }

    /// Attack case: the spender claims a background (1x) factor from output
    /// tags, but the ring members carry a wealthy cluster's tags. The floor
    /// must raise the demurrage factor to the ring-implied value.
    #[test]
    fn test_ring_centroid_floor_raises_understated_factor() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Seed a wealthy cluster (picocredits: 10M BTH).
        const W: u128 = 10_000_000_000_000_000_000; // 10M BTH in pico
        ledger.set_cluster_wealth_for_test(1, W).unwrap();

        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let wealthy = cluster_tags(1);
        let ring_members: Vec<(u64, &ClusterTagVector)> =
            vec![(1_000_000, &wealthy), (1_000_000, &wealthy)];

        let claimed_factor = 1_000; // 1x background claim
        let floored = ledger
            .ring_floored_factor(claimed_factor, &[(1_000_000, &ring_members[..])], &curve)
            .unwrap();

        assert!(
            floored > claimed_factor,
            "floor must raise the understated factor: {floored} > {claimed_factor}"
        );
        // Matches the factor the wealthy centroid implies directly.
        assert_eq!(floored, curve.factor(W));
    }

    /// Legitimate background spend: the ring is also background (no seeded
    /// cluster wealth), so the floor leaves the 1x claim unchanged.
    #[test]
    fn test_ring_centroid_floor_leaves_background_unchanged() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let bg = ClusterTagVector::empty();
        let ring_members: Vec<(u64, &ClusterTagVector)> = vec![(1_000_000, &bg), (1_000_000, &bg)];

        let claimed_factor = 1_000; // 1x background
        let floored = ledger
            .ring_floored_factor(claimed_factor, &[(1_000_000, &ring_members[..])], &curve)
            .unwrap();

        assert_eq!(
            floored, claimed_factor,
            "background spend must be unaffected"
        );
    }

    /// The floor can only raise: a claim already above the ring-implied factor
    /// is preserved.
    #[test]
    fn test_ring_centroid_floor_never_lowers_claim() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let bg = ClusterTagVector::empty();
        let ring_members: Vec<(u64, &ClusterTagVector)> = vec![(1_000_000, &bg)];

        let claimed_factor = 6_000; // 6x
        let floored = ledger
            .ring_floored_factor(claimed_factor, &[(1_000_000, &ring_members[..])], &curve)
            .unwrap();

        assert_eq!(floored, 6_000);
    }

    /// Regression (#626 PR3, Judge blocker): the C7 consensus fee-floor path
    /// resolves per-member wealth as `weight × global_wealth /
    /// TAG_WEIGHT_SCALE`. `global_wealth` is the unbounded, monotonic PR2
    /// accumulator, so the product is not provably below `u128::MAX`. With
    /// an unchecked `*` this path panics in a debug build (and wraps to a
    /// WRONG, LOWER floor in release — the non-conservative direction) at
    /// extreme wealth. The `saturating_mul` fix must instead saturate to
    /// `u128::MAX`, which the curve maps deterministically to the max,
    /// most-conservative factor 6000.
    #[test]
    fn test_ring_centroid_floor_saturates_at_max_wealth_no_panic() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Extreme accumulator value: the unbounded PR2 wealth at its ceiling.
        ledger.set_cluster_wealth_for_test(1, u128::MAX).unwrap();

        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let wealthy = cluster_tags(1); // full-weight tag on the saturated cluster
        let ring_members: Vec<(u64, &ClusterTagVector)> =
            vec![(1_000_000, &wealthy), (1_000_000, &wealthy)];

        let claimed_factor = 1_000; // 1x background claim
                                    // Must NOT panic (debug) nor wrap (release): the `weight × global_wealth`
                                    // multiply saturates before the divide.
        let floored = ledger
            .ring_floored_factor(claimed_factor, &[(1_000_000, &ring_members[..])], &curve)
            .unwrap();

        // Saturated wealth → max floor, the conservative direction.
        assert_eq!(
            floored,
            curve.factor(u128::MAX),
            "saturated wealth must map to the max, most-conservative factor"
        );
        assert!(floored >= claimed_factor);
    }

    /// Issue #451 (Test B, apply side): the deterministic backstop must flag a
    /// block containing a transfer tx that is too old relative to the block's
    /// OWN height, and must accept one that is exactly on the boundary. The
    /// check is purely a function of (created_at_height, block.height()), so it
    /// is identical on every node applying block N — no tip-dependence, no
    /// fork.
    #[test]
    fn test_first_stale_transfer_tx_backstop() {
        use crate::{
            consensus::{BlockBuilder, MAX_TX_AGE},
            transaction::{Transaction, TxInputs},
        };

        let block_height = 500u64;

        let mk_tx = |created_at_height: u64| Transaction {
            inputs: TxInputs::new(vec![]),
            outputs: vec![],
            fee: 0,
            created_at_height,
            settlement: None,
        };

        // mock_minting_tx-equivalent: build_direct sets header.height from the
        // minting tx's block_height.
        let minting = crate::block::MintingTx {
            block_height,
            reward: 0,
            minter_view_key: [1u8; 32],
            minter_spend_key: [2u8; 32],
            target_key: [3u8; 32],
            public_key: [4u8; 32],
            kem_ciphertext: None,
            prev_block_hash: [0u8; 32],
            difficulty: 1000,
            nonce: 0,
            timestamp: 1000,
        };

        // All fresh: boundary tx (created_at_height + MAX_TX_AGE == height) is
        // NOT stale.
        let fresh_block = BlockBuilder::build_direct(
            minting.clone(),
            vec![mk_tx(block_height - MAX_TX_AGE), mk_tx(block_height)],
        );
        assert_eq!(fresh_block.height(), block_height);
        assert_eq!(
            first_stale_transfer_tx(&fresh_block),
            None,
            "boundary/fresh transfer txs must not be flagged stale"
        );

        // Contains a stale tx (created_at_height + MAX_TX_AGE < height) at idx 1.
        let stale_block = BlockBuilder::build_direct(
            minting,
            vec![
                mk_tx(block_height - MAX_TX_AGE),
                mk_tx(block_height - MAX_TX_AGE - 1),
            ],
        );
        assert_eq!(
            first_stale_transfer_tx(&stale_block),
            Some(1),
            "a transfer tx older than MAX_TX_AGE relative to block height must be flagged"
        );
    }

    #[test]
    fn test_ledger_open_and_genesis() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let state = ledger.get_chain_state().unwrap();
        assert_eq!(state.height, 0);

        let genesis = ledger.get_block(0).unwrap();
        assert_eq!(genesis.height(), 0);
    }

    #[test]
    fn configured_network_genesis_survives_reopen() {
        for network in [Network::Testnet, Network::Mainnet] {
            let dir = tempdir().unwrap();
            let config_path = dir.path().join("config.toml");
            let other = if network == Network::Testnet {
                Network::Mainnet
            } else {
                Network::Testnet
            };
            let expected = Block::genesis_for_network(network).hash();
            for _ in 0..2 {
                let node =
                    crate::node::Node::new(crate::config::Config::new_relay(network), &config_path)
                        .unwrap();
                let database = node.shared_ledger();
                let ledger = database.read().unwrap();
                assert_eq!(ledger.network(), network);
                assert_eq!(ledger.get_block(0).unwrap().hash(), expected);
                assert_eq!(ledger.get_chain_state().unwrap().tip_hash, expected);
            }
            let db = crate::config::ledger_db_path_from_config(&config_path);
            assert!(matches!(
                Ledger::open_for_network(&db, other),
                Err(LedgerError::InconsistentRecord(_))
            ));
            assert_eq!(
                Ledger::open_for_network(&db, network)
                    .unwrap()
                    .get_tip()
                    .unwrap()
                    .hash(),
                expected
            );
        }
    }

    #[test]
    fn genesis_recovery_requires_only_the_schema_marker() {
        for (orphan_controller, orphan_output) in [(false, false), (true, false), (false, true)] {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open_for_network(dir.path(), Network::Testnet).unwrap();
            let mut w = ledger.env.write_txn().unwrap();
            ledger.blocks_db.clear(&mut w).unwrap();
            ledger.meta_db.clear(&mut w).unwrap();
            ledger
                .meta_db
                .put(&mut w, v2::SCHEMA_KEY, v2::LEDGER_SCHEMA_V2)
                .unwrap();
            if orphan_controller {
                ledger
                    .meta_db
                    .put(&mut w, META_TOTAL_MINED, &100u128.to_le_bytes())
                    .unwrap();
            }
            if orphan_output {
                ledger.utxo_db.put(&mut w, &[1; 36], b"orphan").unwrap();
            }
            w.commit().unwrap();
            drop(ledger);

            let before = std::fs::read(dir.path().join("data.mdb")).unwrap();
            let reopened = Ledger::open_for_network(dir.path(), Network::Mainnet);
            if orphan_controller || orphan_output {
                assert!(matches!(reopened, Err(LedgerError::InconsistentRecord(_))));
                assert_eq!(std::fs::read(dir.path().join("data.mdb")).unwrap(), before);
            } else {
                assert_eq!(
                    reopened.unwrap().get_block(0).unwrap().hash(),
                    Block::genesis_for_network(Network::Mainnet).hash()
                );
            }
        }
    }

    #[test]
    fn test_ledger_tip() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let tip = ledger.get_tip().unwrap();
        assert_eq!(tip.height(), 0);
    }

    /// #333: `META_TOTAL_MINED` / `META_FEES_BURNED` persist as 16-byte LE
    /// (u128). Values above u64::MAX must survive a write + ledger reopen
    /// without truncation. With the old 8-byte u64 encoding this would have
    /// been impossible to even store.
    #[test]
    fn test_supply_metadata_u128_persist_reload() {
        let dir = tempdir().unwrap();

        // ~1.22e21 picocredits gross emission, above u64::MAX (~1.84e19).
        let big_mined: u128 = 1_220_000_000_000_000_000_000;
        let big_burned: u128 = u64::MAX as u128 + 7;
        assert!(big_mined > u64::MAX as u128);
        assert!(big_burned > u64::MAX as u128);

        {
            let ledger = Ledger::open(dir.path()).unwrap();
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger
                .meta_db
                .put(&mut wtxn, META_TOTAL_MINED, &big_mined.to_le_bytes())
                .unwrap();
            ledger
                .meta_db
                .put(&mut wtxn, META_FEES_BURNED, &big_burned.to_le_bytes())
                .unwrap();
            wtxn.commit().unwrap();

            // 16-byte LE on disk (consensus-state format change, 8 -> 16).
            let rtxn = ledger.env.read_txn().unwrap();
            assert_eq!(
                ledger
                    .meta_db
                    .get(&rtxn, META_TOTAL_MINED)
                    .unwrap()
                    .unwrap()
                    .len(),
                16
            );
        }

        // Reopen and confirm exact reload through get_chain_state().
        let ledger = Ledger::open(dir.path()).unwrap();
        let state = ledger.get_chain_state().unwrap();
        assert_eq!(state.total_mined, big_mined);
        assert_eq!(state.total_fees_burned, big_burned);
    }

    /// #333: amounts stayed u64, so block wire format is byte-for-byte
    /// unchanged. Assert the genesis block (a fixed fixture) serializes to a
    /// stable byte length and that the monetary fields are u64-sized (8 bytes
    /// each), guarding against an accidental amount-widening that would break
    /// gossip/block compatibility.
    #[test]
    fn test_block_wire_format_amounts_stay_u64() {
        let genesis = crate::block::Block::genesis();
        let bytes = bincode::serialize(&genesis).unwrap();

        // Deterministic fixture: re-serializing yields identical bytes.
        assert_eq!(bytes, bincode::serialize(&genesis).unwrap());

        // Monetary fields are u64 (8 bytes), not u128 (16 bytes).
        assert_eq!(genesis.minting_tx.reward.to_le_bytes().len(), 8);
        assert_eq!(
            genesis.minting_tx.to_tx_output().amount.to_le_bytes().len(),
            8
        );
        for tx in &genesis.transactions {
            assert_eq!(tx.fee.to_le_bytes().len(), 8);
            for output in &tx.outputs {
                assert_eq!(output.amount.to_le_bytes().len(), 8);
            }
        }
    }

    #[test]
    fn test_key_image_tracking() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let key_image: [u8; 32] = [0xAB; 32];

        // Key image should not be spent initially
        assert!(ledger.is_key_image_spent(&key_image).unwrap().is_none());

        // Record key image as spent at height 10
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger.record_key_image(&mut wtxn, &key_image, 10).unwrap();
            wtxn.commit().unwrap();
        }

        // Now it should be spent
        let spent_height = ledger.is_key_image_spent(&key_image).unwrap();
        assert_eq!(spent_height, Some(10));
    }

    #[test]
    fn test_key_image_double_spend_rejected() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let key_image: [u8; 32] = [0xCD; 32];

        // Record first spend
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger.record_key_image(&mut wtxn, &key_image, 5).unwrap();
            wtxn.commit().unwrap();
        }

        // Try to record same key image again - should fail
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            let result = ledger.record_key_image(&mut wtxn, &key_image, 10);
            assert!(result.is_err());
        }
    }

    /// Build a minimal one-input transaction carrying `key_image`. The CLSAG
    /// signature/ring are bogus, but `verify_transaction` checks the key-image
    /// double-spend set BEFORE verifying ring signatures, so these tests only
    /// exercise (and only need) the double-spend branch.
    fn tx_with_key_image(key_image: [u8; 32]) -> BothoTransaction {
        use crate::transaction::ClsagRingInput;
        let input = ClsagRingInput {
            ring: vec![RingMember {
                target_key: [0u8; 32],
                public_key: [0u8; 32],
                commitment: [0u8; 32],
            }],
            key_image,
            commitment_key_image: [0u8; 32],
            clsag_signature: Vec::new(),
            pseudo_output_amount: 0,
        };
        BothoTransaction::new(vec![input], vec![], 0, 0)
    }

    /// M7 fail-closed: when the consensus double-spend lookup hits a DB error,
    /// `verify_transaction` must PROPAGATE the error (as a node-local
    /// `LedgerError::Database`), not silently allow the transaction. Previously
    /// the `if let Ok(Some(..))` pattern swallowed the error and skipped the
    /// check, letting a double-spend pass on a transient DB failure
    /// (fail-open).
    ///
    /// The DB error is injected by exhausting the LMDB reader table: the ledger
    /// is opened with a single reader slot, that slot is held by a live read
    /// txn, so the read txn inside `is_key_image_spent` fails with
    /// `MdbError::ReadersFull`.
    #[test]
    fn test_verify_transaction_propagates_db_error_fail_closed() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open_single_reader(dir.path()).unwrap();

        // Hold the only reader slot open so the next read_txn() fails.
        let _held = ledger.env.read_txn().unwrap();

        // Sanity: the lookup itself errors when the reader table is exhausted.
        let probe = ledger.is_key_image_spent(&[0x11; 32]);
        assert!(
            matches!(probe, Err(LedgerError::Database(_))),
            "expected reader-table exhaustion to surface a Database error, got {:?}",
            probe
        );

        let tx = tx_with_key_image([0x22; 32]);
        let result = ledger.verify_transaction(&tx);

        // Must FAIL CLOSED: propagate the DB error, NOT return Ok (allow) and
        // NOT brand the block invalid (which would risk a node-local fork).
        match result {
            Err(LedgerError::Database(_)) => {}
            other => panic!(
                "verify_transaction must propagate a DB error (fail closed), got {:?}",
                other
            ),
        }
    }

    /// Happy path (no DB error) must be unchanged: a transaction whose key
    /// image is genuinely recorded as spent is rejected with
    /// `InvalidBlock`.
    #[test]
    fn test_verify_transaction_rejects_truly_spent_key_image() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let key_image = [0x33; 32];
        ledger.record_key_image_for_test(&key_image, 7).unwrap();

        let tx = tx_with_key_image(key_image);
        let result = ledger.verify_transaction(&tx);
        match result {
            Err(LedgerError::InvalidBlock(msg)) => {
                assert!(msg.contains("already spent"), "unexpected message: {}", msg);
            }
            other => panic!(
                "expected InvalidBlock for a truly-spent key image, got {:?}",
                other
            ),
        }
    }

    #[test]
    fn test_get_utxo_by_target_key() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Create a test UTXO
        let target_key: [u8; 32] = [0x42; 32];
        let utxo_id = UtxoId::new([0x11; 32], 0);
        let output = TxOutput {
            amount: 1_000_000,
            target_key,
            public_key: [0x33; 32],
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: None,
        };
        let utxo = Utxo {
            id: utxo_id,
            output,
            created_at: 1,
        };

        // Store the UTXO
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            let utxo_bytes = bincode::serialize(&utxo).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &utxo_id.to_bytes(), &utxo_bytes)
                .unwrap();
            ledger.add_to_address_index(&mut wtxn, &utxo).unwrap();
            wtxn.commit().unwrap();
        }

        // Look up by target_key
        let found = ledger.get_utxo_by_target_key(&target_key).unwrap();
        assert!(found.is_some());
        let found_utxo = found.unwrap();
        assert_eq!(found_utxo.output.amount, 1_000_000);
        assert_eq!(found_utxo.output.target_key, target_key);
    }

    #[test]
    fn test_cluster_wealth_for_utxos_uses_global_wealth() {
        use bth_transaction_types::ClusterId;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // A whale UTXO and a small UTXO, both 100% tagged to cluster 1
        let whale_amount = 100_000_000u64;
        let small_amount = 1_000u64;
        let small_target_key: [u8; 32] = [0x77; 32];

        let whale_utxo = Utxo {
            id: UtxoId::new([0x11; 32], 0),
            output: TxOutput {
                amount: whale_amount,
                target_key: [0x42; 32],
                public_key: [0x33; 32],
                e_memo: None,
                cluster_tags: ClusterTagVector::single(ClusterId(1)),
                kem_ciphertext: None,
            },
            created_at: 1,
        };
        let small_utxo = Utxo {
            id: UtxoId::new([0x22; 32], 0),
            output: TxOutput {
                amount: small_amount,
                target_key: small_target_key,
                public_key: [0x44; 32],
                e_memo: None,
                cluster_tags: ClusterTagVector::single(ClusterId(1)),
                kem_ciphertext: None,
            },
            created_at: 1,
        };

        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            for utxo in [&whale_utxo, &small_utxo] {
                let bytes = bincode::serialize(utxo).unwrap();
                ledger
                    .utxo_db
                    .put(&mut wtxn, &utxo.id.to_bytes(), &bytes)
                    .unwrap();
                ledger.add_to_address_index(&mut wtxn, utxo).unwrap();
            }
            wtxn.commit().unwrap();
        }
        ledger.rebuild_cluster_wealth_index().unwrap();

        // Estimating with only the SMALL UTXO must report the cluster's
        // GLOBAL wealth, not the UTXO's own value — otherwise wallets would
        // under-estimate fees relative to mempool enforcement.
        let info = ledger
            .compute_cluster_wealth_for_utxos(&[small_target_key])
            .unwrap();
        assert_eq!(info.utxo_count, 1);
        assert_eq!(info.total_value, small_amount);
        assert_eq!(
            info.max_cluster_wealth,
            (whale_amount + small_amount) as u128
        );
        assert_eq!(info.dominant_cluster_id, Some(1));
    }

    /// Synthetic typed-domain wealth values: these are not claimed reachable
    /// ledger states. The old wallet numerator saturated at SCALE * wealth.
    #[test]
    fn bug_1911_wallet_wealth_is_exact_at_u128_boundary() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        seed_ring_utxos(&ledger, &[(1_000, 1, 1, 7)]);
        let boundary = u128::MAX / u128::from(TAG_WEIGHT_SCALE);

        for wealth in [boundary, boundary + 1, u128::MAX] {
            ledger.set_cluster_wealth_for_test(1, wealth).unwrap();
            let info = ledger.compute_cluster_wealth_for_utxos(&[[7; 32]]).unwrap();
            assert_eq!(info.max_cluster_wealth, wealth, "global wealth={wealth}");
            assert_eq!(info.total_value, 1_000);
            assert_eq!(info.utxo_count, 1);
            assert_eq!(info.dominant_cluster_id, Some(1));
            assert_eq!(info.cluster_breakdown, vec![(1, wealth)]);
        }
    }

    /// Compare the actual wallet and consensus paths only where their
    /// semantics coincide: homogeneous full tags, in-class outputs, age zero.
    /// Wealth equality matters even when both fees reach the default 6x cap.
    #[test]
    fn bug_1911_wallet_wealth_matches_homogeneous_consensus_floor() {
        use bth_cluster_tax::{FeeConfig, TransactionType};

        let block_height = 8_000_000;
        let fc = FeeConfig::default();
        let boundary = u128::MAX / u128::from(TAG_WEIGHT_SCALE);
        for wealth in [
            100_000_000_000_000_000_000,
            1_000_000_000_000_000_000_000,
            boundary + 1, // Synthetic wallet-overflow witness, beyond #1876.
        ] {
            for coin in [100_000_000_000_000_000, 10_000_000_000_000_000_000] {
                let dir = tempdir().unwrap();
                let ledger = Ledger::open(dir.path()).unwrap();
                ledger.set_cluster_wealth_for_test(12, wealth).unwrap();
                let tx = mk_whale_ring_tx(&ledger, 12, coin, block_height, coin, full_tag(12));
                let wallet = ledger
                    .compute_cluster_wealth_for_utxos(&[[200; 32]])
                    .unwrap();
                let consensus_wealth = ledger
                    .effective_cluster_wealth_from_outputs(&tx.outputs)
                    .unwrap();
                assert_eq!(consensus_wealth, wealth);
                assert_eq!(wallet.max_cluster_wealth, consensus_wealth);
                let wallet_fee = fc.minimum_fee_dynamic_with_outputs(
                    TransactionType::Hidden,
                    tx.estimate_size(),
                    wallet.max_cluster_wealth,
                    tx.outputs.len(),
                    0,
                    CONSENSUS_FEE_BASE,
                );
                assert_eq!(
                    ledger.consensus_fee_floor(&tx, block_height).unwrap(),
                    wallet_fee,
                    "wealth={wealth}, coin={coin}"
                );
            }
        }
    }

    #[test]
    fn bug_1911_wallet_wealth_preserves_background_and_selection() {
        use bth_transaction_types::ClusterId;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger.set_cluster_wealth_for_test(1, 40_003).unwrap();
        ledger.set_cluster_wealth_for_test(2, 20_007).unwrap();
        let partial = ClusterTagVector::from_pairs(&[
            (ClusterId(1), TAG_WEIGHT_SCALE / 4),
            (ClusterId(2), TAG_WEIGHT_SCALE / 8),
        ]);
        let outputs = [
            mk_tagged_output(1_000, 7, partial),
            mk_tagged_output(1, 8, full_tag(2)),
            mk_tagged_output(10_000, 9, ClusterTagVector::empty()),
        ];
        let mut wtxn = ledger.env.write_txn().unwrap();
        for output in outputs {
            let utxo = Utxo {
                id: UtxoId::new(output.target_key, 0),
                output,
                created_at: 1,
            };
            ledger
                .utxo_db
                .put(
                    &mut wtxn,
                    &utxo.id.to_bytes(),
                    &bincode::serialize(&utxo).unwrap(),
                )
                .unwrap();
            ledger.add_to_address_index(&mut wtxn, &utxo).unwrap();
        }
        wtxn.commit().unwrap();

        // Full SCALE denominator and one final floor: 40003/4 + 20007/8.
        let partial = ledger.compute_cluster_wealth_for_utxos(&[[7; 32]]).unwrap();
        assert_eq!(partial.max_cluster_wealth, 12_501);
        let background = ledger.compute_cluster_wealth_for_utxos(&[[9; 32]]).unwrap();
        assert_eq!(background.max_cluster_wealth, 0);
        assert_eq!(background.total_value, 10_000);
        assert_eq!(background.utxo_count, 1);
        assert_eq!(background.dominant_cluster_id, None);
        assert!(background.cluster_breakdown.is_empty());

        // Maximum across UTXOs, even though the highest-wealth coin is tiny.
        for keys in [
            vec![[7; 32], [8; 32], [9; 32], [99; 32]],
            vec![[8; 32], [7; 32], [9; 32]],
        ] {
            let mut info = ledger.compute_cluster_wealth_for_utxos(&keys).unwrap();
            assert_eq!(info.max_cluster_wealth, 20_007);
            assert_eq!(info.total_value, 11_001);
            assert_eq!(info.utxo_count, 3);
            assert_eq!(info.dominant_cluster_id, Some(1));
            info.cluster_breakdown.sort_unstable();
            assert_eq!(info.cluster_breakdown, vec![(1, 40_003), (2, 20_007)]);
        }
        for keys in [vec![], vec![[99; 32]]] {
            let info = ledger.compute_cluster_wealth_for_utxos(&keys).unwrap();
            assert_eq!(info.max_cluster_wealth, 0);
            assert_eq!(info.total_value, 0);
            assert_eq!(info.utxo_count, 0);
            assert_eq!(info.dominant_cluster_id, None);
            assert!(info.cluster_breakdown.is_empty());
        }
    }

    /// Full-weight tag => contribution == output.amount.
    #[cfg(test)]
    fn full_tags(cluster: u64) -> ClusterTagVector {
        use bth_transaction_types::ClusterId;
        ClusterTagVector::from_pairs(&[(ClusterId(cluster), TAG_WEIGHT_SCALE)])
    }

    #[cfg(test)]
    fn tagged_output(amount: u64, tk: u8, cluster: u64) -> TxOutput {
        TxOutput {
            amount,
            target_key: [tk; 32],
            public_key: [tk ^ 0xA0; 32],
            e_memo: None,
            cluster_tags: full_tags(cluster),
            kem_ciphertext: None,
        }
    }

    /// Determinism parity (#604/#607, u128 edition, #626): a node that
    /// *rebuilds* the cluster wealth index from the UTXO set must produce
    /// byte-identical `cluster_wealth_db` contents (now 16-byte LE u128) to a
    /// node that *incrementally* accumulated it via
    /// `update_cluster_wealth_for_output`. This includes the case the u128
    /// widening was designed for: a single cluster whose contributions sum
    /// **past `u64::MAX`** — under the old u64 accumulator this saturated at
    /// `u64::MAX`; at u128 it must record the EXACT sum, identically on both
    /// paths. Any accumulation-order or width bug surfaces as a divergence
    /// (a consensus fork caught in CI, not on the testnet).
    #[test]
    fn test_rebuild_matches_incremental_cluster_wealth_past_u64_max() {
        // Cluster 1: three huge contributions whose sum exceeds u64::MAX but
        // fits comfortably in u128 (each ~0.75·u64::MAX; sum ~2.25·u64::MAX).
        // Cluster 2: small, exact sum, confirms no behavior change below range.
        let huge = (u64::MAX / 4) * 3; // ~0.75 * u64::MAX, fits a u64 output.amount
        let expected_c1 = huge as u128 * 3; // exact, > u64::MAX, no saturation
        assert!(
            expected_c1 > u64::MAX as u128,
            "test fixture must exceed the former u64 ceiling"
        );

        let outputs: Vec<TxOutput> = vec![
            tagged_output(huge, 0x01, 1),
            tagged_output(huge, 0x02, 1),
            tagged_output(huge, 0x03, 1),
            tagged_output(1_000, 0x04, 2),
            tagged_output(2_500, 0x05, 2),
        ];

        // ---- Incremental ledger: drive update_cluster_wealth_for_output ----
        let inc_dir = tempdir().unwrap();
        let inc_ledger = Ledger::open(inc_dir.path()).unwrap();
        {
            let mut wtxn = inc_ledger.env.write_txn().unwrap();
            for output in &outputs {
                inc_ledger
                    .update_cluster_wealth_for_output(&mut wtxn, output)
                    .unwrap();
            }
            wtxn.commit().unwrap();
        }

        // ---- Rebuild ledger: populate utxo_db, then rebuild from scratch ----
        let rb_dir = tempdir().unwrap();
        let rb_ledger = Ledger::open(rb_dir.path()).unwrap();
        {
            let mut wtxn = rb_ledger.env.write_txn().unwrap();
            for (i, output) in outputs.iter().enumerate() {
                let utxo = Utxo {
                    id: UtxoId::new([i as u8; 32], 0),
                    output: output.clone(),
                    created_at: 1,
                };
                let bytes = bincode::serialize(&utxo).unwrap();
                rb_ledger
                    .utxo_db
                    .put(&mut wtxn, &utxo.id.to_bytes(), &bytes)
                    .unwrap();
            }
            wtxn.commit().unwrap();
        }
        rb_ledger.rebuild_cluster_wealth_index().unwrap();

        // ---- Compare full cluster_wealth_db contents (sorted for stability) ----
        let mut inc = inc_ledger.get_all_cluster_wealth().unwrap();
        let mut rb = rb_ledger.get_all_cluster_wealth().unwrap();
        inc.sort_unstable();
        rb.sort_unstable();
        assert_eq!(
            inc, rb,
            "rebuild path must produce byte-identical cluster wealth to the incremental path"
        );

        // Cluster 1 must be the EXACT sum (> u64::MAX), not saturated.
        assert_eq!(inc_ledger.get_cluster_wealth(1).unwrap(), expected_c1);
        assert_eq!(rb_ledger.get_cluster_wealth(1).unwrap(), expected_c1);

        // Cluster 2 (small) must be the exact sum on both paths.
        assert_eq!(inc_ledger.get_cluster_wealth(2).unwrap(), 3_500);
        assert_eq!(rb_ledger.get_cluster_wealth(2).unwrap(), 3_500);
    }

    /// Serialization contract pin (#626 determinism section): a
    /// `cluster_wealth_db` value is exactly 16 bytes, little-endian `u128`.
    /// Reading back the raw DB bytes must equal `wealth.to_le_bytes()` and
    /// `get_cluster_wealth` must decode it losslessly, including values that
    /// exceed the former u64 ceiling.
    #[test]
    fn test_cluster_wealth_serialization_is_16_byte_le_u128() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // A value beyond u64::MAX to exercise the widened width.
        let wealth: u128 = (u64::MAX as u128) + 123_456_789;
        ledger.set_cluster_wealth_for_test(42, wealth).unwrap();

        // Raw bytes: exactly 16, little-endian.
        let rtxn = ledger.env.read_txn().unwrap();
        let raw = ledger
            .cluster_wealth_db
            .get(&rtxn, 42u64.to_le_bytes().as_slice())
            .unwrap()
            .expect("cluster 42 must be present");
        assert_eq!(raw.len(), CLUSTER_WEALTH_LEN, "value must be 16 bytes");
        assert_eq!(
            raw,
            wealth.to_le_bytes(),
            "value must be little-endian u128"
        );
        drop(rtxn);

        // Lossless decode through the public accessor.
        assert_eq!(ledger.get_cluster_wealth(42).unwrap(), wealth);
    }

    /// Reject-legacy contract (#626): a legacy 8-byte (`u64`) value MUST fail
    /// closed on read rather than being silently reinterpreted. Fresh genesis
    /// (protocol 4.0.0) is assumed, so a wrong-width value is a hard error.
    #[test]
    fn test_cluster_wealth_rejects_legacy_8_byte_value() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Inject an 8-byte legacy value directly into the DB.
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            let legacy: u64 = 1_000_000;
            ledger
                .cluster_wealth_db
                .put(
                    &mut wtxn,
                    7u64.to_le_bytes().as_slice(),
                    &legacy.to_le_bytes(),
                )
                .unwrap();
            wtxn.commit().unwrap();
        }

        // Every reader must reject it (fail closed), not read a truncated value.
        let single = ledger.get_cluster_wealth(7);
        assert!(
            matches!(single, Err(LedgerError::Database(_))),
            "8-byte legacy value must be rejected, got {single:?}"
        );
        let all = ledger.get_all_cluster_wealth();
        assert!(
            matches!(all, Err(LedgerError::Database(_))),
            "get_all_cluster_wealth must reject an 8-byte legacy value, got {all:?}"
        );
    }

    /// Saturation discipline at the u128 boundary (#604/#607 lesson kept at the
    /// new width): although astronomically unreachable via real outputs (each
    /// contribution is a u64 amount), the incremental path must still
    /// `saturating_add` at `u128::MAX` rather than wrap. Seed a cluster just
    /// below the ceiling and add a contribution that would overflow.
    #[test]
    fn test_incremental_saturates_at_u128_max() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Seed near the ceiling, leaving headroom smaller than the next
        // contribution.
        ledger
            .set_cluster_wealth_for_test(3, u128::MAX - 10)
            .unwrap();

        // A full-weight output of amount 1000 => contribution 1000 > 10 headroom.
        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger
                .update_cluster_wealth_for_output(&mut wtxn, &tagged_output(1_000, 0x0B, 3))
                .unwrap();
            wtxn.commit().unwrap();
        }

        assert_eq!(
            ledger.get_cluster_wealth(3).unwrap(),
            u128::MAX,
            "must saturate at u128::MAX, not wrap"
        );
    }

    #[test]
    fn test_get_utxo_by_target_key_not_found() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let nonexistent_key: [u8; 32] = [0xFF; 32];
        let result = ledger.get_utxo_by_target_key(&nonexistent_key).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn test_utxo_exists() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let utxo_id = UtxoId::new([0xDE; 32], 5);

        // Should not exist initially
        assert!(!ledger.utxo_exists(&utxo_id).unwrap());

        // Create and store UTXO
        let utxo = Utxo {
            id: utxo_id,
            output: TxOutput {
                amount: 500,
                target_key: [0x11; 32],
                public_key: [0x22; 32],
                e_memo: None,
                cluster_tags: ClusterTagVector::empty(),
                kem_ciphertext: None,
            },
            created_at: 0,
        };

        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            let utxo_bytes = bincode::serialize(&utxo).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &utxo_id.to_bytes(), &utxo_bytes)
                .unwrap();
            wtxn.commit().unwrap();
        }

        // Now should exist
        assert!(ledger.utxo_exists(&utxo_id).unwrap());
    }

    #[test]
    fn test_get_utxo() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let utxo_id = UtxoId::new([0xAA; 32], 0);
        let amount = 12345u64;

        // Store UTXO
        let utxo = Utxo {
            id: utxo_id,
            output: TxOutput {
                amount,
                target_key: [0xBB; 32],
                public_key: [0xCC; 32],
                e_memo: None,
                cluster_tags: ClusterTagVector::empty(),
                kem_ciphertext: None,
            },
            created_at: 100,
        };

        {
            let mut wtxn = ledger.env.write_txn().unwrap();
            let utxo_bytes = bincode::serialize(&utxo).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &utxo_id.to_bytes(), &utxo_bytes)
                .unwrap();
            wtxn.commit().unwrap();
        }

        // Retrieve and verify
        let retrieved = ledger.get_utxo(&utxo_id).unwrap().unwrap();
        assert_eq!(retrieved.output.amount, amount);
        assert_eq!(retrieved.created_at, 100);
    }

    #[test]
    fn test_set_difficulty() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let new_difficulty = 0x00FF_FFFF_0000_0000u64;
        ledger.set_difficulty(new_difficulty).unwrap();

        let state = ledger.get_chain_state().unwrap();
        assert_eq!(state.difficulty, new_difficulty);
    }

    // ------------------------------------------------------------------
    // Fuzz-harness wiring sanity check (issue #337, fuzz_add_block).
    //
    // NOT a substitute for the libfuzzer run (CI-deferred: cargo-fuzz cannot
    // run on the macOS dev host). Confirms the harness wiring: a fresh
    // genesis ledger satisfies supply conservation, and feeding a malformed
    // block to `add_block` is rejected (typed LedgerError) without panicking,
    // leaving the conserved state unchanged — the exact pre/post check the
    // fuzz target performs.
    // ------------------------------------------------------------------
    // #599: the block-fee accumulation in `add_block_inner` must reject a
    // fee-sum overflow with a typed error rather than wrapping silently
    // (release) or panicking (debug). `checked_block_fees` is the exact
    // reduction `add_block_inner` invokes; this unit test pins the reduction
    // directly, and `test_add_block_rejects_fee_overflow_block` below drives
    // a crafted block through the real `add_block` path (#663). This test is
    // meaningful in BOTH build modes: the old `.sum()` panicked here in debug
    // and wrapped to 1 in release.
    #[test]
    fn test_checked_block_fees_rejects_overflow() {
        use crate::transaction::Transaction;

        let mut block = Block::genesis_for_network(Network::Testnet);
        // Two fees whose sum exceeds u64::MAX.
        block.transactions = vec![
            Transaction::new_stub_with_fee(u64::MAX),
            Transaction::new_stub_with_fee(3),
        ];

        let result = checked_block_fees(&block);
        assert!(
            matches!(result, Err(LedgerError::FeeOverflow)),
            "fee-sum overflow must be rejected with LedgerError::FeeOverflow, got {:?}",
            result
        );
    }

    // #599: a non-overflowing fee total is still summed correctly.
    #[test]
    fn test_checked_block_fees_normal_sum() {
        use crate::transaction::Transaction;

        let mut block = Block::genesis_for_network(Network::Testnet);
        block.transactions = vec![
            Transaction::new_stub_with_fee(100),
            Transaction::new_stub_with_fee(250),
            Transaction::new_stub_with_fee(650),
        ];

        assert_eq!(checked_block_fees(&block).unwrap(), 1000);
    }

    // #663 (overflow-checks in release): integration-level companion to
    // `test_checked_block_fees_rejects_overflow`. A crafted gossiped block
    // whose per-tx fees sum past `u64::MAX` must be rejected by the REAL
    // block-acceptance path (`add_block`) with a clean typed
    // `Err(LedgerError::FeeOverflow)` — never a node panic. With
    // `overflow-checks = true` now set on the release profile, an unguarded
    // `.sum()` on this path would abort the node instead of wrapping, so this
    // test (run under `cargo test --release` in CI-equivalent verification)
    // proves the guard fires before any unchecked arithmetic can.
    //
    // The block is honest on every gate that precedes the fee-sum guard
    // (height, prev hash, minting-tx consistency, expected difficulty, PoW,
    // expected reward, timestamps, tx_root) so the rejection observed is the
    // fee-overflow rejection specifically, not an earlier structural one.
    #[test]
    fn test_add_block_rejects_fee_overflow_block() {
        use crate::{block::calculate_block_reward, transaction::Transaction};
        use bth_account_keys::AccountKey;
        use rand::{rngs::StdRng, SeedableRng};

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Make PoW trivially satisfiable so the crafted block reaches the
        // fee-sum guard instead of stopping at the PoW gate.
        ledger.set_difficulty(u64::MAX).unwrap();
        let state = ledger.get_chain_state().unwrap();
        let genesis = ledger.get_block(0).unwrap();

        let mut rng = StdRng::seed_from_u64(663);
        let minter = AccountKey::random(&mut rng);

        // Two fees whose sum exceeds u64::MAX.
        let txs = vec![
            Transaction::new_stub_with_fee(u64::MAX),
            Transaction::new_stub_with_fee(3),
        ];
        let block = Block::new_template_with_txs(
            &genesis,
            // Publishes an ML-KEM key, so the coinbase passes the #1677
            // ciphertext-shape gate that precedes the fee-sum guard.
            &super::block_validation_tests::kem_address(minter.default_subaddress()),
            state.difficulty,
            calculate_block_reward(1, state.total_mined),
            txs,
        );

        let result = ledger.add_block(&block);
        assert!(
            matches!(result, Err(LedgerError::FeeOverflow)),
            "overflow-fee block must be rejected via Err(LedgerError::FeeOverflow), got {:?}",
            result
        );

        // The rejected block must not have advanced the chain.
        assert_eq!(ledger.get_chain_state().unwrap().height, 0);
    }

    #[test]
    fn fuzz_wiring_add_block_rejects_malformed_and_conserves_supply() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Supply conservation must hold at genesis:
        // total_mined == Σ(UTXO values) + total_fees_burned + lottery_pool.
        let conserved = |ledger: &Ledger| -> u64 {
            let state = ledger.get_chain_state().unwrap();
            let pool = ledger.get_lottery_pool().unwrap();
            let utxo_sum: u128 = ledger
                .fixture_utxos()
                .unwrap()
                .iter()
                .map(|u| u.output.amount as u128)
                .sum();
            assert_eq!(
                state.total_mined,
                utxo_sum + state.total_fees_burned + pool,
                "supply conservation violated"
            );
            state.height
        };
        let prev_height = conserved(&ledger);

        // A malformed block (wrong height) must be rejected with a typed error
        // and must NOT advance the chain or break conservation.
        let mut bad = Block::genesis_for_network(Network::Testnet);
        bad.header.height = 999; // not prev_height + 1
        let result = ledger.add_block(&bad);
        assert!(
            matches!(result, Err(LedgerError::InvalidBlock(_))),
            "malformed block must be rejected with a typed LedgerError, got {:?}",
            result
        );

        // Post-state unchanged and still conserved.
        let post_height = conserved(&ledger);
        assert_eq!(
            prev_height, post_height,
            "rejected block must not advance height"
        );
    }

    // H3 (#558): block + emission state must be crash-atomic — written in a
    // SINGLE write txn that commits together or not at all.
    //
    // This asserts the rollback half of that guarantee: when the block is
    // rejected, the emission/difficulty writes that were staged into the SAME
    // `wtxn` are discarded with it. If emission used a separate commit (the old
    // two-txn path), the difficulty/epoch state would have advanced even though
    // the block was rejected — exactly the divergence H3 fixes. We feed a
    // malformed block (wrong height, fails the first validation gate) together
    // with an emission update whose values differ from the persisted ones, and
    // confirm NONE of the emission fields changed.
    #[test]
    fn test_add_block_with_emission_is_atomic_on_reject() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Baseline emission/difficulty state at genesis.
        let before = ledger.get_chain_state().unwrap();

        // An emission update that is DISTINCT from the persisted state in every
        // field, so any leaked write would be observable.
        let emission = EmissionStateUpdate {
            difficulty: before.difficulty.wrapping_add(123_456),
            total_tx: before.total_tx + 7,
            epoch_tx: before.epoch_tx + 11,
            epoch_emission: before.epoch_emission + 13,
            epoch_burns: before.epoch_burns + 17,
            current_reward: before.current_reward.wrapping_add(999),
        };
        // Sanity: the update really would change state if it landed.
        assert_ne!(emission.difficulty, before.difficulty);

        // Malformed block: wrong height is rejected before the wtxn ever opens,
        // but the contract we care about is that emission state is untouched.
        let mut bad = Block::genesis_for_network(Network::Testnet);
        bad.header.height = 999; // not before.height + 1

        let result = ledger.add_block_with_emission(&bad, emission);
        assert!(
            matches!(result, Err(LedgerError::InvalidBlock(_))),
            "malformed block must be rejected with a typed LedgerError, got {:?}",
            result
        );

        // No block was added AND no emission field moved: the pair is atomic.
        let after = ledger.get_chain_state().unwrap();
        assert_eq!(
            after.height, before.height,
            "rejected block advanced height"
        );
        assert_eq!(
            after.difficulty, before.difficulty,
            "emission difficulty leaked despite block rejection (non-atomic write)"
        );
        assert_eq!(after.total_tx, before.total_tx, "total_tx leaked");
        assert_eq!(after.epoch_tx, before.epoch_tx, "epoch_tx leaked");
        assert_eq!(
            after.epoch_emission, before.epoch_emission,
            "epoch_emission leaked"
        );
        assert_eq!(after.epoch_burns, before.epoch_burns, "epoch_burns leaked");
        assert_eq!(
            after.current_reward, before.current_reward,
            "current_reward leaked"
        );
    }

    // H3 (#558): the folded emission writes in `add_block_with_emission` must
    // use the SAME key encoding as the standalone `update_emission_state`, so a
    // node that takes the atomic path persists byte-identical chain state to one
    // that took the legacy two-commit path. We exercise the encoding via
    // `update_emission_state` (which `add_block_inner` mirrors verbatim) and
    // confirm every field round-trips through `get_chain_state` and a reopen.
    #[test]
    fn test_emission_state_encoding_roundtrip() {
        let dir = tempdir().unwrap();
        let values = EmissionStateUpdate {
            difficulty: 0x0123_4567_89ab_cdef,
            total_tx: 42,
            epoch_tx: 500,
            epoch_emission: 1_000_000,
            epoch_burns: 250_000,
            current_reward: 49_000_000_000_000,
        };

        {
            let ledger = Ledger::open(dir.path()).unwrap();
            ledger
                .update_emission_state(
                    values.difficulty,
                    values.total_tx,
                    values.epoch_tx,
                    values.epoch_emission,
                    values.epoch_burns,
                    values.current_reward,
                )
                .unwrap();

            let state = ledger.get_chain_state().unwrap();
            assert_eq!(state.difficulty, values.difficulty);
            assert_eq!(state.total_tx, values.total_tx);
            assert_eq!(state.epoch_tx, values.epoch_tx);
            assert_eq!(state.epoch_emission, values.epoch_emission);
            assert_eq!(state.epoch_burns, values.epoch_burns);
            assert_eq!(state.current_reward, values.current_reward);
        }

        // Survives a reopen from disk (same LE encoding the folded path uses).
        let reopened = Ledger::open(dir.path()).unwrap();
        let state = reopened.get_chain_state().unwrap();
        assert_eq!(state.difficulty, values.difficulty);
        assert_eq!(state.current_reward, values.current_reward);
    }

    // The cumulative lottery carryover persists as 16-byte LE u128. A value
    // above u64::MAX must round-trip exactly through META_LOTTERY_POOL — this
    // is the on-disk half of the u64->u128 widening (the saturation fix).
    #[test]
    fn test_lottery_pool_u128_persist_reload_roundtrip() {
        let dir = tempdir().unwrap();

        // A balance that no longer fits in u64 (would have saturated before).
        let big_pool: u128 = (u64::MAX as u128) + 1_234_567;

        {
            let ledger = Ledger::open(dir.path()).unwrap();
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger
                .meta_db
                .put(&mut wtxn, META_LOTTERY_POOL, &big_pool.to_le_bytes())
                .unwrap();
            wtxn.commit().unwrap();

            // Same handle reads it back exactly (16-byte LE decode).
            assert_eq!(ledger.get_lottery_pool().unwrap(), big_pool);
        }

        // Reopen from disk: value survives a reload with no truncation.
        let reopened = Ledger::open(dir.path()).unwrap();
        assert_eq!(reopened.get_lottery_pool().unwrap(), big_pool);

        // A fresh ledger (missing key) reads as zero.
        let fresh_dir = tempdir().unwrap();
        let fresh = Ledger::open(fresh_dir.path()).unwrap();
        assert_eq!(fresh.get_lottery_pool().unwrap(), 0u128);
    }

    // ----------------------------------------------------------------------
    // Lottery candidate windowing (issue #572): seed-derived wraparound
    // ----------------------------------------------------------------------

    /// Mirror of the private `MAX_LOTTERY_CANDIDATES` cap inside
    /// `get_lottery_validation_candidates`. Kept in sync by hand; the tests
    /// below probe behavior at and beyond this boundary.
    const TEST_LOTTERY_CAP: usize = 10_000;

    /// Build a lottery-eligible UTXO with a uniformly-distributed key.
    ///
    /// Real `tx_hash` values are SHA-256 outputs spread across the whole
    /// keyspace, so the seed-derived offset (also uniform) lands *among* them.
    /// We mirror that here by hashing `index` into `tx_hash` — structured/low
    /// keys clustered in one corner would make a uniform offset almost always
    /// fall above every key, collapsing the window to a fixed start. Amount and
    /// age clear the default draw thresholds, so every such UTXO is eligible.
    fn eligible_test_utxo(index: u64) -> Utxo {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"BOTHO_TEST_UTXO_V1");
        hasher.update(index.to_le_bytes());
        let tx_hash: [u8; 32] = hasher.finalize().into();
        Utxo {
            id: UtxoId {
                tx_hash,
                output_index: 0,
            },
            output: TxOutput {
                amount: 10_000_000, // >= default min_utxo_value (1_000_000)
                target_key: [0u8; 32],
                public_key: [0u8; 32],
                e_memo: None,
                cluster_tags: ClusterTagVector::empty(),
                kem_ciphertext: None,
            },
            created_at: 0, // eligible at any height >= min_utxo_age
        }
    }

    fn insert_test_utxos(ledger: &Ledger, utxos: &[Utxo]) {
        let mut wtxn = ledger.env.write_txn().unwrap();
        for u in utxos {
            let bytes = bincode::serialize(u).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &u.id.to_bytes(), &bytes)
                .unwrap();
        }
        wtxn.commit().unwrap();
    }

    fn candidate_ids(c: &[LotteryCandidate]) -> Vec<[u8; 36]> {
        c.iter().map(|x| x.id).collect()
    }

    /// Determinism + full-set-under-cap. Two independent calls with identical
    /// `(height, prev_block_hash, UTXO set)` must yield an identical candidate
    /// sequence (this is exactly the proposer-vs-validator agreement property,
    /// since both paths call this one function). When the eligible set is at
    /// most the cap, the result is the entire eligible set.
    #[test]
    fn lottery_candidates_deterministic_and_full_under_cap() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let config = LotteryDrawConfig::default();
        let height = 1000u64;
        let prev = [7u8; 32];

        let utxos: Vec<Utxo> = (0..50).map(eligible_test_utxo).collect();
        insert_test_utxos(&ledger, &utxos);

        let a = ledger
            .get_lottery_validation_candidates(height, &prev, &config)
            .unwrap();
        let b = ledger
            .get_lottery_validation_candidates(height, &prev, &config)
            .unwrap();

        // Determinism: identical inputs → identical candidate sequence (order
        // included), so the proposer and every validator agree.
        assert_eq!(candidate_ids(&a), candidate_ids(&b));

        // Under the cap, the candidate set is exactly the full eligible set.
        let got: std::collections::BTreeSet<[u8; 36]> = a.iter().map(|c| c.id).collect();
        let want: std::collections::BTreeSet<[u8; 36]> =
            utxos.iter().map(|u| u.id.to_bytes()).collect();
        assert_eq!(got, want);
        assert_eq!(a.len(), 50);
    }

    /// Under the cap the *set* of candidates is independent of the seed (only
    /// the rotation/order can differ). This confirms the seed offset never
    /// silently drops eligible UTXOs when everyone fits.
    #[test]
    fn lottery_candidates_full_set_independent_of_seed_under_cap() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let config = LotteryDrawConfig::default();
        let height = 1000u64;

        let utxos: Vec<Utxo> = (0..50).map(eligible_test_utxo).collect();
        insert_test_utxos(&ledger, &utxos);

        let a = ledger
            .get_lottery_validation_candidates(height, &[1u8; 32], &config)
            .unwrap();
        let b = ledger
            .get_lottery_validation_candidates(height, &[2u8; 32], &config)
            .unwrap();

        let sa: std::collections::BTreeSet<[u8; 36]> = a.iter().map(|c| c.id).collect();
        let sb: std::collections::BTreeSet<[u8; 36]> = b.iter().map(|c| c.id).collect();
        assert_eq!(
            sa, sb,
            "candidate set must not depend on seed under the cap"
        );
        assert_eq!(sa.len(), 50);
    }

    /// Anti-grind + coverage with more than the cap eligible.
    ///
    /// With a surplus over the 10k cap, the seed-derived wraparound window
    /// rotates each block. A vanity-ground lowest-`tx_hash` UTXO (the
    /// guaranteed-seat exploit under the old fixed first-N prefix) must be
    /// excluded for at least one seed, and every eligible UTXO must appear for
    /// at least one seed (no permanent exclusion).
    #[test]
    fn lottery_candidate_window_degrinds_low_hash_and_covers_all() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let config = LotteryDrawConfig::default();
        let height = 1000u64;

        let surplus = 3_000usize;
        let n = TEST_LOTTERY_CAP + surplus; // 13_000 eligible
        let utxos: Vec<Utxo> = (0..n as u64).map(eligible_test_utxo).collect();
        insert_test_utxos(&ledger, &utxos);

        // The lexicographically lowest UTXO id in the set: the best-case
        // grind target — exactly the "permanent seat" a vanity-ground low
        // tx_hash bought under the old fixed first-N prefix.
        let vanity = utxos
            .iter()
            .map(|u| u.id.to_bytes())
            .min()
            .expect("non-empty utxo set");

        let seeds: u8 = 48;
        let mut vanity_included = 0usize;
        let mut vanity_excluded = 0usize;
        let mut covered: std::collections::HashSet<[u8; 36]> = std::collections::HashSet::new();

        for s in 0..seeds {
            let prev = [s; 32];
            let cands = ledger
                .get_lottery_validation_candidates(height, &prev, &config)
                .unwrap();

            // The 10k cap is enforced when more are eligible.
            assert_eq!(cands.len(), TEST_LOTTERY_CAP);

            let ids: std::collections::HashSet<[u8; 36]> = cands.iter().map(|c| c.id).collect();
            // No duplicates within a single window (the two wraparound segments
            // are disjoint).
            assert_eq!(ids.len(), cands.len());

            if ids.contains(&vanity) {
                vanity_included += 1;
            } else {
                vanity_excluded += 1;
            }
            covered.extend(ids);
        }

        // Anti-grind: the lowest-hash UTXO is NOT guaranteed a seat — excluded
        // for at least one seed (old behavior: always included), yet it still
        // participates for some seeds.
        assert!(
            vanity_excluded > 0,
            "low-hash UTXO was a candidate for every seed (still grindable)"
        );
        assert!(
            vanity_included > 0,
            "low-hash UTXO never participated across the seed range"
        );

        // Coverage: over the seed range every eligible UTXO appears in some
        // window — no permanent exclusion.
        assert_eq!(
            covered.len(),
            n,
            "some eligible UTXOs were never selected for any seed"
        );
    }

    /// The seed-derived offset key is a pure function of `(prev_block_hash,
    /// height)`: identical inputs → identical 36-byte key, and changing either
    /// input changes the key. This is the determinism root for proposer ==
    /// validator candidate windows.
    #[test]
    fn lottery_candidate_offset_key_is_pure_and_sensitive() {
        let prev = [3u8; 32];
        let k = Ledger::lottery_candidate_offset_key(&prev, 100);
        assert_eq!(k, Ledger::lottery_candidate_offset_key(&prev, 100));
        assert_ne!(k, Ledger::lottery_candidate_offset_key(&prev, 101));
        assert_ne!(k, Ledger::lottery_candidate_offset_key(&[4u8; 32], 100));
    }

    // ------------------------------------------------------------------
    // Cluster-tag inflation guard (issue #576, H2-B3)
    // ------------------------------------------------------------------

    /// Build a `TxOutput` with a given amount and cluster tags. Stealth keys
    /// are deterministic functions of `seed` so distinct outputs index under
    /// distinct target keys.
    #[cfg(test)]
    fn mk_tagged_output(amount: u64, seed: u8, tags: ClusterTagVector) -> TxOutput {
        TxOutput {
            amount,
            target_key: [seed; 32],
            public_key: [seed.wrapping_add(100); 32],
            e_memo: None,
            cluster_tags: tags,
            kem_ciphertext: None,
        }
    }

    /// The bridge-import cluster of epoch 0 (#1857 Rule 2's one admitted
    /// output-only cluster for a block in the first import epoch). None of the
    /// C6 tests below name it; it only fills the new argument.
    #[cfg(test)]
    fn epoch0_import() -> u64 {
        bth_cluster_tax::import_cluster_id_for_height(0).0
    }

    /// Cluster tag vector attributing 100% of value to a single cluster.
    #[cfg(test)]
    fn full_tag(cluster: u64) -> ClusterTagVector {
        use bth_transaction_types::ClusterId;
        ClusterTagVector::from_pairs(&[(ClusterId(cluster), TAG_WEIGHT_SCALE)])
    }

    /// Unit test of the pure conservation-of-mass core
    /// ([`check_cluster_tag_inheritance`]): a tx whose outputs claim MORE
    /// cluster-tag mass than the inputs supply is rejected, while a legitimate
    /// decayed-inheritance tx (output mass <= input mass) is accepted. This is
    /// the integer/`BTreeMap` logic that the consensus path now enforces.
    #[test]
    fn check_cluster_tag_inheritance_rejects_inflation_accepts_decay() {
        use bth_transaction_types::ClusterId;

        // One ring, one member: 1_000_000 picocredits fully attributed to
        // cluster 1. input mass(cluster 1) = 1_000_000 * 1_000_000 /
        // TAG_WEIGHT_SCALE = 1_000_000 (per-ring max over a single member).
        let inputs = vec![vec![(full_tag(1), 1_000_000u64)]];

        // Legitimate: a decayed inheritance — fee burned, weight decayed to
        // 95%. Output mass = 990_000 * 950_000 / 1_000_000 = 940_500 <= input
        // mass, so it is accepted.
        let legit = vec![mk_tagged_output(
            990_000,
            1,
            ClusterTagVector::from_pairs(&[(ClusterId(1), 950_000)]),
        )];
        assert!(
            check_cluster_tag_inheritance(&inputs, &legit, epoch0_import()).is_ok(),
            "a legitimately decayed-inheritance tx must pass"
        );

        // Inflated: outputs claim 2x the input's cluster-1 mass out of thin
        // air. output mass = 2_000_000 > input mass 1_000_000 + tolerance →
        // rejected.
        let inflated = vec![mk_tagged_output(2_000_000, 2, full_tag(1))];
        let err = check_cluster_tag_inheritance(&inputs, &inflated, epoch0_import())
            .expect_err("a tag-inflated-output tx must be rejected");
        assert!(
            matches!(err, LedgerError::InvalidBlock(_)),
            "inflation must surface as InvalidBlock, got {:?}",
            err
        );
    }

    /// End-to-end through the ledger resolution path
    /// ([`Ledger::verify_cluster_tag_inheritance`]): the guard resolves the
    /// transaction's ring members against the committed UTXO set (the only
    /// deterministic, node-agnostic input set, since the real input is hidden
    /// among the decoys) and rejects a tx whose outputs inflate cluster-tag
    /// mass beyond the resolved ring's supply, while accepting a conserving
    /// tx. This exercises the exact wiring `add_block_inner` invokes.
    #[test]
    fn verify_cluster_tag_inheritance_resolves_ring_and_rejects_inflation() {
        use crate::transaction::{ClsagRingInput, Transaction as Tx, TxInputs};

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Two on-chain UTXOs, each 1_000_000 fully attributed to cluster 1.
        // The transaction's single ring references both. Under the #581
        // per-ring-maximum bound the resolved cluster-1 input ceiling is
        // max(1_000_000, 1_000_000) = 1_000_000 — NOT the old sum of
        // 2_000_000. This is exactly the decoy-inflation shape: one real
        // 1_000_000 input plus one cluster-1 decoy of equal mass.
        let utxo_outputs = [
            mk_tagged_output(1_000_000, 10, full_tag(1)),
            mk_tagged_output(1_000_000, 20, full_tag(1)),
        ];
        for (idx, output) in utxo_outputs.iter().enumerate() {
            let utxo = Utxo {
                id: UtxoId::new([idx as u8 + 50; 32], idx as u32),
                output: output.clone(),
                created_at: 0,
            };
            let mut wtxn = ledger.env.write_txn().unwrap();
            let bytes = bincode::serialize(&utxo).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &utxo.id.to_bytes(), &bytes)
                .unwrap();
            ledger.add_to_address_index(&mut wtxn, &utxo).unwrap();
            wtxn.commit().unwrap();
        }

        let ring: Vec<RingMember> = utxo_outputs.iter().map(RingMember::from_output).collect();
        let mk_input = || ClsagRingInput {
            ring: ring.clone(),
            key_image: [0u8; 32],
            commitment_key_image: [0u8; 32],
            clsag_signature: Vec::new(),
            pseudo_output_amount: 0,
        };

        // Conserving: output mass 1_000_000 <= per-ring-max ceiling 1_000_000.
        let legit_tx = Tx {
            inputs: TxInputs::new(vec![mk_input()]),
            outputs: vec![mk_tagged_output(1_000_000, 30, full_tag(1))],
            fee: 0,
            created_at_height: 0,
            settlement: None,
        };
        assert!(
            ledger.verify_cluster_tag_inheritance(&legit_tx, 0).is_ok(),
            "a conserving tx must pass the ledger-resolved guard"
        );

        // Decoy-sourced inflation (#581 regression): output mass 2_000_000.
        // Under the OLD sum-over-all-ring-members bound the ceiling was
        // 2_000_000 and this PASSED — the attacker attributed 2_000_000 of
        // cluster-1 mass to their output while spending a single 1_000_000
        // real input, sourcing the extra ceiling from a cluster-1 decoy. Under
        // the per-ring-maximum bound the ceiling is 1_000_000, so it is now
        // REJECTED.
        let decoy_inflated_tx = Tx {
            inputs: TxInputs::new(vec![mk_input()]),
            outputs: vec![mk_tagged_output(2_000_000, 35, full_tag(1))],
            fee: 0,
            created_at_height: 0,
            settlement: None,
        };
        let err = ledger
            .verify_cluster_tag_inheritance(&decoy_inflated_tx, 0)
            .expect_err("decoy-sourced tag inflation must now be rejected (#581)");
        assert!(
            matches!(err, LedgerError::InvalidBlock(_)),
            "decoy inflation must surface as InvalidBlock, got {:?}",
            err
        );

        // Inflated well past any ceiling: output mass 3_000_000 → rejected.
        let inflated_tx = Tx {
            inputs: TxInputs::new(vec![mk_input()]),
            outputs: vec![mk_tagged_output(3_000_000, 40, full_tag(1))],
            fee: 0,
            created_at_height: 0,
            settlement: None,
        };
        let err = ledger
            .verify_cluster_tag_inheritance(&inflated_tx, 0)
            .expect_err("a tag-inflated-output tx must be rejected by the ledger guard");
        assert!(
            matches!(err, LedgerError::InvalidBlock(_)),
            "inflation must surface as InvalidBlock, got {:?}",
            err
        );
    }

    /// #581 pure-function coverage of the per-ring-maximum input bound:
    /// (a) the ring-size inflation multiplier is gone, (b) multi-input
    /// transactions that legitimately combine cluster mass from several real
    /// inputs are NOT false-rejected (liveness).
    #[test]
    fn check_cluster_tag_inheritance_per_ring_max_bound() {
        use bth_transaction_types::{ClusterId, ClusterTagEntry};

        // (a) One ring of THREE cluster-1 decoys, each mass 1_000_000. The old
        // bound summed to 3_000_000; the per-ring maximum is 1_000_000. An
        // output claiming 3_000_000 of cluster-1 from this single ring (one
        // real 1_000_000 input + two cluster-1 decoys) is rejected.
        let one_ring_three_decoys = vec![vec![
            (full_tag(1), 1_000_000u64),
            (full_tag(1), 1_000_000u64),
            (full_tag(1), 1_000_000u64),
        ]];
        let inflated = vec![mk_tagged_output(3_000_000, 1, full_tag(1))];
        assert!(
            check_cluster_tag_inheritance(&one_ring_three_decoys, &inflated, epoch0_import())
                .is_err(),
            "ring-size-multiplied decoy inflation must be rejected (bound is the \
             per-ring max 1_000_000, not the sum 3_000_000)"
        );
        // The same ring legitimately supports an output up to its 1_000_000
        // ceiling.
        let at_ceiling = vec![mk_tagged_output(1_000_000, 2, full_tag(1))];
        assert!(
            check_cluster_tag_inheritance(&one_ring_three_decoys, &at_ceiling, epoch0_import())
                .is_ok(),
            "an output at the per-ring-max ceiling must pass"
        );

        // (b) Liveness: THREE separate rings, each a real 1_000_000 cluster-1
        // input (single-member rings). The bound is the SUM of the per-ring
        // maxima = 3_000_000, so a tx that legitimately merges all three real
        // inputs into a 3_000_000 cluster-1 output MUST pass — the per-ring
        // maximum must not collapse independent real inputs.
        let three_real_inputs = vec![
            vec![(full_tag(1), 1_000_000u64)],
            vec![(full_tag(1), 1_000_000u64)],
            vec![(full_tag(1), 1_000_000u64)],
        ];
        let merged = vec![mk_tagged_output(3_000_000, 3, full_tag(1))];
        assert!(
            check_cluster_tag_inheritance(&three_real_inputs, &merged, epoch0_import()).is_ok(),
            "merging three real single-input rings into one output must not \
             false-reject (bound = sum of per-ring maxima = 3_000_000)"
        );

        // (c) A background (untagged) real input with a cluster-1 decoy: the
        // ceiling is the decoy's mass (residual documented in #581), but it is
        // no longer ring-size-multiplied. An output above the single decoy's
        // mass is still rejected.
        let bg_input_one_decoy = vec![vec![
            (ClusterTagVector::empty(), 1_000_000u64),
            (full_tag(1), 1_000_000u64),
        ]];
        let over = vec![mk_tagged_output(
            1_500_000,
            4,
            ClusterTagVector::from_pairs(&[(ClusterId(1), TAG_WEIGHT_SCALE)]),
        )];
        assert!(
            check_cluster_tag_inheritance(&bg_input_one_decoy, &over, epoch0_import()).is_err(),
            "output above the single decoy's cluster-1 mass must be rejected"
        );

        // (d) Liveness under a duplicate-cluster-id member: a single member
        // whose tag vector carries cluster 1 twice (weights 400_000 + 600_000)
        // has cluster-1 mass 1_000_000 * (400_000 + 600_000) / SCALE =
        // 1_000_000. The per-member SUM must be used for the max, so the
        // ceiling is 1_000_000 and an output at 1_000_000 must PASS. A naive
        // per-entry max would have used max(400_000, 600_000) = 600_000 and
        // FALSE-REJECTED this valid tx — a consensus halt. We do not rely on
        // the tag-vector uniqueness invariant here.
        let mut dup_tags = ClusterTagVector::empty();
        dup_tags.entries.push(ClusterTagEntry {
            cluster_id: ClusterId(1),
            weight: 400_000,
        });
        dup_tags.entries.push(ClusterTagEntry {
            cluster_id: ClusterId(1),
            weight: 600_000,
        });
        let dup_entry_member = vec![vec![(dup_tags, 1_000_000u64)]];
        let at_full = vec![mk_tagged_output(1_000_000, 5, full_tag(1))];
        assert!(
            check_cluster_tag_inheritance(&dup_entry_member, &at_full, epoch0_import()).is_ok(),
            "a member's duplicate cluster entries must SUM (per-member mass), \
             not max — else a valid tx is false-rejected (#581 liveness)"
        );
    }

    // ========================================================================
    // H1-B4 consensus fee floor (issue #578, design #574)
    // ========================================================================

    /// Store on-chain UTXOs and return their ring members. Each entry is
    /// `(amount, created_at, cluster_id_or_0_for_background, seed)`.
    #[cfg(test)]
    fn seed_ring_utxos(ledger: &Ledger, specs: &[(u64, u64, u64, u8)]) -> Vec<RingMember> {
        use bth_transaction_types::ClusterId;
        let mut ring = Vec::new();
        for &(amount, created_at, cluster, seed) in specs {
            let tags = if cluster == 0 {
                ClusterTagVector::empty()
            } else {
                ClusterTagVector::from_pairs(&[(ClusterId(cluster), TAG_WEIGHT_SCALE)])
            };
            let output = mk_tagged_output(amount, seed, tags);
            let utxo = Utxo {
                id: UtxoId::new([seed; 32], 0),
                output: output.clone(),
                created_at,
            };
            let mut wtxn = ledger.env.write_txn().unwrap();
            let bytes = bincode::serialize(&utxo).unwrap();
            ledger
                .utxo_db
                .put(&mut wtxn, &utxo.id.to_bytes(), &bytes)
                .unwrap();
            ledger.add_to_address_index(&mut wtxn, &utxo).unwrap();
            wtxn.commit().unwrap();
            ring.push(RingMember::from_output(&output));
        }
        ring
    }

    #[cfg(test)]
    fn mk_transfer_tx(ring: Vec<RingMember>, outputs: Vec<TxOutput>, fee: u64) -> BothoTransaction {
        mk_transfer_tx_pseudo(ring, outputs, fee, 0)
    }

    /// [`mk_transfer_tx`] with the input's `pseudo_output_amount` set: the
    /// protocol 10.0.0 tag rules (#1687) read the ring members of that amount
    /// as the spend candidates and weight the input by it. `mk_transfer_tx`'s
    /// pseudo amount of 0 gives the input no value, so those rules are no-ops.
    #[cfg(test)]
    fn mk_transfer_tx_pseudo(
        ring: Vec<RingMember>,
        outputs: Vec<TxOutput>,
        fee: u64,
        pseudo_output_amount: u64,
    ) -> BothoTransaction {
        use crate::transaction::{ClsagRingInput, TxInputs};
        let input = ClsagRingInput {
            ring,
            key_image: [0u8; 32],
            commitment_key_image: [0u8; 32],
            clsag_signature: Vec::new(),
            pseudo_output_amount,
        };
        BothoTransaction {
            inputs: TxInputs::new(vec![input]),
            outputs,
            fee,
            created_at_height: 0,
            settlement: None,
        }
    }

    /// Like [`mk_transfer_tx`] but flags the tx as a #831 demurrage-settlement
    /// certifying `settled_value` (defaults to Σ output amounts).
    #[cfg(test)]
    fn mk_settlement_tx(
        ring: Vec<RingMember>,
        outputs: Vec<TxOutput>,
        fee: u64,
        settled_value: u64,
    ) -> BothoTransaction {
        mk_settlement_tx_pseudo(ring, outputs, fee, settled_value, 0)
    }

    /// [`mk_settlement_tx`] with the input's `pseudo_output_amount` set (the
    /// spent coin's amount, as C3 requires). Since protocol 10.0.0 (#1686)
    /// the ring floor weights each input by it, so a settlement whose price
    /// depends on the ring floor needs it.
    #[cfg(test)]
    fn mk_settlement_tx_pseudo(
        ring: Vec<RingMember>,
        outputs: Vec<TxOutput>,
        fee: u64,
        settled_value: u64,
        pseudo_output_amount: u64,
    ) -> BothoTransaction {
        let mut tx = mk_transfer_tx_pseudo(ring, outputs, fee, pseudo_output_amount);
        tx.settlement = Some(crate::transaction::SettlementInfo { settled_value });
        tx
    }

    /// A transfer tx with a fee one picocredit below the recomputed floor is
    /// rejected, while the same tx at exactly the floor is accepted. This is
    /// the core H1-B4 gate.
    #[test]
    fn consensus_fee_floor_rejects_under_fee_accepts_at_floor() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Background ring/outputs at a modest height: the floor is the pure
        // size/output base (demurrage is zero at factor 1x).
        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 0, 60)]);
        let outputs = vec![mk_tagged_output(900_000, 70, ClusterTagVector::empty())];
        let block_height = 1_000u64;

        // Recompute the floor and probe both sides of it.
        let floor = {
            let tx = mk_transfer_tx(ring.clone(), outputs.clone(), 0);
            ledger.consensus_fee_floor(&tx, block_height).unwrap()
        };
        assert!(floor > 0, "background floor should be a positive size fee");

        let under = mk_transfer_tx(ring.clone(), outputs.clone(), floor - 1);
        let err = ledger
            .verify_consensus_fee_floor(&under, block_height)
            .expect_err("a fee below the floor must be rejected");
        assert!(matches!(err, LedgerError::InvalidBlock(_)), "got {:?}", err);

        let at_floor = mk_transfer_tx(ring, outputs, floor);
        assert!(
            ledger
                .verify_consensus_fee_floor(&at_floor, block_height)
                .is_ok(),
            "a fee at exactly the floor must be accepted"
        );
    }

    /// The floor is a pure function of block + chain state: an independent
    /// recomputation yields the identical value (determinism contract, #574
    /// Q5).
    #[test]
    fn consensus_fee_floor_is_deterministic_recomputation() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger.set_cluster_wealth_for_test(7, 500_000_000).unwrap();

        let ring = seed_ring_utxos(&ledger, &[(50_000_000, 0, 7, 61), (1_000, 900, 0, 62)]);
        let outputs = vec![mk_tagged_output(40_000_000, 71, {
            use bth_transaction_types::ClusterId;
            ClusterTagVector::from_pairs(&[(ClusterId(7), TAG_WEIGHT_SCALE)])
        })];
        let tx = mk_transfer_tx(ring, outputs, 0);

        let a = ledger.consensus_fee_floor(&tx, 1_000).unwrap();
        let b = ledger.consensus_fee_floor(&tx, 1_000).unwrap();
        assert_eq!(a, b, "the floor must be reproducible bit-for-bit");
        assert!(a > 0);
    }

    /// H2/B1 demurrage@max: padding a wealthy old input's ring with fresh
    /// decoys no longer drives the demurrage clock (and therefore the
    /// floor) to zero. Contrast with the old value-weighted centroid, which
    /// the equal-value fresh decoys would have diluted ~91%.
    #[test]
    fn consensus_fee_floor_demurrage_at_max_resists_fresh_decoy_dilution() {
        use bth_transaction_types::ClusterId;
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        // A wealthy cluster so the factor floor lifts demurrage above zero.
        ledger
            .set_cluster_wealth_for_test(9, 10_000_000_000_000_000_000)
            .unwrap();

        // Height must be at/after the halving interval (~6.3M blocks) so
        // demurrage is active (zero during the bootstrap epoch by design —
        // MonetaryPolicy::demurrage_rate_bps).
        let block_height = 8_000_000u64;
        // Real input: old (created at height 0, ~one year+ of age), wealthy;
        // plus 10 fresh, equal-value decoys created at the current height.
        let mut specs = vec![(100_000_000u64, 0u64, 9u64, 80u8)];
        for i in 0..10u8 {
            specs.push((100_000_000, block_height, 9, 90 + i));
        }
        let ring = seed_ring_utxos(&ledger, &specs);
        let outputs = vec![mk_tagged_output(
            90_000_000,
            120,
            ClusterTagVector::from_pairs(&[(ClusterId(9), TAG_WEIGHT_SCALE)]),
        )];
        let tx = mk_transfer_tx(ring, outputs, 0);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();

        // Independently compute the base (no demurrage) to isolate the
        // demurrage contribution.
        let base_only = {
            use bth_cluster_tax::{FeeConfig, TransactionType};
            let fc = FeeConfig::default();
            let cw = ledger
                .effective_cluster_wealth_from_outputs(&tx.outputs)
                .unwrap();
            fc.minimum_fee_dynamic_with_outputs(
                TransactionType::Hidden,
                tx.estimate_size(),
                cw,
                tx.outputs.len(),
                0,
                CONSENSUS_FEE_BASE,
            )
        };
        let demurrage = floor - base_only;
        assert!(
            demurrage > 0,
            "max-quantile must recover the old real input's age so demurrage is charged \
             despite the fresh decoys (demurrage={demurrage}, floor={floor}, base={base_only})"
        );

        // Contrast: the OLD value-weighted centroid kernel would have been
        // diluted ~91% by the 10 equal-value fresh decoys, so the demurrage it
        // implies is far smaller than the max-quantile's. This is the exact H2
        // vector the cutover closes.
        let age_members: Vec<(u64, u64)> = {
            let mut v = vec![(100_000_000u64, 0u64)];
            for _ in 0..10 {
                v.push((100_000_000, block_height));
            }
            v
        };
        let mean_age = bth_cluster_tax::ring_elapsed_centroid(&age_members, block_height);
        let max_age = bth_cluster_tax::ring_elapsed_quantile(
            &age_members,
            block_height,
            CONSENSUS_RING_AGE_QUANTILE_BPS,
        );
        assert!(
            max_age > mean_age * 8,
            "the max-quantile age {max_age} must dwarf the diluted mean {mean_age}"
        );
    }

    /// B2 factor floor: outputs tagged as background (factor 1x) over a WEALTHY
    /// ring cannot escape the wealthy-ring demurrage factor — the floor still
    /// charges demurrage.
    #[test]
    fn consensus_fee_floor_factor_floor_binds_background_outputs() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(5, 10_000_000_000_000_000_000)
            .unwrap();

        // Past the halving interval so demurrage is active (see the note in the
        // decoy-dilution test above).
        let block_height = 8_000_000u64;
        // Ring members carry a wealthy cluster's tags and are old.
        let ring = seed_ring_utxos(&ledger, &[(100_000_000, 0, 5, 40), (100_000_000, 0, 5, 41)]);
        // Outputs claim BACKGROUND (untagged) -> claimed factor is 1x -> zero
        // demurrage on the claim alone. The ring-centroid floor must override.
        let outputs = vec![mk_tagged_output(90_000_000, 130, ClusterTagVector::empty())];
        let tx = mk_transfer_tx_pseudo(ring, outputs, 0, 100_000_000);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = {
            use bth_cluster_tax::{FeeConfig, TransactionType};
            let fc = FeeConfig::default();
            // Background outputs -> effective wealth 0 -> factor 1x base.
            fc.minimum_fee_dynamic_with_outputs(
                TransactionType::Hidden,
                tx.estimate_size(),
                0,
                tx.outputs.len(),
                0,
                CONSENSUS_FEE_BASE,
            )
        };
        assert!(
            floor > base_only,
            "the wealthy ring's implied factor must floor the background claim and \
             charge demurrage (floor={floor}, base={base_only})"
        );
    }

    /// Recompute the pure base minimum fee (no demurrage) for a tx, so a test
    /// can isolate the demurrage contribution of the consensus floor.
    #[cfg(test)]
    fn base_only_fee(ledger: &Ledger, tx: &BothoTransaction) -> u64 {
        use bth_cluster_tax::{FeeConfig, TransactionType};
        let fc = FeeConfig::default();
        let cw = ledger
            .effective_cluster_wealth_from_outputs(&tx.outputs)
            .unwrap();
        fc.minimum_fee_dynamic_with_outputs(
            TransactionType::Hidden,
            tx.estimate_size(),
            cw,
            tx.outputs.len(),
            tx.outputs.iter().filter(|o| o.has_memo()).count(),
            CONSENSUS_FEE_BASE,
        )
    }

    /// #925: spending a YOUNG wealthy coin to a background output — the #834
    /// background-reset exploit — is now PRICED at the capitalized reset even
    /// though the accrued-to-date demurrage is ≈0 (elapsed ≈ 0). This is the
    /// consensus analog of `demurrage_background_reset_leak_is_real`.
    #[test]
    fn consensus_fee_floor_prices_young_wealthy_to_background_downgrade() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        // Wealthy cluster 7 (10M BTH in picocredits).
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();

        // Demurrage active (past the halving interval).
        let block_height = 8_000_000u64;
        // The real input is YOUNG: created at the current height (age 0), and
        // wealthy (tagged to cluster 7). Fresh wealthy decoys too — the whole
        // ring is young.
        let mut specs = vec![(100_000_000u64, block_height, 7u64, 70u8)];
        for i in 0..10u8 {
            specs.push((100_000_000, block_height, 7, 71 + i));
        }
        let ring = seed_ring_utxos(&ledger, &specs);
        // Output: fully background (the deflating downgrade).
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 140, ClusterTagVector::empty())];
        let tx = mk_transfer_tx_pseudo(ring, outputs, 0, 100_000_000);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = base_only_fee(&ledger, &tx);
        let demurrage = floor - base_only;

        assert!(
            demurrage > 0,
            "the young-wealthy→background downgrade must be priced (leak closed): \
             demurrage={demurrage}"
        );

        // The charge equals the capitalized reset over SETTLEMENT_HORIZON_BLOCKS,
        // computed from the same public inputs.
        let policy = crate::monetary::mainnet_policy();
        let rate = policy.demurrage_rate_bps(block_height);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let floor_factor =
            bth_cluster_tax::ring_centroid_implied_factor(&[(output_sum, 10u128.pow(19))], &curve);
        assert_eq!(floor_factor, 5745, "10M-BTH cluster floors at 5.745×");
        let expected = bth_cluster_tax::capitalized_reset_charge(
            output_sum,
            floor_factor,
            bth_cluster_tax::demurrage::FACTOR_SCALE, // background 1× declared
            bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
            rate,
            bpy,
        );
        assert_eq!(
            demurrage, expected,
            "downgrade charge must equal the capitalized reset ({expected})"
        );

        // Determinism: proposer and validators recompute the identical verdict.
        let again = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        assert_eq!(floor, again, "consensus floor must be deterministic");
    }

    // ---- #1686: the amount-matched ring floor (protocol 10.0.0) ----

    /// A multi-input transfer: one CLSAG input per `(ring, pseudo amount)`.
    #[cfg(test)]
    fn mk_multi_input_tx(
        inputs: Vec<(Vec<RingMember>, u64)>,
        outputs: Vec<TxOutput>,
    ) -> BothoTransaction {
        use crate::transaction::{ClsagRingInput, TxInputs};
        let inputs = inputs
            .into_iter()
            .enumerate()
            .map(|(i, (ring, pseudo_output_amount))| ClsagRingInput {
                ring,
                key_image: [i as u8; 32],
                commitment_key_image: [i as u8; 32],
                clsag_signature: Vec::new(),
                pseudo_output_amount,
            })
            .collect();
        BothoTransaction {
            inputs: TxInputs::new(inputs),
            outputs,
            fee: 0,
            created_at_height: 0,
            settlement: None,
        }
    }

    /// The capitalized downgrade charge on `output_sum` from `floor_factor` to
    /// background at `block_height`: what the consensus floor collects for a
    /// young coin spent to background outputs.
    #[cfg(test)]
    fn background_downgrade_charge(output_sum: u64, floor_factor: u64, block_height: u64) -> u64 {
        let policy = crate::monetary::mainnet_policy();
        bth_cluster_tax::capitalized_reset_charge(
            output_sum,
            floor_factor,
            bth_cluster_tax::demurrage::FACTOR_SCALE,
            bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
            policy.exit_pricing_rate_bps(block_height),
            (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1),
        )
    }

    /// #1686: the #925 downgrade charge can no longer be diluted with
    /// high-value background decoys. The issue's table (ring 20, a young coin
    /// from a 10M BTH cluster, 19 background decoys, background outputs): the
    /// pre-10.0.0 pooled value-weighted mean floored these at 4162 / 1441 /
    /// 1000 (6.32% / 0.88% / 0% of value instead of 9.49%). The amount-matched
    /// max reads only the members of the coin's own amount, so every row pays
    /// the undiluted charge at 5.745x.
    #[test]
    fn consensus_fee_floor_factor_floor_resists_value_dilution() {
        use bth_cluster_tax::PICO_PER_BTH;
        let bth = PICO_PER_BTH as u64;
        let block_height = 8_000_000u64;
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let w: u128 = 10_000_000 * PICO_PER_BTH;
        assert_eq!(curve.factor(w), 5745);

        for (row, &(coin, decoy, old_floor)) in [
            (1_000 * bth, 2_000 * bth, 4162u64),
            (10 * bth, 2_000 * bth, 1441),
            (bth, 100_000 * bth, 1000),
        ]
        .iter()
        .enumerate()
        {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open(dir.path()).unwrap();
            ledger.set_cluster_wealth_for_test(7, w).unwrap();
            let base = 40 * row as u8;
            // The real coin is young (age 0), so only the capitalized
            // downgrade term can charge it.
            let mut specs = vec![(coin, block_height, 7u64, base)];
            for i in 0..19u8 {
                specs.push((decoy, block_height, 0, base + 1 + i));
            }
            let ring = seed_ring_utxos(&ledger, &specs);
            let output_sum = coin / 10 * 9;
            let outputs = vec![mk_tagged_output(output_sum, 200, ClusterTagVector::empty())];
            let tx = mk_transfer_tx_pseudo(ring, outputs, 0, coin);

            // The pre-10.0.0 rule, for the record: diluted.
            let pooled: Vec<(u64, u128)> = specs
                .iter()
                .map(|&(a, _, c, _)| (a, if c == 0 { 0 } else { w }))
                .collect();
            assert_eq!(
                bth_cluster_tax::ring_centroid_implied_factor(&pooled, &curve),
                old_floor,
                "row {row}: the old pooled floor"
            );

            let demurrage = ledger.consensus_fee_floor(&tx, block_height).unwrap()
                - base_only_fee(&ledger, &tx);
            let undiluted = background_downgrade_charge(output_sum, 5745, block_height);
            assert!(undiluted > 0);
            assert_eq!(
                demurrage, undiluted,
                "row {row}: the diluted ring must pay the undiluted 5.745x charge"
            );
            assert!(
                demurrage > background_downgrade_charge(output_sum, old_floor, block_height),
                "row {row}: strictly more than the pre-10.0.0 diluted charge"
            );
        }
    }

    /// #1686 boundary: decoys of EXACTLY the coin's amount are spend
    /// candidates too, so a spender can always pad the candidate set. The max
    /// ignores background candidates (the amount-matched MEAN would have
    /// collected only 1/20 of the wealth here), and a wealthier same-amount
    /// decoy only raises the floor.
    #[test]
    fn consensus_fee_floor_ring_floor_resists_same_amount_decoys() {
        use bth_cluster_tax::PICO_PER_BTH;
        let bth = PICO_PER_BTH as u64;
        let block_height = 8_000_000u64;
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000 * PICO_PER_BTH)
            .unwrap();
        ledger
            .set_cluster_wealth_for_test(9, 1_000_000_000 * PICO_PER_BTH)
            .unwrap();
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let coin = 10 * bth;
        let output_sum = 9 * bth;
        let charge_of = |specs: &[(u64, u64, u64, u8)]| {
            let ring = seed_ring_utxos(&ledger, specs);
            let outputs = vec![mk_tagged_output(output_sum, 200, ClusterTagVector::empty())];
            let tx = mk_transfer_tx_pseudo(ring, outputs, 0, coin);
            ledger.consensus_fee_floor(&tx, block_height).unwrap() - base_only_fee(&ledger, &tx)
        };

        // 19 background decoys of the coin's exact amount.
        let mut specs = vec![(coin, block_height, 7u64, 1u8)];
        for i in 0..19u8 {
            specs.push((coin, block_height, 0, 2 + i));
        }
        assert_eq!(
            charge_of(&specs),
            background_downgrade_charge(output_sum, 5745, block_height),
            "same-amount background decoys must not dilute the floor"
        );

        // One same-amount decoy from a wealthier cluster raises it to that
        // cluster's factor: candidates can only push the floor up.
        specs[7] = (coin, block_height, 9, 60);
        let wealthier = curve.factor(1_000_000_000 * PICO_PER_BTH);
        assert!(wealthier > 5745);
        assert_eq!(
            charge_of(&specs),
            background_downgrade_charge(output_sum, wealthier, block_height)
        );
    }

    /// #1686 boundary: an honest two-input blend (a wealthy coin and a
    /// background coin of the same value, outputs carrying the wallet's
    /// decayed merge) is charged exactly what the same transaction with
    /// decoy-free rings is charged, even with wealthy decoys of other amounts
    /// in both rings. A pooled max (or pooled amount-matched max) would price
    /// the background input at the wealthy class. Unequal input values weight
    /// the floor by pseudo amount, matching the claimed side.
    #[test]
    fn consensus_fee_floor_multi_input_blend_has_no_honest_overcharge() {
        use bth_cluster_tax::PICO_PER_BTH;
        use bth_transaction_types::ClusterId;
        let bth = PICO_PER_BTH as u64;
        let block_height = 8_000_000u64;
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000 * PICO_PER_BTH)
            .unwrap();
        ledger
            .set_cluster_wealth_for_test(9, 1_000_000_000 * PICO_PER_BTH)
            .unwrap();
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();

        let mut seed = 0u8;
        let mut next_seed = || {
            seed += 1;
            seed
        };
        for (v_wealthy, v_background) in [(100 * bth, 100 * bth), (30 * bth, 270 * bth)] {
            // Real members (old enough to accrue, so both demurrage terms are
            // exercised) and decoys of other amounts, some from wealthier
            // clusters than the real coins.
            let real_a = (v_wealthy, 0u64, 7u64, next_seed());
            let real_b = (v_background, 0u64, 0u64, next_seed());
            let mut ring_a = vec![real_a];
            let mut ring_b = vec![real_b];
            for i in 0..19u64 {
                let cluster = [0u64, 7, 9][(i % 3) as usize];
                ring_a.push((v_wealthy + (i + 1) * bth, i * 1_000, cluster, next_seed()));
                ring_b.push((
                    v_background + (i + 1) * bth,
                    i * 1_000,
                    cluster,
                    next_seed(),
                ));
            }
            let members_a = seed_ring_utxos(&ledger, &ring_a);
            let members_b = seed_ring_utxos(&ledger, &ring_b);

            // The honest wallet's outputs: the value-weighted merge of the
            // inputs' tags with the 5% per-transfer decay.
            let total = v_wealthy + v_background;
            let weight =
                ((v_wealthy as u128 * TAG_WEIGHT_SCALE as u128 / total as u128) * 95 / 100) as u32;
            let tags = ClusterTagVector::from_pairs(&[(ClusterId(7), weight)]);
            let outputs = vec![
                mk_tagged_output(total / 2, 201, tags.clone()),
                mk_tagged_output(total / 2 - bth, 202, tags),
            ];

            let tx = mk_multi_input_tx(
                vec![
                    (members_a.clone(), v_wealthy),
                    (members_b.clone(), v_background),
                ],
                outputs.clone(),
            );
            let oracle = mk_multi_input_tx(
                vec![
                    (vec![members_a[0].clone()], v_wealthy),
                    (vec![members_b[0].clone()], v_background),
                ],
                outputs,
            );

            // The floor is the pseudo-weighted mean wealth of the real inputs.
            let floor = ledger
                .ring_floored_factor_for_tx(bth_cluster_tax::FACTOR_SCALE, &tx, &curve)
                .unwrap();
            let expected_wealth = 10_000_000 * PICO_PER_BTH * v_wealthy as u128 / total as u128;
            assert_eq!(floor, curve.factor(expected_wealth));
            assert_eq!(
                floor,
                ledger
                    .ring_floored_factor_for_tx(bth_cluster_tax::FACTOR_SCALE, &oracle, &curve)
                    .unwrap()
            );
            // The pooled rules over-charge it: the wealthy-cluster decoys
            // (and, pooled across inputs, the wealthy real coin) price the
            // background input's value.
            assert!(floor < curve.factor(10_000_000 * PICO_PER_BTH));

            // Same demurrage, and therefore no honest over-charge (the
            // size-based base differs only because the oracle's rings are
            // smaller).
            let demurrage = |t: &BothoTransaction| {
                ledger.consensus_fee_floor(t, block_height).unwrap() - base_only_fee(&ledger, t)
            };
            assert!(demurrage(&oracle) > 0, "old wealthy value accrues");
            assert_eq!(
                demurrage(&tx),
                demurrage(&oracle),
                "decoys of other amounts must not change an honest blend's charge"
            );
        }
    }

    // ---- #1695: shared consensus fee model golden vectors ----

    /// Resolve the ledger-side inputs of `consensus_fee_floor` for `tx` (the
    /// output-tag wealth, the composed ring-centroid + import floor factor and
    /// the max-quantile ring age) and feed them to the pure
    /// `bth_cluster_tax::consensus_fee_model`. `ring_specs` are the
    /// `(amount, created_at, ...)` specs the ring was seeded from.
    #[cfg(test)]
    fn consensus_fee_model_for_tx(
        ledger: &Ledger,
        tx: &BothoTransaction,
        ring_specs: &[(u64, u64, u64, u8)],
        block_height: u64,
        mode: bth_cluster_tax::FeeModelMode,
    ) -> u64 {
        use bth_cluster_tax::{
            consensus_fee_model, ClaimedClass, ConsensusFeeInputs, ConsensusFeeParams, FeeConfig,
        };
        let fc = FeeConfig::default();
        let claimed_wealth = ledger
            .effective_cluster_wealth_from_outputs(&tx.outputs)
            .unwrap();
        // Ring floor over the seeded ring members, read through the input's
        // pseudo-output amount (claimed factor 1× so only the ring floor is
        // returned; the model applies the `max(claimed, floor)` itself), then
        // the bridge-import floor.
        let pseudo = tx.inputs.clsag()[0].pseudo_output_amount;
        let ring_tags: Vec<(u64, ClusterTagVector)> = ring_specs
            .iter()
            .map(|&(amount, _, cluster, _)| {
                let tags = if cluster == 0 {
                    ClusterTagVector::empty()
                } else {
                    full_tag(cluster)
                };
                (amount, tags)
            })
            .collect();
        let ring_refs: Vec<(u64, &ClusterTagVector)> =
            ring_tags.iter().map(|(v, t)| (*v, t)).collect();
        let ring_floor = ledger
            .ring_floored_factor(
                bth_cluster_tax::FACTOR_SCALE,
                &[(pseudo, &ring_refs[..])],
                &fc.cluster_curve,
            )
            .unwrap();
        let floor = ring_floor.max(
            ledger
                .import_floor_factor_from_outputs(&tx.outputs)
                .unwrap()
                .max(ledger.import_floor_factor_from_inputs(tx).unwrap()),
        );
        let ages: Vec<(u64, u64)> = ring_specs.iter().map(|&(a, c, _, _)| (a, c)).collect();
        let elapsed = bth_cluster_tax::ring_elapsed_quantile(
            &ages,
            block_height,
            CONSENSUS_RING_AGE_QUANTILE_BPS,
        );
        let inputs = ConsensusFeeInputs {
            size: tx.estimate_size(),
            n_out: tx.outputs.len(),
            n_memo: tx.outputs.iter().filter(|o| o.has_memo()).count(),
            claimed: ClaimedClass::Wealth(claimed_wealth),
            floor,
            elapsed,
            height: block_height,
            output_sum: tx.outputs.iter().map(|o| o.amount).sum(),
        };
        let params = ConsensusFeeParams::from_policy(&crate::monetary::mainnet_policy(), mode);
        consensus_fee_model(&inputs, &params)
    }

    /// #1695 golden vectors: the sims' shared `consensus_fee_model` reproduces
    /// `Ledger::consensus_fee_floor` within 1 pico across background,
    /// mid-wealth, high-wealth (accrued demurrage), memo, n_out > 10 (the
    /// `min(n,10)²` cap), young-coin downgrade (capitalized term) and
    /// bridge-import-floor transactions, plus epoch-0 in-class, downgrade and
    /// import-floor vectors (#1685). The vectors are recomputed from the
    /// ledger every run, so drift on either side fails CI.
    #[test]
    fn consensus_fee_model_matches_ledger_floor_golden_vectors() {
        use bth_cluster_tax::{consensus_tx_size_bytes, FeeModelMode, PICO_PER_BTH};
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let bth = PICO_PER_BTH as u64;
        // Cluster 3: mid wealth (100k BTH, the curve midpoint). Cluster 7:
        // high wealth (10M BTH). Cluster 11: a recorded bridge-import cluster.
        ledger
            .set_cluster_wealth_for_test(3, 100_000 * PICO_PER_BTH)
            .unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000 * PICO_PER_BTH)
            .unwrap();
        ledger
            .set_cluster_wealth_for_test(11, 50 * PICO_PER_BTH)
            .unwrap();
        ledger.record_bridge_import_cluster_for_test(11).unwrap();

        let h = 8_000_000u64; // epoch 1: demurrage active
        let e0 = 1_000_000u64; // epoch 0: in-class holiday, exit pricing on
        let memo = || {
            Some(
                bth_transaction_clsag::EncryptedMemo::from_bytes(
                    &[7u8; bth_transaction_clsag::ENCRYPTED_MEMO_SIZE],
                )
                .unwrap(),
            )
        };

        struct Vector {
            name: &'static str,
            ring: Vec<(u64, u64, u64, u8)>,
            outputs: Vec<TxOutput>,
            height: u64,
            expect_demurrage: bool,
        }
        let mut vectors = vec![
            Vector {
                name: "background",
                ring: vec![(10 * bth, 0, 0, 1)],
                outputs: vec![
                    mk_tagged_output(6 * bth, 101, ClusterTagVector::empty()),
                    mk_tagged_output(3 * bth, 102, ClusterTagVector::empty()),
                ],
                height: 1_000,
                expect_demurrage: false,
            },
            Vector {
                name: "mid-wealth, old",
                ring: vec![(1_000 * bth, 0, 3, 2), (1_000 * bth, 100, 3, 3)],
                outputs: vec![mk_tagged_output(900 * bth, 103, full_tag(3))],
                height: h,
                expect_demurrage: true,
            },
            Vector {
                name: "high-wealth factor, old (accrued)",
                ring: vec![(100_000 * bth, 0, 7, 4), (5 * bth, h, 0, 5)],
                outputs: vec![mk_tagged_output(90_000 * bth, 104, full_tag(7))],
                height: h,
                expect_demurrage: true,
            },
            Vector {
                name: "memo outputs",
                ring: vec![(10 * bth, 0, 0, 6)],
                outputs: vec![
                    mk_tagged_output(5 * bth, 105, ClusterTagVector::empty()),
                    mk_tagged_output(4 * bth, 106, ClusterTagVector::empty()),
                ],
                height: h,
                expect_demurrage: false,
            },
            Vector {
                name: "n_out = 12 (min(n,10)^2 cap)",
                ring: vec![(100 * bth, 0, 0, 7)],
                outputs: (0..12u8)
                    .map(|i| mk_tagged_output(5 * bth, 110 + i, ClusterTagVector::empty()))
                    .collect(),
                height: h,
                expect_demurrage: false,
            },
            Vector {
                name: "young wealthy -> background downgrade (capitalized)",
                ring: (0..11u8).map(|i| (100 * bth, h, 7, 20 + i)).collect(),
                outputs: vec![mk_tagged_output(90 * bth, 130, ClusterTagVector::empty())],
                height: h,
                expect_demurrage: true,
            },
            Vector {
                name: "bridge-import floor",
                ring: vec![(10 * bth, h - 10, 11, 40)],
                outputs: vec![mk_tagged_output(9 * bth, 131, full_tag(11))],
                height: h,
                expect_demurrage: true,
            },
            // #1685: epoch 0. In-class accrual is on holiday; the exit charges
            // (downgrade, import toll) are priced at the exit-pricing rate.
            Vector {
                name: "epoch 0: high-wealth old in-class (holiday)",
                ring: vec![(100_000 * bth, 0, 7, 50), (5 * bth, e0, 0, 51)],
                outputs: vec![mk_tagged_output(90_000 * bth, 132, full_tag(7))],
                height: e0,
                expect_demurrage: false,
            },
            Vector {
                name: "epoch 0: young wealthy -> background downgrade",
                ring: (0..11u8).map(|i| (100 * bth, e0, 7, 52 + i)).collect(),
                outputs: vec![mk_tagged_output(90 * bth, 133, ClusterTagVector::empty())],
                height: e0,
                expect_demurrage: true,
            },
            Vector {
                name: "epoch 0: bridge-import floor",
                ring: vec![(10 * bth, e0 - 10, 11, 63)],
                outputs: vec![mk_tagged_output(9 * bth, 134, full_tag(11))],
                height: e0,
                expect_demurrage: true,
            },
        ];
        // Memo vector: one of the two outputs carries a memo.
        vectors[3].outputs[0].e_memo = memo();

        for v in &vectors {
            let ring = seed_ring_utxos(&ledger, &v.ring);
            // The first ring spec is the spent coin: its amount is the input's
            // pseudo-output amount, as C3 requires of a real transaction. The
            // protocol 10.0.0 ring floor (#1686) weights the input by it.
            let tx = mk_transfer_tx_pseudo(ring, v.outputs.clone(), 0, v.ring[0].0);
            let n_memo = tx.outputs.iter().filter(|o| o.has_memo()).count();
            // Size-estimate drift guard: the sims price `consensus_tx_size_bytes`.
            assert_eq!(
                tx.estimate_size(),
                consensus_tx_size_bytes(1, tx.outputs.len(), n_memo),
                "{}: size estimate drifted from cluster_tax::consensus_tx_size_bytes",
                v.name
            );
            let floor = ledger.consensus_fee_floor(&tx, v.height).unwrap();
            let model = consensus_fee_model_for_tx(
                &ledger,
                &tx,
                &v.ring,
                v.height,
                FeeModelMode::ConsensusOnly,
            );
            assert!(
                floor.abs_diff(model) <= 1,
                "{}: model {model} != ledger floor {floor}",
                v.name
            );
            let base = base_only_fee(&ledger, &tx);
            assert_eq!(
                floor > base,
                v.expect_demurrage,
                "{}: demurrage presence (floor {floor}, base {base})",
                v.name
            );
            // Relay mode is exactly max(floor, MIN_TX_FEE).
            let relay = consensus_fee_model_for_tx(
                &ledger,
                &tx,
                &v.ring,
                v.height,
                FeeModelMode::ConsensusPlusRelayMin,
            );
            assert_eq!(
                relay,
                model.max(bth_transaction_clsag::MIN_TX_FEE),
                "{}",
                v.name
            );
        }
    }

    /// #1697: the pure ledger mirrors in `bth_cluster_tax::fee_floor_inputs`
    /// (which the bridge-import calibration sim runs on) reproduce the
    /// ledger's own resolution exactly, over deterministic sampled inputs:
    /// the writer's per-output wealth accumulation, the output-tag claimed
    /// wealth, the bridge-import floor blend, the ring-centroid floor, and the
    /// full consensus fee floor fed through `consensus_fee_model`.
    #[test]
    fn fee_floor_inputs_match_ledger_for_sampled_inputs() {
        use bth_cluster_tax::{
            consensus_fee_model,
            fee_floor_inputs::{
                effective_cluster_wealth_from_outputs as mirror_claimed,
                import_floor_factor_from_outputs as mirror_import_floor,
                output_wealth_contributions, ring_floor_factor,
            },
            resolve_fee_floor, ClaimedClass, ConsensusFeeInputs, ConsensusFeeParams, FeeConfig,
            FeeModelMode, FloorOutput, TagPair, PICO_PER_BTH,
        };
        use bth_transaction_types::ClusterId;

        let mut x: u64 = 0x1697_D1CE_5EED_0001;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let clusters = [3u64, 5, 7, 11, 13];
        let imports = [5u64, 13];
        let fc = FeeConfig::default();
        let h = 8_000_000u64; // epoch 1: demurrage active

        for sample in 0..24u64 {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open(dir.path()).unwrap();
            let mut wealth: std::collections::BTreeMap<u64, u128> = Default::default();
            for &c in &clusters {
                let w = (next() % 50_000_000) as u128 * PICO_PER_BTH / 10;
                ledger.set_cluster_wealth_for_test(c, w).unwrap();
                wealth.insert(c, w);
            }
            for &c in &imports {
                ledger.record_bridge_import_cluster_for_test(c).unwrap();
            }
            let random_tags = |next: &mut dyn FnMut() -> u64| -> Vec<TagPair> {
                let n = (next() % 4) as usize;
                let mut left = TAG_WEIGHT_SCALE;
                let mut tags: Vec<TagPair> = Vec::new();
                for &c in clusters.iter().skip((next() % 2) as usize).take(n) {
                    let w = (next() as u32 % left.max(1)).max(1_000).min(left);
                    if w >= 1_000 {
                        tags.push((c, w));
                        left -= w;
                    }
                }
                tags
            };
            let to_vec = |tags: &[TagPair]| {
                ClusterTagVector::from_pairs(
                    &tags
                        .iter()
                        .map(|&(c, w)| (ClusterId(c), w))
                        .collect::<Vec<_>>(),
                )
            };

            // Outputs with random multi-cluster tags.
            let n_out = 1 + (next() % 3) as usize;
            let out_tags: Vec<Vec<TagPair>> = (0..n_out).map(|_| random_tags(&mut next)).collect();
            let outputs: Vec<TxOutput> = out_tags
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let amount = 1 + next() % (1_000_000 * PICO_PER_BTH as u64);
                    mk_tagged_output(amount, 150 + i as u8, to_vec(t))
                })
                .collect();
            // Canonicalize through `from_pairs` exactly as the ledger sees it.
            let canon: Vec<Vec<TagPair>> = outputs
                .iter()
                .map(|o| {
                    o.cluster_tags
                        .entries
                        .iter()
                        .map(|e| (e.cluster_id.0, e.weight))
                        .collect()
                })
                .collect();
            let floor_outs: Vec<FloorOutput<'_>> = outputs
                .iter()
                .zip(&canon)
                .map(|(o, t)| FloorOutput {
                    amount: o.amount,
                    tags: t,
                })
                .collect();
            let w_of = |c: u64| wealth.get(&c).copied().unwrap_or(0);
            let is_imp = |c: u64| imports.contains(&c);

            assert_eq!(
                ledger
                    .effective_cluster_wealth_from_outputs(&outputs)
                    .unwrap(),
                mirror_claimed(&floor_outs, &w_of),
                "sample {sample}: claimed wealth"
            );
            assert_eq!(
                ledger.import_floor_factor_from_outputs(&outputs).unwrap(),
                mirror_import_floor(&floor_outs, &is_imp),
                "sample {sample}: import floor"
            );

            // Ring members with random multi-cluster tags (centroid floor).
            let ring_tags: Vec<(u64, Vec<TagPair>)> = (0..1 + next() % 5)
                .map(|_| {
                    let t = random_tags(&mut next);
                    let canon: Vec<TagPair> = to_vec(&t)
                        .entries
                        .iter()
                        .map(|e| (e.cluster_id.0, e.weight))
                        .collect();
                    (1 + next() % (100_000 * PICO_PER_BTH as u64), canon)
                })
                .collect();
            let ring_vecs: Vec<(u64, ClusterTagVector)> =
                ring_tags.iter().map(|(v, t)| (*v, to_vec(t))).collect();
            let ring_refs: Vec<(u64, &ClusterTagVector)> =
                ring_vecs.iter().map(|(v, t)| (*v, t)).collect();
            let ring_slices: Vec<(u64, &[TagPair])> =
                ring_tags.iter().map(|(v, t)| (*v, t.as_slice())).collect();
            // Two inputs over the sampled members (#1686: per input max over
            // the amount-matched members, value-weighted by pseudo amount).
            // Each input's pseudo amount is one of its own members' amounts,
            // or an unmatched amount (the whole-ring fallback) one time in 4.
            let cut = ring_slices.len().div_ceil(2);
            let mut pseudo_of = |members: &[(u64, &[TagPair])]| -> u64 {
                if members.is_empty() || next() % 4 == 0 {
                    1 + next() % (100_000 * PICO_PER_BTH as u64)
                } else {
                    members[(next() % members.len() as u64) as usize].0
                }
            };
            let (p1, p2) = (
                pseudo_of(&ring_slices[..cut]),
                pseudo_of(&ring_slices[cut..]),
            );
            let mirror_rings = [
                bth_cluster_tax::SpendRing {
                    pseudo_amount: p1,
                    members: &ring_slices[..cut],
                },
                bth_cluster_tax::SpendRing {
                    pseudo_amount: p2,
                    members: &ring_slices[cut..],
                },
            ];
            assert_eq!(
                ledger
                    .ring_floored_factor(
                        bth_cluster_tax::FACTOR_SCALE,
                        &[(p1, &ring_refs[..cut]), (p2, &ring_refs[cut..])],
                        &fc.cluster_curve
                    )
                    .unwrap(),
                ring_floor_factor(&mirror_rings, &w_of, &fc.cluster_curve)
                    .max(bth_cluster_tax::FACTOR_SCALE),
                "sample {sample}: ring floor"
            );

            // Full consensus fee floor: seeded single-cluster ring members,
            // the random outputs, resolved by the mirror and priced by the
            // shared model.
            let ring_specs: Vec<(u64, u64, u64, u8)> = (0..1 + next() % 4)
                .map(|i| {
                    let c = match next() % 3 {
                        0 => 0,
                        _ => clusters[(next() % clusters.len() as u64) as usize],
                    };
                    (
                        1 + next() % (100_000 * PICO_PER_BTH as u64),
                        h - next() % 1_000_000,
                        c,
                        10 + i as u8,
                    )
                })
                .collect();
            let ring = seed_ring_utxos(&ledger, &ring_specs);
            // The pseudo-output amount picks the spend candidates (#1687).
            let pseudo = ring_specs[(next() % ring_specs.len() as u64) as usize].0;
            let tx = mk_transfer_tx_pseudo(ring, outputs.clone(), 0, pseudo);
            let member_tags: Vec<(u64, Vec<TagPair>)> = ring_specs
                .iter()
                .map(|&(a, _, c, _)| {
                    (
                        a,
                        if c == 0 {
                            Vec::new()
                        } else {
                            vec![(c, TAG_WEIGHT_SCALE)]
                        },
                    )
                })
                .collect();
            let member_slices: Vec<(u64, &[TagPair])> = member_tags
                .iter()
                .map(|(v, t)| (*v, t.as_slice()))
                .collect();
            let rings = [bth_cluster_tax::SpendRing {
                pseudo_amount: pseudo,
                members: &member_slices,
            }];
            assert_eq!(
                ledger.import_floor_factor_from_inputs(&tx).unwrap(),
                bth_cluster_tax::import_floor_factor_from_inputs(&rings, &is_imp),
                "sample {sample}: import floor from the inputs"
            );
            let resolved = resolve_fee_floor(&floor_outs, &rings, &w_of, &is_imp);
            let ages: Vec<(u64, u64)> = ring_specs.iter().map(|&(a, c, _, _)| (a, c)).collect();
            let params = ConsensusFeeParams::from_policy(
                &crate::monetary::mainnet_policy(),
                FeeModelMode::ConsensusOnly,
            );
            let model = consensus_fee_model(
                &ConsensusFeeInputs {
                    size: tx.estimate_size(),
                    n_out: tx.outputs.len(),
                    n_memo: 0,
                    claimed: ClaimedClass::Wealth(resolved.claimed_wealth),
                    floor: resolved.floor,
                    elapsed: bth_cluster_tax::ring_elapsed_quantile(
                        &ages,
                        h,
                        CONSENSUS_RING_AGE_QUANTILE_BPS,
                    ),
                    height: h,
                    output_sum: tx.outputs.iter().map(|o| o.amount).sum(),
                },
                &params,
            );
            let floor = ledger.consensus_fee_floor(&tx, h).unwrap();
            // +-1 picocredit: the ledger floor and the f64-based sim fee
            // model round the same quantity through different arithmetic
            // (integer factor math vs f64), so they can differ by one unit.
            assert!(
                floor.abs_diff(model) <= 1,
                "sample {sample}: mirror-fed model {model} != ledger floor {floor}"
            );

            // Writer: one output's wealth accumulation.
            let before: Vec<u128> = clusters
                .iter()
                .map(|&c| ledger.get_cluster_wealth(c).unwrap())
                .collect();
            let mut wtxn = ledger.env.write_txn().unwrap();
            ledger
                .update_cluster_wealth_for_output(&mut wtxn, &outputs[0])
                .unwrap();
            wtxn.commit().unwrap();
            let contributions = output_wealth_contributions(outputs[0].amount, &canon[0]);
            for (i, &c) in clusters.iter().enumerate() {
                let added: u128 = contributions
                    .iter()
                    .filter(|(id, _)| *id == c)
                    .map(|(_, w)| *w)
                    .sum();
                assert_eq!(
                    ledger.get_cluster_wealth(c).unwrap(),
                    before[i].saturating_add(added),
                    "sample {sample}: writer contribution to cluster {c}"
                );
            }
        }
    }

    /// #1695 drift guards: the model's mirrored constants equal the node's.
    #[test]
    fn consensus_fee_model_relay_min_matches_min_tx_fee() {
        use bth_cluster_tax::{
            consensus_fee::{
                CONSENSUS_FEE_BASE as MODEL_FEE_BASE, CONSENSUS_RING_AGE_QUANTILE_BPS as MODEL_Q,
            },
            ConsensusFeeParams, FeeModelMode, RELAY_MIN_TX_FEE,
        };
        assert_eq!(RELAY_MIN_TX_FEE, bth_transaction_clsag::MIN_TX_FEE);
        assert_eq!(MODEL_FEE_BASE, CONSENSUS_FEE_BASE);
        assert_eq!(MODEL_Q, CONSENSUS_RING_AGE_QUANTILE_BPS);
        let mode = FeeModelMode::ConsensusOnly;
        assert_eq!(
            ConsensusFeeParams::mainnet(mode),
            ConsensusFeeParams::from_policy(&crate::monetary::mainnet_policy(), mode),
            "cluster_tax mainnet fee params drifted from botho::monetary::mainnet_policy"
        );
    }

    // ---- #831: demurrage-settlement operation (the wrap on-ramp) ----

    /// The consensus fee floor prices an explicit settlement of a young wealthy
    /// coin at exactly `base + demurrage_settlement_charge` — the SAME shared
    /// `capitalized_reset_charge` primitive #925 uses (not a reimplementation),
    /// computed from the ring-floored input class the spender cannot rewrite.
    /// Determinism: proposer == validator (recomputation is bit-identical).
    #[test]
    fn consensus_fee_floor_prices_settlement_at_capitalized_charge() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();

        let block_height = 8_000_000u64;
        // Young wealthy ring (cluster 7); the settlement declares all-background
        // outputs (the reclassification).
        let mut specs = vec![(100_000_000u64, block_height, 7u64, 200u8)];
        for i in 0..10u8 {
            specs.push((100_000_000, block_height, 7, 201 + i));
        }
        let ring = seed_ring_utxos(&ledger, &specs);
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 230, ClusterTagVector::empty())];
        let tx = mk_settlement_tx_pseudo(ring, outputs, 0, output_sum, 100_000_000);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = base_only_fee(&ledger, &tx);
        let charge = floor - base_only;

        // The settlement charge is exactly the shared primitive to background.
        let policy = crate::monetary::mainnet_policy();
        let rate = policy.demurrage_rate_bps(block_height);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let floor_factor =
            bth_cluster_tax::ring_centroid_implied_factor(&[(output_sum, 10u128.pow(19))], &curve);
        let expected =
            bth_cluster_tax::demurrage_settlement_charge(output_sum, floor_factor, rate, bpy);
        assert!(expected > 0, "wealthy settlement must cost > 0");
        assert_eq!(
            charge, expected,
            "settlement priced at demurrage_settlement_charge (reuses #925's capitalized primitive)"
        );

        // Determinism.
        let again = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        assert_eq!(floor, again, "settlement floor must be deterministic");
    }

    /// A settlement of a genuinely background coin costs ZERO extra (factor-1
    /// settles free), so honest commerce coins wrap without penalty.
    #[test]
    fn consensus_fee_floor_settlement_of_background_is_free() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let block_height = 8_000_000u64;
        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 0, 210)]);
        let output_sum = 900_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 231, ClusterTagVector::empty())];
        let tx = mk_settlement_tx(ring, outputs, 0, output_sum);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = base_only_fee(&ledger, &tx);
        assert_eq!(
            floor, base_only,
            "settling a background coin adds no charge (factor-1 settles free)"
        );
    }

    /// UNDER-PAY rejected: a settlement whose `fee` is one picocredit below
    /// `base + settlement_charge` is rejected at block acceptance; at exactly
    /// the floor it passes the fee gate.
    #[test]
    fn consensus_fee_floor_rejects_underpaid_settlement() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();
        let block_height = 8_000_000u64;
        let ring = seed_ring_utxos(&ledger, &[(100_000_000, block_height, 7, 212)]);
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 233, ClusterTagVector::empty())];

        let floor = {
            let tx = mk_settlement_tx(ring.clone(), outputs.clone(), 0, output_sum);
            ledger.consensus_fee_floor(&tx, block_height).unwrap()
        };
        assert!(floor > 1);

        let under = mk_settlement_tx(ring.clone(), outputs.clone(), floor - 1, output_sum);
        assert!(
            ledger
                .verify_consensus_fee_floor(&under, block_height)
                .is_err(),
            "an under-paid settlement must be rejected"
        );
        let at_floor = mk_settlement_tx(ring, outputs, floor, output_sum);
        assert!(
            ledger
                .verify_consensus_fee_floor(&at_floor, block_height)
                .is_ok(),
            "a settlement paying exactly the floor is accepted by the fee gate"
        );
    }

    // ---- #1685: exit pricing has no epoch-0 holiday ----

    /// #1685 (protocol 10.0.0): at height 1 — deep in the epoch-0 demurrage
    /// holiday — the consensus floor still prices a young 5.745× coin spent to
    /// background at the full capitalized reset, read at the exit-pricing rate
    /// (200 bps). Before 10.0.0 the charge read `demurrage_rate_bps` (0 in
    /// epoch 0) and the downgrade cost only the base fee.
    #[test]
    fn bug_1685_epoch0_downgrade_pays_capitalized_reset_at_height_1() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();
        let policy = crate::monetary::mainnet_policy();
        let block_height = 1u64;
        assert_eq!(policy.demurrage_rate_bps(block_height), 0, "epoch 0");
        assert_eq!(policy.exit_pricing_rate_bps(block_height), 200);

        let mut specs = vec![(100_000_000u64, block_height, 7u64, 240u8)];
        for i in 0..10u8 {
            specs.push((100_000_000, block_height, 7, 241 + i));
        }
        let ring = seed_ring_utxos(&ledger, &specs);
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 140, ClusterTagVector::empty())];
        let tx = mk_transfer_tx_pseudo(ring, outputs, 0, 100_000_000);

        let demurrage =
            ledger.consensus_fee_floor(&tx, block_height).unwrap() - base_only_fee(&ledger, &tx);
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let floor_factor =
            bth_cluster_tax::ring_centroid_implied_factor(&[(output_sum, 10u128.pow(19))], &curve);
        assert_eq!(floor_factor, 5745, "10M-BTH cluster floors at 5.745×");
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let expected = bth_cluster_tax::capitalized_reset_charge(
            output_sum,
            floor_factor,
            bth_cluster_tax::demurrage::FACTOR_SCALE,
            bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
            policy.exit_pricing_rate_bps(block_height),
            bpy,
        );
        assert!(expected > 0, "capitalized_reset_charge > 0 at height 1");
        assert_eq!(
            demurrage, expected,
            "epoch-0 downgrade priced at the exit rate"
        );
        // Same price as the identical spend in epoch 1 (no holiday).
        let h1 = policy.halving_interval;
        let dir1 = tempdir().unwrap();
        let ledger1 = Ledger::open(dir1.path()).unwrap();
        ledger1
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();
        let specs1: Vec<_> = specs.iter().map(|&(a, _, c, k)| (a, h1, c, k)).collect();
        let ring1 = seed_ring_utxos(&ledger1, &specs1);
        let tx1 = mk_transfer_tx_pseudo(
            ring1,
            vec![mk_tagged_output(output_sum, 140, ClusterTagVector::empty())],
            0,
            100_000_000,
        );
        assert_eq!(
            ledger1.consensus_fee_floor(&tx1, h1).unwrap() - base_only_fee(&ledger1, &tx1),
            demurrage
        );
    }

    /// #1685: ordinary in-class demurrage keeps its epoch-0 holiday. A coin
    /// held ~6M blocks in a 10M-BTH cluster and spent in-class pays no
    /// demurrage in epoch 0; the same hold in epoch 1 pays accrued demurrage.
    #[test]
    fn bug_1685_epoch0_in_class_hold_still_pays_no_demurrage() {
        let policy = crate::monetary::mainnet_policy();
        let age = 6_000_000u64;
        let demurrage_at = |start: u64| {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open(dir.path()).unwrap();
            ledger
                .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
                .unwrap();
            let ring = seed_ring_utxos(&ledger, &[(100_000_000, start, 7, 250)]);
            let tx = mk_transfer_tx(
                ring,
                vec![mk_tagged_output(90_000_000, 141, full_tag(7))],
                0,
            );
            ledger.consensus_fee_floor(&tx, start + age).unwrap() - base_only_fee(&ledger, &tx)
        };
        assert!(age < policy.halving_interval);
        assert_eq!(demurrage_at(0), 0, "in-class hold is free in epoch 0");
        assert!(
            demurrage_at(policy.halving_interval) > 0,
            "the same hold accrues in epoch 1"
        );
    }

    /// #1685: the #831 settlement charge applies at height 1, equal to
    /// `demurrage_settlement_charge` at the exit-pricing rate.
    #[test]
    fn bug_1685_epoch0_settlement_is_priced_at_height_1() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(7, 10_000_000_000_000_000_000)
            .unwrap();
        let policy = crate::monetary::mainnet_policy();
        let block_height = 1u64;
        let ring = seed_ring_utxos(&ledger, &[(100_000_000, block_height, 7, 251)]);
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(output_sum, 142, ClusterTagVector::empty())];
        let tx = mk_settlement_tx_pseudo(ring, outputs, 0, output_sum, 100_000_000);

        let charge =
            ledger.consensus_fee_floor(&tx, block_height).unwrap() - base_only_fee(&ledger, &tx);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let curve = bth_cluster_tax::ClusterFactorCurve::default_params();
        let floor_factor =
            bth_cluster_tax::ring_centroid_implied_factor(&[(output_sum, 10u128.pow(19))], &curve);
        let expected = bth_cluster_tax::demurrage_settlement_charge(
            output_sum,
            floor_factor,
            policy.exit_pricing_rate_bps(block_height),
            bpy,
        );
        assert!(expected > 0, "epoch-0 settlement must cost > 0");
        assert_eq!(charge, expected);
    }

    /// #1685: the ADR-0007 bridge-import toll (the capitalized downgrade from
    /// the import floor `F` to the plain-curve claim) applies at height 1.
    #[test]
    fn bug_1685_epoch0_import_toll_is_priced_at_height_1() {
        use bth_cluster_tax::{FeeConfig, PICO_PER_BTH};
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let bth = PICO_PER_BTH as u64;
        ledger
            .set_cluster_wealth_for_test(11, 50 * PICO_PER_BTH)
            .unwrap();
        ledger.record_bridge_import_cluster_for_test(11).unwrap();
        let policy = crate::monetary::mainnet_policy();
        let block_height = 1u64;
        let ring = seed_ring_utxos(&ledger, &[(10 * bth, 0, 11, 252)]);
        let tx = mk_transfer_tx(ring, vec![mk_tagged_output(9 * bth, 143, full_tag(11))], 0);

        let toll =
            ledger.consensus_fee_floor(&tx, block_height).unwrap() - base_only_fee(&ledger, &tx);
        let fc = FeeConfig::default();
        let claimed = fc.cluster_factor(
            ledger
                .effective_cluster_wealth_from_outputs(&tx.outputs)
                .unwrap(),
        );
        let import_floor = ledger
            .import_floor_factor_from_outputs(&tx.outputs)
            .unwrap();
        assert_eq!(import_floor, bth_cluster_tax::BRIDGE_IMPORT_FACTOR_FLOOR);
        assert!(claimed < import_floor, "plain-curve claim sits below F");
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let expected = bth_cluster_tax::capitalized_reset_charge(
            9 * bth,
            import_floor,
            claimed,
            bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
            policy.exit_pricing_rate_bps(block_height),
            bpy,
        );
        assert!(expected > 0, "epoch-0 import toll must be priced");
        assert_eq!(toll, expected);
    }

    /// Tag-rewrite rule / anti-laundering: a settlement whose output still
    /// carries a (wealthy) cluster tag is rejected — a settlement may ONLY drop
    /// to full background, never leave partial provenance on a "settled" coin.
    #[test]
    fn verify_settlement_rejects_nonbackground_output() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 7, 214)]);
        // Output still tagged to cluster 7 — NOT a clean reclassification.
        let outputs = vec![mk_tagged_output(900_000, 235, full_tag(7))];
        let tx = mk_settlement_tx(ring, outputs, 0, 900_000);
        let err = ledger
            .verify_settlement(&tx)
            .expect_err("settlement with a tagged output must be rejected");
        assert!(matches!(err, LedgerError::InvalidBlock(_)), "got {:?}", err);
    }

    /// A settlement whose certified `settled_value` disagrees with its outputs
    /// is rejected (no under-certifying to weaken the wrap accounting).
    #[test]
    fn verify_settlement_rejects_wrong_certified_value() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 0, 216)]);
        let outputs = vec![mk_tagged_output(900_000, 236, ClusterTagVector::empty())];
        // certified value != Σ outputs (900_000)
        let tx = mk_settlement_tx(ring, outputs, 0, 800_000);
        assert!(
            ledger.verify_settlement(&tx).is_err(),
            "settled_value must equal the output sum"
        );
    }

    /// A well-formed settlement (all-background outputs, matching certified
    /// value) passes structural validation; a non-settlement tx is unaffected.
    #[test]
    fn verify_settlement_accepts_wellformed_and_ignores_transfers() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 0, 218)]);
        let outputs = vec![mk_tagged_output(900_000, 237, ClusterTagVector::empty())];
        let settlement = mk_settlement_tx(ring.clone(), outputs.clone(), 0, 900_000);
        assert!(ledger.verify_settlement(&settlement).is_ok());

        // A plain transfer (even one with a tagged output) is not a settlement,
        // so verify_settlement is a no-op Ok for it.
        let transfer = mk_transfer_tx(ring, vec![mk_tagged_output(900_000, 238, full_tag(7))], 0);
        assert!(ledger.verify_settlement(&transfer).is_ok());
    }

    /// The `wrap_eligible` predicate: true ONLY for a background output
    /// produced by an accepted settlement tx. A wealthy output is
    /// ineligible; and crucially a background output from a NON-settlement
    /// spend is ALSO ineligible — binding to the flag (not merely the tag)
    /// is what closes the cheap-escape (a normal spend-to-background cannot
    /// wrap).
    #[test]
    fn wrap_eligible_requires_settlement_flag_and_background() {
        let bg = mk_tagged_output(900_000, 240, ClusterTagVector::empty());
        let wealthy = mk_tagged_output(900_000, 241, full_tag(7));

        let settlement = mk_settlement_tx(Vec::new(), vec![bg.clone()], 0, 900_000);
        let transfer = mk_transfer_tx(Vec::new(), vec![bg.clone()], 0);

        // The single sanctioned case: background output + settlement flag.
        assert!(
            wrap_eligible(&bg, &settlement),
            "settled background is wrap-eligible"
        );

        // Cheap-escape closed: a normal spend-to-background is NOT eligible.
        assert!(
            !wrap_eligible(&bg, &transfer),
            "a background output from a non-settlement spend must NOT be wrap-eligible"
        );

        // A wealthy output is never eligible, flag or not.
        assert!(!wrap_eligible(&wealthy, &settlement));
        assert!(!wrap_eligible(&wealthy, &transfer));
    }

    /// #925 no-over-charge: an honest background→background spend (declared 1×
    /// over a background ring) incurs ZERO downgrade charge — the floor is 1×
    /// on both sides, so there is nothing to price. Honest commerce is
    /// untouched.
    #[test]
    fn consensus_fee_floor_honest_background_spend_has_zero_downgrade_charge() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let block_height = 8_000_000u64;
        // Background ring (cluster 0 = untagged) + background output.
        let ring = seed_ring_utxos(
            &ledger,
            &[(100_000_000, 0, 0, 50), (100_000_000, 10, 0, 51)],
        );
        let outputs = vec![mk_tagged_output(90_000_000, 150, ClusterTagVector::empty())];
        let tx = mk_transfer_tx(ring, outputs, 0);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = base_only_fee(&ledger, &tx);
        assert_eq!(
            floor, base_only,
            "an honest background spend pays zero demurrage (floor==base): \
             floor={floor}, base={base_only}"
        );
    }

    /// #925 max-form: an honest OLD in-class wealthy spend pays its
    /// accrued-to-date demurrage, NOT the (larger) capitalized reset — the
    /// `max(accrued, capitalized)` form never over-charges an in-class hold
    /// because there is no downgrade (capitalized term is 0).
    #[test]
    fn consensus_fee_floor_honest_inclass_wealthy_pays_accrued_not_capitalized() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger
            .set_cluster_wealth_for_test(8, 10_000_000_000_000_000_000)
            .unwrap();
        let block_height = 8_000_000u64;
        // OLD wealthy ring (created at height 0 → age 8M blocks), spent IN-CLASS
        // (output tagged to the same wealthy cluster 8).
        let ring = seed_ring_utxos(&ledger, &[(100_000_000, 0, 8, 60), (100_000_000, 0, 8, 61)]);
        let output_sum = 90_000_000u64;
        let outputs = vec![mk_tagged_output(
            output_sum,
            160,
            ClusterTagVector::from_pairs(&[(
                bth_transaction_types::ClusterId(8),
                TAG_WEIGHT_SCALE,
            )]),
        )];
        let tx = mk_transfer_tx(ring, outputs, 0);

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        let base_only = base_only_fee(&ledger, &tx);
        let demurrage = floor - base_only;

        let policy = crate::monetary::mainnet_policy();
        let rate = policy.demurrage_rate_bps(block_height);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let elapsed = bth_cluster_tax::ring_elapsed_quantile(
            &[(100_000_000, 0), (100_000_000, 0)],
            block_height,
            CONSENSUS_RING_AGE_QUANTILE_BPS,
        );
        // In-class: floor factor == declared factor == 5745, so the accrued term
        // is charged and the capitalized (downgrade) term is exactly 0.
        let accrued = bth_cluster_tax::demurrage_charge(output_sum, 5745, elapsed, rate, bpy);
        assert_eq!(
            demurrage, accrued,
            "an in-class hold pays only accrued-to-date demurrage: \
             demurrage={demurrage}, accrued={accrued}"
        );
        // And that accrued (8M blocks ≈ 1.27yr) is strictly below the 5yr
        // capitalized reset a downgrade would have cost — proving `max` picked
        // the smaller, honest obligation.
        let capitalized = bth_cluster_tax::capitalized_reset_charge(
            output_sum,
            5745,
            bth_cluster_tax::demurrage::FACTOR_SCALE,
            bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
            rate,
            bpy,
        );
        assert!(
            accrued < capitalized,
            "the honest accrued charge {accrued} must be below the capitalized reset \
             {capitalized} it is NOT charged"
        );
    }

    /// Build an in-class or downgrade transfer whose ring is one `coin` plus
    /// nineteen 1-BTH decoys, all tagged to `cluster` and created at
    /// `created_at`; returns the tx (fee 0). Used by the #1875/#1876
    /// reproductions below.
    fn mk_whale_ring_tx(
        ledger: &Ledger,
        cluster: u64,
        coin: u64,
        created_at: u64,
        output_amount: u64,
        output_tags: ClusterTagVector,
    ) -> BothoTransaction {
        let mut specs = vec![(coin, created_at, cluster, 200u8)];
        for i in 0..19u8 {
            specs.push((1_000_000_000_000, created_at, cluster, 201 + i));
        }
        let ring = seed_ring_utxos(ledger, &specs);
        let outputs = vec![mk_tagged_output(output_amount, 240, output_tags)];
        // The whale coin is the spent member (#1686: the ring floor reads
        // the members of the pseudo-output amount).
        mk_transfer_tx_pseudo(ring, outputs, 0, coin)
    }

    /// FIXED #1875 (codex; Lean `six_block_dead_zone`, the pre-9.0.0
    /// witness), through the real consensus gate. Before protocol 9.0.0,
    /// `Ledger::consensus_fee_floor` for an in-class spend of a 1M BTH wealthy
    /// coin whose whole ring was six blocks old, in a positive-rate epoch,
    /// charged ZERO demurrage (floor == size/base fee), and every 7..=12 block
    /// hold paid one `TIME_SCALE` unit. Consensus enforces no minimum
    /// ring-member age (`MIN_DECOY_AGE_BLOCKS` is wallet-side only), so a
    /// custom wallet could keep a ring this young and churn every six blocks.
    ///
    /// The exact kernel (one floor of the full rational) now charges every
    /// hold of 1..=6 blocks, and two six-block hops pay the twelve-block hold
    /// less than 2 pico.
    #[test]
    fn bug_1875_consensus_floor_short_hold_pays_demurrage_since_9_0_0() {
        use bth_transaction_types::ClusterId;
        let policy = crate::monetary::mainnet_policy();
        let block_height = policy.halving_interval + 10_000; // epoch 1
        let rate = policy.demurrage_rate_bps(block_height);
        assert_eq!(rate, 200, "positive-rate epoch");
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);

        let cluster = 9u64;
        let wealth: u128 = 10_000_000_000_000_000_000; // 10M BTH -> factor 5745
        let coin = 1_000_000_000_000_000_000u64; // 1M BTH
        let out = 900_000_000_000_000_000u64;
        let in_class = || ClusterTagVector::from_pairs(&[(ClusterId(cluster), TAG_WEIGHT_SCALE)]);

        let demurrage_at = |age: u64| {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open(dir.path()).unwrap();
            ledger.set_cluster_wealth_for_test(cluster, wealth).unwrap();
            let tx = mk_whale_ring_tx(&ledger, cluster, coin, block_height - age, out, in_class());
            let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
            let base = base_only_fee(&ledger, &tx);
            (floor - base, base)
        };

        // Every short hold is charged, and the gate charges exactly the kernel.
        for age in 1..=6u64 {
            let (d, base) = demurrage_at(age);
            assert!(d > 0, "{age}-block in-class hold of 0.9M BTH must pay");
            assert_eq!(
                d,
                bth_cluster_tax::demurrage_charge(out, 5745, age, rate, bpy),
                "age={age}"
            );
            // The per-hop size fee (CONSENSUS_FEE_BASE = 1 pico/byte; this
            // signature-less test tx underestimates a real CLSAG tx's size)
            // is negligible next to what even a one-block hold now owes.
            assert!(base.saturating_mul(1000) < d, "base={base} d={d}");
        }
        let (d1, _) = demurrage_at(1);
        let (d6, _) = demurrage_at(6);
        let (d7, _) = demurrage_at(7);
        let (d12, _) = demurrage_at(12);
        // Pinned exact values: floor(0.9e18 · 200 · 4745 · e / (5e7 · bpy)).
        assert_eq!(d1, 2_708_333_333);
        assert_eq!(d6, 16_250_000_000, "six blocks: 0.01625 BTH (was 0)");
        assert_eq!(d7, 18_958_333_333);
        assert_eq!(d12, 32_500_000_000, "twelve blocks (was = d7)");
        // Split bound: two six-block spends pay one twelve-block spend less
        // than 2 pico (an n-way split loses < n pico).
        assert!(d6 + d6 <= d12 && d12 - (d6 + d6) < 2);
    }

    /// FIXED #1876 (codex; Lean `saturation_lowers_charge`; reproduced in
    /// #1899), through the real consensus gate: a young 10M BTH coin in a
    /// cluster with 1B BTH cumulative tagged wealth (true factor 6000), spent
    /// to a background output, is priced by the #925 capitalized downgrade
    /// charge at the ring-centroid floor. Before protocol 9.0.0 the
    /// `Σ value·wealth` sum saturated, the floor dropped to 5919 and the charge
    /// was 983,800 BTH, 16,200 BTH (1.62%) below the true 1,000,000 BTH. The
    /// centroid is now exact, so the whale pays the full 6x charge, the same
    /// factor as a 100k BTH coin in the same cluster.
    ///
    /// Scale invariance through the gate: in a 100M BTH cluster (factor 5949)
    /// a 100k BTH coin and a 10M BTH coin are both floored at 5949.
    #[test]
    fn bug_1876_consensus_floor_saturated_ring_lowers_downgrade_charge() {
        let policy = crate::monetary::mainnet_policy();
        let block_height = policy.halving_interval + 10_000;
        let rate = policy.demurrage_rate_bps(block_height);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let cluster = 11u64;
        let wealth: u128 = 1_000_000_000_000_000_000_000; // 1B BTH cumulative

        let downgrade_demurrage = |wealth: u128, coin: u64, out: u64| {
            let dir = tempdir().unwrap();
            let ledger = Ledger::open(dir.path()).unwrap();
            ledger.set_cluster_wealth_for_test(cluster, wealth).unwrap();
            let tx = mk_whale_ring_tx(
                &ledger,
                cluster,
                coin,
                block_height,
                out,
                ClusterTagVector::empty(),
            );
            let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
            floor - base_only_fee(&ledger, &tx)
        };
        let capitalized = |out: u64, factor: u64| {
            bth_cluster_tax::capitalized_reset_charge(
                out,
                factor,
                bth_cluster_tax::demurrage::FACTOR_SCALE,
                bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
                rate,
                bpy,
            )
        };

        // Control: 100k BTH coin, ring value below the old safe bound -> 6000.
        let small = 100_000_000_000_000_000u64;
        assert_eq!(
            downgrade_demurrage(wealth, small, small),
            capitalized(small, 6000)
        );

        // Whale: 10M BTH coin -> exact floor 6000 (pre-9.0.0: 5919).
        let big = 10_000_000_000_000_000_000u64;
        let d = downgrade_demurrage(wealth, big, big);
        assert_eq!(d, capitalized(big, 6000));
        assert_eq!(d, 1_000_000_000_000_000_000, "1,000,000 BTH");
        assert_eq!(
            d - capitalized(big, 5919),
            16_200_000_000_000_000,
            "the 16,200 BTH the pre-9.0.0 floor under-charged is now collected"
        );

        // Scale invariance at an interior factor: W = 1e20 (100M BTH) -> 5949.
        let w_interior: u128 = 100_000_000_000_000_000_000;
        assert_eq!(
            bth_cluster_tax::ClusterFactorCurve::default().factor(w_interior),
            5949
        );
        assert_eq!(
            downgrade_demurrage(w_interior, small, small),
            capitalized(small, 5949)
        );
        assert_eq!(
            downgrade_demurrage(w_interior, big, big),
            capitalized(big, 5949)
        );
    }

    /// #1876 composition with the CLAIMED factor: an in-class whale spend (a
    /// 10M BTH output tagged 100% to a 1B BTH cluster) makes
    /// `effective_cluster_wealth_from_outputs` overflow u128 (1e19 × 1e21).
    /// Before protocol 9.0.0 the claimed wealth came out as
    /// `u128::MAX / 1e19` (~3.4e19, factor below 6000) and lowered the
    /// progressive base fee; it is now exactly the cluster wealth.
    #[test]
    fn bug_1876_claimed_wealth_is_exact_for_whale_outputs() {
        use bth_cluster_tax::{FeeConfig, TransactionType};
        use bth_transaction_types::ClusterId;
        let block_height = 8_000_000u64;
        let cluster = 12u64;
        let wealth: u128 = 1_000_000_000_000_000_000_000; // 1B BTH cumulative
        let big = 10_000_000_000_000_000_000u64; // 10M BTH

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger.set_cluster_wealth_for_test(cluster, wealth).unwrap();
        let in_class = ClusterTagVector::from_pairs(&[(ClusterId(cluster), TAG_WEIGHT_SCALE)]);
        let tx = mk_whale_ring_tx(&ledger, cluster, big, block_height, big, in_class);

        let claimed = ledger
            .effective_cluster_wealth_from_outputs(&tx.outputs)
            .unwrap();
        assert!(
            (big as u128).checked_mul(wealth).is_none(),
            "old path overflowed"
        );
        assert_eq!(claimed, wealth, "exact claimed wealth");
        let old_claimed = u128::MAX / big as u128;
        let fc = FeeConfig::default();
        assert_eq!(fc.cluster_factor(claimed), 6000);
        assert!(fc.cluster_factor(old_claimed) < 6000);

        // In-class, elapsed 0: no downgrade and no accrued demurrage, so the
        // floor is the base fee at the exact claimed wealth, strictly above
        // the base fee the pre-9.0.0 claimed wealth produced.
        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();
        assert_eq!(floor, base_only_fee(&ledger, &tx));
        let base_at = |cw: u128| {
            fc.minimum_fee_dynamic_with_outputs(
                TransactionType::Hidden,
                tx.estimate_size(),
                cw,
                tx.outputs.len(),
                0,
                CONSENSUS_FEE_BASE,
            )
        };
        assert_eq!(floor, base_at(wealth));
        assert!(base_at(wealth) > base_at(old_claimed));
    }

    /// #1876 composition with the ADR-0007 bridge-import floor: a whale ring
    /// (1B BTH cluster) spent to an output tagged 100% to a recorded import
    /// cluster with no wealth. Claimed factor 1x, import floor F = 1.5x, exact
    /// ring floor 6000; the composed demurrage factor is the single dominating
    /// max (6000, pre-9.0.0: 5919), and the downgrade is priced from the 1x
    /// claim.
    #[test]
    fn bug_1876_exact_ring_floor_composes_with_import_floor() {
        use bth_transaction_types::ClusterId;
        let policy = crate::monetary::mainnet_policy();
        let block_height = policy.halving_interval + 10_000;
        let rate = policy.demurrage_rate_bps(block_height);
        let bpy = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        let cluster = 13u64;
        let import = 14u64;
        let wealth: u128 = 1_000_000_000_000_000_000_000;
        let big = 10_000_000_000_000_000_000u64;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger.set_cluster_wealth_for_test(cluster, wealth).unwrap();
        ledger
            .record_bridge_import_cluster_for_test(import)
            .unwrap();
        let import_tags = ClusterTagVector::from_pairs(&[(ClusterId(import), TAG_WEIGHT_SCALE)]);
        let tx = mk_whale_ring_tx(&ledger, cluster, big, block_height, big, import_tags);

        let import_floor = ledger
            .import_floor_factor_from_outputs(&tx.outputs)
            .unwrap();
        assert_eq!(import_floor, bth_cluster_tax::BRIDGE_IMPORT_FACTOR_FLOOR);
        assert_eq!(
            ledger
                .effective_cluster_wealth_from_outputs(&tx.outputs)
                .unwrap(),
            0,
            "claimed 1x"
        );

        let d =
            ledger.consensus_fee_floor(&tx, block_height).unwrap() - base_only_fee(&ledger, &tx);
        let capitalized = |factor: u64| {
            bth_cluster_tax::capitalized_reset_charge(
                big,
                factor,
                bth_cluster_tax::demurrage::FACTOR_SCALE,
                bth_cluster_tax::SETTLEMENT_HORIZON_BLOCKS,
                rate,
                bpy,
            )
        };
        assert_eq!(d, capitalized(6000.max(import_floor)));
        assert_eq!(d, capitalized(6000));
        assert!(d > capitalized(5919));
    }

    /// #1876 final-clamp policy: a true weighted mean above u128::MAX is
    /// reachable only through malformed tags (weights summing past
    /// TAG_WEIGHT_SCALE, rejected by Rule 1 before the floor sees them). It
    /// is clamped at u128::MAX (factor 6000), the conservative direction,
    /// rather than lowered.
    #[test]
    fn bug_1876_malformed_tags_clamp_claimed_wealth_at_max() {
        use bth_transaction_types::{ClusterId, ClusterTagEntry};
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        ledger.set_cluster_wealth_for_test(21, u128::MAX).unwrap();
        ledger.set_cluster_wealth_for_test(22, u128::MAX).unwrap();
        let mut tags = ClusterTagVector::empty();
        tags.entries = vec![
            ClusterTagEntry {
                cluster_id: ClusterId(21),
                weight: TAG_WEIGHT_SCALE,
            },
            ClusterTagEntry {
                cluster_id: ClusterId(22),
                weight: TAG_WEIGHT_SCALE,
            },
        ];
        assert!(!tags.is_valid());
        let outputs = vec![mk_tagged_output(u64::MAX, 90, tags)];
        // True mean 2·u128::MAX; the old code returned floor(MAX / u64::MAX).
        assert_eq!(
            ledger
                .effective_cluster_wealth_from_outputs(&outputs)
                .unwrap(),
            u128::MAX
        );
    }

    /// Congestion independence: the consensus floor never reads the dynamic fee
    /// base, so it is identical regardless of any node's congestion state. Here
    /// we assert the floor equals the base computed with the pinned
    /// [`CONSENSUS_FEE_BASE`] and is unaffected by (nonexistent) node-local
    /// congestion — a node with a hot vs. cold EMA computes the same floor.
    #[test]
    fn consensus_fee_floor_is_congestion_independent() {
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let ring = seed_ring_utxos(&ledger, &[(1_000_000, 0, 0, 63)]);
        let outputs = vec![mk_tagged_output(900_000, 73, ClusterTagVector::empty())];
        let tx = mk_transfer_tx(ring, outputs, 0);
        let block_height = 500u64;

        let floor = ledger.consensus_fee_floor(&tx, block_height).unwrap();

        // The floor must match a recomputation that ONLY ever uses the fixed
        // congestion-free base. If congestion had leaked in, this would depend
        // on a DynamicFeeBase EMA — it does not exist in this path.
        use bth_cluster_tax::{FeeConfig, TransactionType};
        let fc = FeeConfig::default();
        let expected_base = fc.minimum_fee_dynamic_with_outputs(
            TransactionType::Hidden,
            tx.estimate_size(),
            0, // background outputs -> zero effective wealth
            tx.outputs.len(),
            0,
            CONSENSUS_FEE_BASE,
        );
        assert_eq!(
            floor, expected_base,
            "background floor must equal the congestion-free base (no demurrage, no dynamic base)"
        );
    }

    /// Fail-closed (M7): a demurrage-relevant DB read error propagates as a
    /// LedgerError rather than defaulting to a lower floor. Exercised
    /// indirectly via the happy path (get_cluster_wealth returns 0 for
    /// absent clusters, not an error) plus the explicit contract in the
    /// code; here we assert that a wealthy cluster's wealth actually raises
    /// the floor (proving the read is consulted, not silently zeroed).
    #[test]
    fn consensus_fee_floor_consults_cluster_wealth() {
        use bth_transaction_types::ClusterId;
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        let tags = ClusterTagVector::from_pairs(&[(ClusterId(3), TAG_WEIGHT_SCALE)]);
        let ring = seed_ring_utxos(&ledger, &[(100_000_000, 0, 3, 64)]);
        let outputs = vec![mk_tagged_output(90_000_000, 74, tags.clone())];
        let tx = mk_transfer_tx(ring, outputs, 0);

        let poor = ledger.consensus_fee_floor(&tx, 1000).unwrap();
        ledger
            .set_cluster_wealth_for_test(3, 10_000_000_000_000_000_000)
            .unwrap();
        let rich = ledger.consensus_fee_floor(&tx, 1000).unwrap();

        assert!(
            rich > poor,
            "raising the cluster's global wealth must raise the floor (poor={poor}, rich={rich})"
        );
    }

    // ========================================================================
    // ADR 0007 bridge-import cluster tagging + >=F import floor (#938)
    //
    // Consensus-layer assertions mirroring the #940 calibration sim
    // (cluster-tax/src/simulation/bridge_import_sweep.rs) at the fee-floor
    // enforcement point. K = 17,280 blocks, F = 1.5x (1500 FACTOR_SCALE).
    // ========================================================================

    /// A small import (below the curve knee) lands at exactly the >=F floor,
    /// and a flood import lands at the epoch-summed factor (well above F).
    /// This is the core ADR 0007 pricing at the consensus layer.
    #[test]
    fn import_floor_small_lands_at_f_flood_lands_at_curve() {
        use bth_cluster_tax::{
            import_cluster_id_for_height, ClusterFactorCurve, BRIDGE_IMPORT_FACTOR_FLOOR,
            PICO_PER_BTH,
        };
        use bth_transaction_types::ClusterId;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // An unwrap output created at some height carries this-epoch's import id.
        let height = 3 * bth_cluster_tax::BRIDGE_IMPORT_EPOCH_BLOCKS + 42;
        let import_id = import_cluster_id_for_height(height).0;
        ledger
            .record_bridge_import_cluster_for_test(import_id)
            .unwrap();

        // SMALL import: a 1,000-BTH epoch. curve(small) < F, so the import floor
        // binds at exactly F = 1.5x. import_floor_factor_from_outputs blends F on
        // the (100%) import-tagged output => exactly F.
        let small_out = vec![mk_tagged_output(
            90_000_000,
            80,
            ClusterTagVector::from_pairs(&[(ClusterId(import_id), TAG_WEIGHT_SCALE)]),
        )];
        ledger
            .set_cluster_wealth_for_test(import_id, 1_000 * PICO_PER_BTH)
            .unwrap();
        let small_floor = ledger.import_floor_factor_from_outputs(&small_out).unwrap();
        assert_eq!(
            small_floor, BRIDGE_IMPORT_FACTOR_FLOOR,
            "a small import must land at exactly F=1.5x (got {small_floor})"
        );

        // FLOOD import: a 10,000,000-BTH epoch saturates the curve. The import
        // *cluster factor* (curve then floor) is well above F. The floor does
        // not lower a curve factor that already exceeds it.
        let curve = ClusterFactorCurve::default_params();
        let flood_wealth = 10_000_000u128 * PICO_PER_BTH;
        let flood_factor = bth_cluster_tax::import_cluster_factor(flood_wealth, &curve);
        assert!(
            flood_factor > 5_000,
            "a flood import must price near 6x, got {flood_factor}"
        );
        assert_eq!(
            flood_factor,
            curve.factor(flood_wealth),
            "the >=F floor must NOT alter a flood factor already above F (no double-floor)"
        );
    }

    /// Two unwraps in the SAME epoch share one accumulating cluster (the
    /// Sybil-resistance load-bearing fact). Distinct heights inside
    /// `[mK,(m+1)K)` resolve to the same import cluster id, so their wealth
    /// pools together.
    #[test]
    fn import_two_unwraps_same_epoch_share_cluster() {
        use bth_cluster_tax::{import_cluster_id_for_height, BRIDGE_IMPORT_EPOCH_BLOCKS};

        let m = 5u64;
        let h1 = m * BRIDGE_IMPORT_EPOCH_BLOCKS + 1;
        let h2 = m * BRIDGE_IMPORT_EPOCH_BLOCKS + (BRIDGE_IMPORT_EPOCH_BLOCKS - 1);
        assert_eq!(
            import_cluster_id_for_height(h1),
            import_cluster_id_for_height(h2),
            "two unwraps in the same epoch must share one import cluster"
        );

        // And that shared cluster, once recorded, floors an output tagged to it.
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let shared = import_cluster_id_for_height(h1).0;
        ledger
            .record_bridge_import_cluster_for_test(shared)
            .unwrap();
        assert!(ledger.is_bridge_import_cluster(shared).unwrap());
    }

    /// Unwraps in DIFFERENT epochs form distinct clusters (diluting requires
    /// spreading across epochs — the time-as-cost that defeats the drip-split).
    #[test]
    fn import_different_epochs_distinct_clusters() {
        use bth_cluster_tax::{import_cluster_id_for_height, BRIDGE_IMPORT_EPOCH_BLOCKS};
        let h1 = 5 * BRIDGE_IMPORT_EPOCH_BLOCKS + 1;
        let h2 = 6 * BRIDGE_IMPORT_EPOCH_BLOCKS + 1;
        assert_ne!(
            import_cluster_id_for_height(h1),
            import_cluster_id_for_height(h2),
            "unwraps in different epochs must form distinct clusters"
        );
    }

    /// Decay-on-spend: as an imported coin blends its import tag down toward
    /// background (the existing value-weighted mix), the import floor it faces
    /// falls proportionally, reaching 1x (background) as the import weight hits
    /// zero. Proven here via the consensus floor helper on partially-blended
    /// output tags — no new decay machinery.
    #[test]
    fn import_floor_decays_with_tag_blend_toward_background() {
        use bth_cluster_tax::import_cluster_id_for_height;
        use bth_transaction_types::{ClusterId, ClusterTagEntry};

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let import_id =
            import_cluster_id_for_height(7 * bth_cluster_tax::BRIDGE_IMPORT_EPOCH_BLOCKS).0;
        ledger
            .record_bridge_import_cluster_for_test(import_id)
            .unwrap();

        // 100% import-tagged => floor is exactly F.
        let full = vec![mk_tagged_output(
            100_000_000,
            81,
            ClusterTagVector::from_pairs(&[(ClusterId(import_id), TAG_WEIGHT_SCALE)]),
        )];
        let full_floor = ledger.import_floor_factor_from_outputs(&full).unwrap();
        assert_eq!(full_floor, 1_500, "100% import weight floors at F=1.5x");

        // 50% import weight (blended with background) => floor blends halfway
        // between F (1500) and background (1000) = 1250.
        let mut half_tags = ClusterTagVector::empty();
        half_tags.entries.push(ClusterTagEntry {
            cluster_id: ClusterId(import_id),
            weight: TAG_WEIGHT_SCALE / 2,
        });
        let half = vec![mk_tagged_output(100_000_000, 82, half_tags)];
        let half_floor = ledger.import_floor_factor_from_outputs(&half).unwrap();
        assert_eq!(
            half_floor, 1_250,
            "50% import weight must blend the floor halfway to background (got {half_floor})"
        );

        // 0% import weight (fully blended to background) => floor is 1x: the
        // imported coin is now as cheap as domestically-circulated money.
        let bg = vec![mk_tagged_output(100_000_000, 83, ClusterTagVector::empty())];
        let bg_floor = ledger.import_floor_factor_from_outputs(&bg).unwrap();
        assert_eq!(
            bg_floor,
            bth_cluster_tax::ClusterFactorCurve::FACTOR_SCALE,
            "a fully-circulated coin faces no import floor (1x)"
        );
    }

    /// A pure-external hold — an import-tagged coin that never blends in
    /// domestic value — stays at >=F. Its tag never shifts, so the floor
    /// never falls.
    #[test]
    fn import_pure_external_hold_stays_at_f() {
        use bth_cluster_tax::import_cluster_id_for_height;
        use bth_transaction_types::ClusterId;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let import_id =
            import_cluster_id_for_height(9 * bth_cluster_tax::BRIDGE_IMPORT_EPOCH_BLOCKS).0;
        ledger
            .record_bridge_import_cluster_for_test(import_id)
            .unwrap();

        // A never-mixing coin keeps its 100% import tag through any number of
        // self-spends; the floor helper still returns exactly F for it.
        let held = vec![mk_tagged_output(
            50_000_000,
            84,
            ClusterTagVector::from_pairs(&[(ClusterId(import_id), TAG_WEIGHT_SCALE)]),
        )];
        for _ in 0..5 {
            let f = ledger.import_floor_factor_from_outputs(&held).unwrap();
            assert_eq!(f, 1_500, "a pure-external hold must stay at >=F=1.5x");
        }
    }

    /// The >=F import floor and the ring-centroid floor compose without a
    /// double-floor: the consensus fee floor uses `max(claimed, ring_centroid,
    /// import_floor)`, so a wealthy-ring demurrage factor already above F is
    /// UNCHANGED by the import floor, and a background claim with an import tag
    /// is raised to F (not stacked on top of the ring floor).
    #[test]
    fn import_floor_composes_with_ring_centroid_no_double_floor() {
        use bth_cluster_tax::{import_cluster_id_for_height, PICO_PER_BTH};
        use bth_transaction_types::ClusterId;

        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();

        // Demurrage active (past halving) so factors actually price.
        let block_height = 8_000_000u64;
        let import_id = import_cluster_id_for_height(block_height).0;
        ledger
            .record_bridge_import_cluster_for_test(import_id)
            .unwrap();

        // CASE A: background ring + a 100% import-tagged output, small import
        // wealth. The ring implies ~1x (no wealthy cluster), the claimed factor
        // is ~1x, but the import floor raises the demurrage factor to F. The
        // floor must therefore EXCEED the identical tx with a non-import tag.
        let ring_bg = seed_ring_utxos(&ledger, &[(100_000_000, 0, 0, 90)]);
        let import_out = vec![mk_tagged_output(
            90_000_000,
            91,
            ClusterTagVector::from_pairs(&[(ClusterId(import_id), TAG_WEIGHT_SCALE)]),
        )];
        // Keep the import cluster's global wealth tiny so curve(wealth) < F and
        // the floor is what binds (not the curve).
        ledger
            .set_cluster_wealth_for_test(import_id, 1_000 * PICO_PER_BTH)
            .unwrap();
        let tx_import = mk_transfer_tx_pseudo(ring_bg.clone(), import_out, 0, 100_000_000);
        let floor_import = ledger
            .consensus_fee_floor(&tx_import, block_height)
            .unwrap();

        // Same-shape tx whose output is a non-import cluster of equal tiny wealth
        // (so its claimed factor is also ~1x) — no import floor applies.
        let plain_cluster = 424242u64;
        ledger
            .set_cluster_wealth_for_test(plain_cluster, 1_000 * PICO_PER_BTH)
            .unwrap();
        let plain_out = vec![mk_tagged_output(
            90_000_000,
            92,
            ClusterTagVector::from_pairs(&[(ClusterId(plain_cluster), TAG_WEIGHT_SCALE)]),
        )];
        let tx_plain = mk_transfer_tx_pseudo(ring_bg, plain_out, 0, 100_000_000);
        let floor_plain = ledger.consensus_fee_floor(&tx_plain, block_height).unwrap();
        assert!(
            floor_import > floor_plain,
            "the import floor must raise a background-priced import above an \
             equivalent non-import tx (import={floor_import}, plain={floor_plain})"
        );

        // CASE B: a WEALTHY ring already drives the demurrage factor above F.
        // Adding the import tag must NOT stack another floor on top — the
        // effective factor is the single dominating max, so the floor equals a
        // recomputation where import_floor <= ring_centroid and is absorbed.
        ledger
            .set_cluster_wealth_for_test(5, 10_000_000_000_000_000_000)
            .unwrap();
        let rich_ring =
            seed_ring_utxos(&ledger, &[(100_000_000, 0, 5, 93), (100_000_000, 0, 5, 94)]);
        // Output tagged to the (low-wealth) import cluster: its own claimed
        // factor is ~1x but the rich ring floors far above F. The import floor
        // (F=1.5x) is BELOW the ring-centroid floor here, so it must be absorbed
        // by the max — the presence of the import tag cannot raise the floor
        // beyond what the wealthy ring already implies.
        let out_rich = vec![mk_tagged_output(
            90_000_000,
            95,
            ClusterTagVector::from_pairs(&[(ClusterId(import_id), TAG_WEIGHT_SCALE)]),
        )];
        let tx_rich_import = mk_transfer_tx_pseudo(rich_ring.clone(), out_rich, 0, 100_000_000);
        let floor_rich_import = ledger
            .consensus_fee_floor(&tx_rich_import, block_height)
            .unwrap();

        // Same wealthy ring, same output but tagged to a DISTINCT non-import
        // cluster of equally-tiny wealth: the ring-centroid floor is identical,
        // and since the import floor (1.5x) is below that ring floor, the two
        // fee floors MUST be equal — proving no double-floor stacking.
        let plain2 = 555555u64;
        ledger
            .set_cluster_wealth_for_test(plain2, 1_000 * PICO_PER_BTH)
            .unwrap();
        let out_rich_plain = vec![mk_tagged_output(
            90_000_000,
            96,
            ClusterTagVector::from_pairs(&[(ClusterId(plain2), TAG_WEIGHT_SCALE)]),
        )];
        let tx_rich_plain = mk_transfer_tx_pseudo(rich_ring, out_rich_plain, 0, 100_000_000);
        let floor_rich_plain = ledger
            .consensus_fee_floor(&tx_rich_plain, block_height)
            .unwrap();
        assert_eq!(
            floor_rich_import, floor_rich_plain,
            "when the ring-centroid floor already exceeds F, the import floor must be \
             absorbed by the single max (no double-floor): import={floor_rich_import}, \
             plain={floor_rich_plain}"
        );
    }
    #[test]
    fn legacy_lottery_aliases_never_enter_native_decoy_pools() {
        use rand::{rngs::StdRng, SeedableRng};
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let account = bth_account_keys::AccountKey::random(&mut StdRng::seed_from_u64(1286));
        let mut utxos: Vec<_> = (0..20)
            .map(|i| {
                let mut utxo = eligible_test_utxo(i);
                utxo.output = TxOutput::new(50_000_000_000_000, &account.default_subaddress());
                utxo.created_at = 90;
                utxo
            })
            .collect();
        let mut original = eligible_test_utxo(20);
        original.output = TxOutput::new(50_000_000_000_000, &account.default_subaddress());
        original.created_at = 10; // Outside the new payout's age band.
        let mut payout = original.clone();
        payout.id = eligible_test_utxo(21).id;
        payout.output.amount = 20_000_000;
        payout.created_at = 90;
        utxos.extend([original.clone(), payout.clone()]);
        insert_test_utxos(&ledger, &utxos);
        let mut wtxn = ledger.env.write_txn().unwrap();
        for utxo in &utxos {
            ledger.add_to_address_index(&mut wtxn, utxo).unwrap();
        }
        ledger
            .meta_db
            .put(&mut wtxn, META_HEIGHT, &100u64.to_le_bytes())
            .unwrap();
        wtxn.commit().unwrap();
        let expected = RingMember::from_output(&original.output);
        assert_ne!(expected, RingMember::from_output(&payout.output));
        use crate::wallet::WalletRead;
        assert_eq!(
            crate::wallet::Wallet::canonical_inputs(
                &[payout.clone(), original.clone(), original.clone()],
                &ledger,
            )
            .unwrap()
            .iter()
            .map(|utxo| utxo.id)
            .collect::<Vec<_>>(),
            vec![original.id]
        );
        ledger.validate_input(&original).unwrap();
        assert!(ledger
            .validate_input(&payout)
            .unwrap_err()
            .to_string()
            .contains("Legacy lottery payouts"));
        let uniform = ledger.get_decoy_outputs(22, &[], 10).unwrap();
        assert_eq!(uniform.len(), 21);
        for output in uniform {
            let canonical = ledger
                .get_utxo_by_target_key(&output.target_key)
                .unwrap()
                .unwrap();
            assert_eq!(
                RingMember::from_output(&output),
                RingMember::from_output(&canonical.output)
            );
        }
        assert!(ledger
            .get_decoy_outputs_ospead(22, &[], 10, None, &mut StdRng::seed_from_u64(1))
            .is_err());
        let selected = ledger
            .get_decoy_outputs_for_input(20, &[], 10, 10, None, &mut StdRng::seed_from_u64(2))
            .unwrap();
        assert_eq!(selected.len(), 20);
        assert!(selected
            .iter()
            .all(|out| out.target_key != original.output.target_key));
        // Preserve the native selector's existing nearest-age fallback, but
        // every fallback must still resolve to the canonical ledger output.
        let fallback = ledger
            .get_decoy_outputs_for_input(21, &[], 10, 10, None, &mut StdRng::seed_from_u64(3))
            .unwrap();
        assert_eq!(
            fallback
                .iter()
                .filter(|out| out.target_key == original.output.target_key)
                .map(RingMember::from_output)
                .collect::<Vec<_>>(),
            vec![expected]
        );
        assert!(ledger
            .get_decoy_outputs_for_input(22, &[], 10, 10, None, &mut StdRng::seed_from_u64(4))
            .is_err());
    }

    /// CT1 research adapter check: use the actual ledger filtering/ordering
    /// path, then compare the same seeded selector over its mature,
    /// nonexcluded pool. This is a storage fixture, not an
    /// accepted-chain/signature rehearsal.
    #[test]
    fn ct1_research_ledger_decoy_adapter_parity() {
        use rand::{rngs::StdRng, SeedableRng};
        let dir = tempdir().unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        let account = bth_account_keys::AccountKey::random(&mut StdRng::seed_from_u64(1306));
        let mut utxos: Vec<_> = (0..24)
            .map(|i| {
                let mut u = eligible_test_utxo(i);
                u.output = TxOutput::new(1_000_000_000_000, &account.default_subaddress());
                u.created_at = if i == 23 { 91 } else { 90 };
                u
            })
            .collect();
        utxos.sort_by_key(|u| u.id.to_bytes());
        insert_test_utxos(&ledger, &utxos);
        let mut wtxn = ledger.env.write_txn().unwrap();
        for utxo in &utxos {
            ledger.add_to_address_index(&mut wtxn, utxo).unwrap();
        }
        ledger
            .meta_db
            .put(&mut wtxn, META_HEIGHT, &100u64.to_le_bytes())
            .unwrap();
        wtxn.commit().unwrap();
        let excluded = [utxos[0].output.target_key];
        let selected = ledger
            .get_decoy_outputs_for_input(
                19,
                &excluded,
                10,
                10,
                None,
                &mut StdRng::seed_from_u64(902),
            )
            .unwrap();
        let candidates: Vec<_> = utxos
            .iter()
            .filter(|u| u.created_at <= 90 && !excluded.contains(&u.output.target_key))
            .map(|u| OutputCandidate::from_utxo(u, 100))
            .collect();
        let direct = GammaDecoySelector::new()
            .select_decoys_for_input(
                &candidates,
                19,
                &excluded,
                10,
                &mut StdRng::seed_from_u64(902),
            )
            .unwrap();
        assert_eq!(
            selected.iter().map(|o| o.target_key).collect::<Vec<_>>(),
            direct.iter().map(|o| o.target_key).collect::<Vec<_>>()
        );
        assert!(selected.iter().all(|o| !excluded.contains(&o.target_key)));
        let immature = utxos.iter().find(|u| u.created_at == 91).unwrap();
        assert!(selected
            .iter()
            .all(|o| o.target_key != immature.output.target_key));
        assert!(ledger
            .get_decoy_outputs_for_input(
                24,
                &excluded,
                10,
                10,
                None,
                &mut StdRng::seed_from_u64(902)
            )
            .is_err());
    }
}

#[cfg(test)]
mod writer_golden;
