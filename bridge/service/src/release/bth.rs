// Copyright (c) 2024 The Botho Foundation

//! BTH reserve release (threshold-signed reserve spend, ADR 0002).
//!
//! On a confirmed wBTH burn, the bridge pays `net_amount()` picocredits
//! from the locked BTH reserve to the burn's `bthAddress`, as a **fresh
//! one-time stealth output** (ADR 0004), spending only **factor-1 /
//! background-provenance** reserve outputs (ADR 0003) so the release cannot
//! launder cluster provenance and the change keeps the reserve
//! zero-demurrage.
//!
//! ## Implementation status
//!
//! The deterministic, consensus-critical pieces are implemented and
//! unit-tested here:
//!
//! - **Federation attestation verification**
//!   ([`validate_release_attestation`]): real Ed25519 verification of every
//!   signature over the domain-separated release digest
//!   ([`bth_bridge_core::release_payload_digest`]), bound to the exact order
//!   id, amount, and recipient; federation-membership and distinct-signer
//!   threshold checks. No reserve key material is touched until this passes —
//!   no single node can spend the reserve.
//! - **Configuration validation** ([`BthReleaser::new`]): reserve address
//!   present, federation keys parse to valid Ed25519 points, threshold is
//!   satisfiable by the configured signer set.
//!
//! The RPC-dependent stages are now LIVE (#856), reusing the node-identical
//! crypto in [`bth_transaction_clsag`] via [`crate::bth_scan`]:
//!
//! - **`prepare_release`**: after the attestation gate, scan the recent reserve
//!   window (`chain_getOutputs`) for confirmed (`>= 10` blocks, #1898),
//!   spendable, factor-1, reserve-owned outputs (ADR 0003; spent/pending inputs
//!   dropped via `chain_areKeyImagesSpent`), select inputs (principal first; V2
//!   lottery payouts the reserve won are spendable surplus, used only when
//!   principal falls short, #1657), gather ring decoys per input using the
//!   shared CSPRNG random-offset ±5% age-similarity window (#1809 / #1861 /
//!   #1898; fetching an extra `chain_getOutputs` age envelope when an input's
//!   `[age - W, age + W]` band extends below `RESERVE_SCAN_WINDOW`, and
//!   excluding lottery rows, #1450 / #1642, plus any row carrying the release's
//!   epoch bridge-import cluster so C6 cannot cap the release at a prior
//!   unwrap's mass, #1868), and build + CLSAG-sign a tx paying a FRESH one-time
//!   stealth output to the recipient (ADR 0004) with change back to the
//!   reserve. The signed tx is self-verified against the node's verifier before
//!   it is returned. The tx's `created_at_height` is the confirmed tip at
//!   assembly time, and a tip whose inclusion window crosses an import-epoch
//!   boundary is refused as retryable, so the recipient's import tag always
//!   names the including block's epoch (#1740).
//! - **`broadcast`**: submit the bincode wire bytes via `tx_submit`; idempotent
//!   (an "already known" / duplicate-key-image rejection of our OWN recorded tx
//!   is success on resume). A recorded tx whose height is above the confirmed
//!   tip, or already stale for the next block, is not relayed (#1740).
//! - **`check_confirmation`**: poll `getTransaction` for the configured depth
//!   (`release_confirmations_required`; 0 = SCP externalization finality).
//!
//! Without a configured RPC URL + reserve key files the stages fail safe
//! (return [`ReleaseError::NotImplemented`] / leave orders `BurnConfirmed`),
//! exactly as the pre-#856 stubs did. The transport is exercised by native
//! unit tests (attestation gating here, tx construction in
//! [`crate::bth_scan`]) plus an `#[ignore]`d live-node test
//! (`crate::bth_fork_tests`). The engine-side exactly-once machinery (release
//! claims, record-before-broadcast, submit/confirm split) is fully live and
//! tested against a mock releaser.

use std::collections::HashSet;

use async_trait::async_trait;
use bth_bridge_core::{BridgeOrder, BthConfig, ReleaseAuthorization};
use bth_transaction_clsag::{Transaction, MIN_TX_FEE};
use ed25519_dalek::{Signature, VerifyingKey};
use tracing::{debug, info, warn};

use super::{PreparedRelease, ReleaseConfirmation, ReleaseError, Releaser};
use crate::{
    bth_keys::ReserveKeys,
    bth_rpc::{BthNodeRpc, RpcBlockOutputs, RpcError, RpcOutput, TxInclusion},
    bth_scan::{
        age_similarity_envelope, build_release_tx, carries_release_import_cluster,
        check_release_height_for_relay, decode_recipient_address, is_decoy_class,
        release_created_at_height, scan_reserve_output_at, select_aged_decoys, DecoySelectionError,
        OwnedOutput, ReleaseInput, MIN_DECOY_AGE_BLOCKS,
    },
};

impl From<RpcError> for ReleaseError {
    fn from(e: RpcError) -> Self {
        match e {
            RpcError::Transport(m) | RpcError::Decode(m) => ReleaseError::Rpc(m),
            RpcError::Node { code, message } => {
                ReleaseError::Rpc(format!("node rpc {code}: {message}"))
            }
        }
    }
}

/// How many recent blocks to scan for reserve-owned outputs and decoys per
/// release. The reserve holds a bounded set of factor-1 outputs; scanning a
/// wide recent window keeps input/decoy selection cheap while still covering
/// realistic reserve depth. Operators funding a long-lived reserve seed the
/// window by keeping the reserve's outputs within it.
const RESERVE_SCAN_WINDOW: u64 = 10_000;

/// The BTH fee a release transaction pays. The minimum network fee suffices:
/// a factor-1 reserve spend pays zero demurrage (ADR 0003) and carries no
/// memos, so there is no progressive surcharge.
const RELEASE_FEE: u64 = MIN_TX_FEE;

/// Validate that `auth` authorizes releasing `order`'s BTH, verifying every
/// federation signature.
///
/// Checks, in order:
/// 1. the authorization is bound to THIS order's deterministic on-chain id (a
///    replayed authorization for a different order is rejected);
/// 2. the authorized amount equals the order's `net_amount()` and the recipient
///    equals the order's `dest_address` (the digest binds both, but the
///    explicit field check gives a precise error before verifying);
/// 3. the claimed threshold is at least the configured federation floor
///    (`bth.release_threshold`, per ADR 0002 never lower than the SCP safety
///    threshold);
/// 4. every signature is a valid Ed25519 signature by a configured federation
///    member over the domain-separated release digest; and
/// 5. at least `threshold` DISTINCT federation members signed (duplicate or
///    repeated signers count once).
pub fn validate_release_attestation(
    order: &BridgeOrder,
    auth: &ReleaseAuthorization,
    federation: &[VerifyingKey],
    threshold_floor: u32,
) -> Result<(), ReleaseError> {
    if auth.order_id != order.order_id_bytes() {
        return Err(ReleaseError::Attestation(
            "attestation order id does not match order".to_string(),
        ));
    }
    if auth.amount != order.net_amount() {
        return Err(ReleaseError::Attestation(format!(
            "attestation authorizes {} picocredits, order releases {}",
            auth.amount,
            order.net_amount()
        )));
    }
    if auth.recipient != order.dest_address {
        return Err(ReleaseError::Attestation(
            "attestation recipient does not match order destination".to_string(),
        ));
    }
    if auth.threshold < threshold_floor {
        return Err(ReleaseError::Attestation(format!(
            "attestation threshold {} is below the configured federation threshold {}",
            auth.threshold, threshold_floor
        )));
    }

    let digest = auth.digest();
    let mut valid_signers: Vec<[u8; 32]> = Vec::with_capacity(auth.signatures.len());

    for sig in &auth.signatures {
        let signer_bytes: [u8; 32] = sig.signer.as_slice().try_into().map_err(|_| {
            ReleaseError::Attestation(format!(
                "ed25519 signer must be a 32-byte pubkey, got {} bytes",
                sig.signer.len()
            ))
        })?;
        let sig_bytes: [u8; 64] = sig.signature.as_slice().try_into().map_err(|_| {
            ReleaseError::Attestation(format!(
                "ed25519 signature must be 64 bytes, got {}",
                sig.signature.len()
            ))
        })?;

        // Federation membership: an empty configured set is development
        // mode (no membership pinning); otherwise every signer must be a
        // configured validator key.
        let key = if federation.is_empty() {
            VerifyingKey::from_bytes(&signer_bytes).map_err(|e| {
                ReleaseError::Attestation(format!("invalid ed25519 public key: {}", e))
            })?
        } else {
            *federation
                .iter()
                .find(|k| k.as_bytes() == &signer_bytes)
                .ok_or_else(|| {
                    ReleaseError::Attestation(format!(
                        "signer {} is not a configured federation member",
                        hex::encode(signer_bytes)
                    ))
                })?
        };

        // Every carried signature must verify — a single forged signature
        // fails the whole attestation rather than being silently skipped.
        key.verify_strict(&digest, &Signature::from_bytes(&sig_bytes))
            .map_err(|e| {
                ReleaseError::Attestation(format!(
                    "signature by {} does not verify: {}",
                    hex::encode(signer_bytes),
                    e
                ))
            })?;

        if !valid_signers.contains(&signer_bytes) {
            valid_signers.push(signer_bytes);
        }
    }

    if (valid_signers.len() as u32) < auth.threshold {
        return Err(ReleaseError::Attestation(format!(
            "attestation has {} distinct valid signer(s), threshold is {}",
            valid_signers.len(),
            auth.threshold
        )));
    }

    Ok(())
}

/// BTH reserve-release backend.
///
/// See the module docs: attestation verification and configuration
/// validation are live; transaction construction / submission /
/// confirmation are `TODO(#856)` stubs.
pub struct BthReleaser {
    config: BthConfig,
    /// Parsed federation verifying keys (from `bth.release_signers`).
    federation: Vec<VerifyingKey>,
    /// JSON-RPC client to the node (reserve UTXO scan, decoys, tx_submit,
    /// confirmation polling). `None` disables the live transport: the
    /// releaser still validates attestations but returns `NotImplemented`
    /// from the RPC-dependent stages, keeping burn orders `BurnConfirmed`.
    rpc: Option<BthNodeRpc>,
    /// Reserve wallet keys (view + spend). `None` (no key files) disables
    /// release construction — burn orders stay `BurnConfirmed`.
    reserve: Option<ReserveKeys>,
}

impl BthReleaser {
    /// Build a releaser from configuration. Does not perform network I/O.
    ///
    /// Fails (disabling release submission — burn orders stay
    /// `BurnConfirmed`, never dropped) if the reserve address is missing,
    /// any federation key is malformed, or the threshold exceeds the
    /// configured signer count.
    pub fn new(config: BthConfig) -> Result<Self, ReleaseError> {
        if config.reserve_address.as_deref().unwrap_or("").is_empty() {
            return Err(ReleaseError::Config(
                "bth.reserve_address is not configured".to_string(),
            ));
        }

        let mut federation = Vec::with_capacity(config.release_signers.len());
        for hex_key in &config.release_signers {
            let bytes: [u8; 32] = hex::decode(hex_key)
                .map_err(|e| {
                    ReleaseError::Config(format!("bad federation key hex {}: {}", hex_key, e))
                })?
                .try_into()
                .map_err(|_| {
                    ReleaseError::Config(format!("federation key {} is not 32 bytes", hex_key))
                })?;
            let key = VerifyingKey::from_bytes(&bytes).map_err(|e| {
                ReleaseError::Config(format!("federation key {} is invalid: {}", hex_key, e))
            })?;
            federation.push(key);
        }

        if !federation.is_empty() && config.release_threshold as usize > federation.len() {
            return Err(ReleaseError::Config(format!(
                "release_threshold {} exceeds the {} configured federation signer(s)",
                config.release_threshold,
                federation.len()
            )));
        }

        // #842: a configured federation with threshold 0 would accept an
        // authorization carrying ZERO signatures (0 distinct signers >=
        // threshold 0) — i.e. an enabled releaser that spends the reserve
        // with no federation authorization at all. Refuse at construction;
        // burn orders then stay BurnConfirmed like any other misconfig.
        // (threshold 0 with NO signers remains the documented dev-only
        // no-pinning mode.)
        if !federation.is_empty() && config.release_threshold == 0 {
            return Err(ReleaseError::Config(
                "release_threshold must be >= 1 when release_signers are configured \
                 (threshold 0 would authorize reserve spends with no signatures)"
                    .to_string(),
            ));
        }

        // Live transport (#856): the JSON-RPC client and the reserve wallet
        // keys. A malformed rpc_url or key file disables the RPC-dependent
        // stages (they return NotImplemented) without failing construction,
        // so attestation verification and config validation still run and
        // burn orders stay BurnConfirmed rather than being dropped.
        let rpc = match BthNodeRpc::new(config.rpc_url.clone()) {
            Ok(rpc) => Some(rpc),
            Err(e) => {
                warn!("BTH release RPC disabled ({e}); releases will not submit");
                None
            }
        };
        let reserve = match ReserveKeys::load(
            config.view_key_file.as_deref(),
            config.spend_key_file.as_deref(),
            config.pq_seed_file.as_deref(),
        ) {
            Ok(keys) => keys,
            Err(e) => {
                warn!("BTH reserve keys unavailable ({e}); releases will not submit");
                None
            }
        };
        // Publish the reserve's v2 (`botho://2/…`) receive address at startup
        // when a PQ seed is configured, so operators/senders can encapsulate
        // hybrid deposits to it (issue #972).
        if let Some(keys) = reserve.as_ref() {
            if keys.has_pq_keys() {
                match keys.public_address_uri(bth_address_codec::Network::Mainnet) {
                    Ok(uri) => info!("BTH reserve published v2 address: {uri}"),
                    Err(e) => warn!("BTH reserve v2 address unavailable: {e}"),
                }
            }
        }

        Ok(Self {
            config,
            federation,
            rpc,
            reserve,
        })
    }

    /// The confirmation depth a release must reach before `Released`
    /// (0 = SCP externalization finality).
    #[allow(dead_code)]
    pub fn required_confirmations(&self) -> u32 {
        self.config.release_confirmations_required
    }

    /// Scan the recent reserve window `[tip - RESERVE_SCAN_WINDOW, tip]` for
    /// confirmed (`age >= MIN_DECOY_AGE_BLOCKS`, #1898), spendable, factor-1,
    /// reserve-owned outputs (ADR 0003) and gather an initial height-stamped
    /// pool of decoy outputs to build rings from.
    ///
    /// "Spendable" excludes outputs younger than [`MIN_DECOY_AGE_BLOCKS`] and
    /// outputs whose key image is already spent or pending
    /// (`chain_areKeyImagesSpent`), so a resume never re-selects an input a
    /// prior release already consumed.
    async fn load_reserve_state_at(
        &self,
        rpc: &BthNodeRpc,
        reserve: &ReserveKeys,
        chain_tip: u64,
        created_at_height: u64,
    ) -> Result<(Vec<OwnedOutput>, Vec<DecoyCandidate>, HashSet<String>, u64), ReleaseError> {
        let start = chain_tip.saturating_sub(RESERVE_SCAN_WINDOW);
        let blocks = rpc.get_outputs(start, chain_tip).await?;

        let account = reserve.account();
        let mut owned: Vec<OwnedOutput> = Vec::new();
        let mut decoy_pool: Vec<DecoyCandidate> = Vec::new();
        let mut seen_decoy_keys: HashSet<String> = HashSet::new();

        collect_block_candidates(
            &blocks,
            account,
            reserve.kem_keypair(),
            created_at_height,
            Some(&mut owned),
            &mut decoy_pool,
            &mut seen_decoy_keys,
        )?;

        let confirmed_owned = filter_confirmed_inputs(owned, chain_tip);
        if confirmed_owned.is_empty() {
            return Ok((confirmed_owned, decoy_pool, seen_decoy_keys, start));
        }

        // Drop already-spent / pending inputs so we never double-spend the
        // reserve across releases. A hybrid reserve output's key image must be
        // derived from its hybrid one-time key (issue #972), so the reserve's
        // ML-KEM secret is threaded through.
        let key_images: Vec<String> = confirmed_owned
            .iter()
            .map(|o| release_input_key_image(account, o, reserve.kem_keypair()))
            .collect::<Result<_, _>>()?;
        let statuses = rpc.are_key_images_spent(&key_images).await?;
        let spendable: Vec<OwnedOutput> = confirmed_owned
            .into_iter()
            .zip(statuses)
            .filter(|(_, s)| !s.spent && !s.pending)
            .map(|(o, _)| o)
            .collect();

        Ok((spendable, decoy_pool, seen_decoy_keys, start))
    }
}

/// A non-reserve decoy candidate carrying the `chain_getOutputs` block height
/// at which it was created (#1898).
#[derive(Debug, Clone, PartialEq, Eq)]
struct DecoyCandidate {
    output: RpcOutput,
    height: u64,
}

/// Whether an output is a plausible spendable UTXO to use as a CLSAG ring
/// decoy. `chain_getOutputs` replays every historical output, including the
/// genesis coinbase placeholder (height 0, amount 0, all-zero target key),
/// which is not minted into the UTXO set. A ring member whose target key is not
/// in the UTXO set makes the node reject the whole release block (C3 ring
/// resolution), so such outputs must never be chosen as decoys (#1025).
fn is_spendable_decoy(out: &RpcOutput) -> bool {
    out.amount > 0 && !out.target_key.trim_matches('0').is_empty()
}

/// Whether a non-reserve output is eligible for a release built at
/// `created_at_height`: ordinary class (no lottery rows, #1450 / #1642),
/// plausible UTXO (#1025), and NOT carrying the release's epoch bridge-import
/// cluster (#1868 — prevents C6 from bounding the release by a decoy's prior
/// import mass).
fn is_eligible_release_decoy(out: &RpcOutput, created_at_height: u64) -> bool {
    is_decoy_class(out)
        && is_spendable_decoy(out)
        && !carries_release_import_cluster(out, created_at_height)
}

fn normalized_target_key(key: &str) -> String {
    key.to_ascii_lowercase()
}

/// Scan `blocks` into reserve-owned factor-1 candidate inputs (when
/// `owned_out` is `Some`) and height-stamped non-reserve decoy candidates,
/// deduplicating decoys by `target_key`.
fn collect_block_candidates(
    blocks: &[RpcBlockOutputs],
    account: &bth_account_keys::AccountKey,
    kem_keypair: Option<&bth_crypto_pq::MlKem768KeyPair>,
    created_at_height: u64,
    mut owned_out: Option<&mut Vec<OwnedOutput>>,
    decoy_pool: &mut Vec<DecoyCandidate>,
    seen_decoy_keys: &mut HashSet<String>,
) -> Result<(), ReleaseError> {
    for block in blocks {
        for out in &block.outputs {
            // Pass the reserve's ML-KEM secret (when configured) so hybrid
            // reserve outputs are DETECTED as spendable inputs, not warned
            // about (issue #972). A classical-only reserve passes `None`.
            // `scan_reserve_output_at` also finds V2 lottery payouts the
            // reserve won, stamps `block.height`, and never returns a legacy
            // lottery row (#1657, #1898).
            match scan_reserve_output_at(out, block.height, account, kem_keypair)
                .map_err(ReleaseError::Config)?
            {
                // A reserve-owned, factor-1 output is a candidate input.
                Some(owned) if owned.factor_one => {
                    if let Some(dst) = owned_out.as_deref_mut() {
                        dst.push(owned);
                    }
                }
                // A reserve-owned but NON-factor-1 output must never be spent
                // (it would launder cluster provenance, ADR 0003); reserve
                // outputs are never decoys either.
                Some(_) => {}
                // Everyone else's eligible outputs enter the height-stamped
                // decoy pool, deduplicated by target key so `select_aged_decoys`
                // never sees duplicate ring members.
                None if is_eligible_release_decoy(out, created_at_height)
                    && seen_decoy_keys.insert(normalized_target_key(&out.target_key)) =>
                {
                    decoy_pool.push(DecoyCandidate {
                        output: out.clone(),
                        height: block.height,
                    });
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// Enforce the `>= MIN_DECOY_AGE_BLOCKS` confirmation floor on candidate
/// reserve inputs at `chain_tip` (#1898). Outputs above `chain_tip` are also
/// excluded.
fn filter_confirmed_inputs(owned: Vec<OwnedOutput>, chain_tip: u64) -> Vec<OwnedOutput> {
    owned
        .into_iter()
        .filter(|o| {
            chain_tip
                .checked_sub(o.height)
                .is_some_and(|age| age >= MIN_DECOY_AGE_BLOCKS)
        })
        .collect()
}

/// Minimal sorted, disjoint `[start_height, end_height]` block ranges required
/// to cover the `[age - W, age + W]` decoy-age envelope of every selected
/// reserve input at `chain_tip` that are not already covered by `scanned`
/// (#1898).
///
/// Covers both inputs near the lower edge of `RESERVE_SCAN_WINDOW` (whose older
/// half `[age, age + W]` extends up to `W` blocks below `tip -
/// RESERVE_SCAN_WINDOW`) and older reserve inputs with `input.height < tip -
/// RESERVE_SCAN_WINDOW`.
fn missing_envelope_ranges(
    chain_tip: u64,
    scanned: &[(u64, u64)],
    selected: &[OwnedOutput],
) -> Vec<(u64, u64)> {
    let mut needed: Vec<(u64, u64)> = Vec::new();
    for input in selected {
        let Some(real_age) = chain_tip.checked_sub(input.height) else {
            continue;
        };
        let (min_age, max_age) = age_similarity_envelope(real_age);
        if min_age > max_age {
            continue;
        }
        let Some(hi) = chain_tip.checked_sub(min_age) else {
            continue;
        };
        let lo = chain_tip.saturating_sub(max_age);
        if lo <= hi {
            needed.push((lo, hi));
        }
    }
    if needed.is_empty() {
        return Vec::new();
    }

    needed.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(needed.len());
    for (lo, hi) in needed {
        match merged.last_mut() {
            Some((_, prev_hi)) if lo <= prev_hi.saturating_add(1) => {
                *prev_hi = (*prev_hi).max(hi);
            }
            _ => merged.push((lo, hi)),
        }
    }

    for &(s_lo, s_hi) in scanned {
        if s_lo > s_hi {
            continue;
        }
        let mut next = Vec::with_capacity(merged.len());
        for (lo, hi) in merged {
            if s_hi < lo || s_lo > hi {
                next.push((lo, hi));
                continue;
            }
            if lo < s_lo {
                next.push((lo, s_lo - 1));
            }
            if hi > s_hi {
                next.push((s_hi + 1, hi));
            }
        }
        merged = next;
    }
    merged
}

/// Ensure `decoy_pool` covers the full `[age - W, age + W]` envelope of every
/// selected reserve input (fetching any uncovered `[lo, hi]` ranges via
/// `fetch_outputs`), exclude all selected real inputs across the transaction,
/// and draw `DEFAULT_RING_SIZE - 1` age-matched decoys per input with `rng`
/// (#1898, #1868).
#[allow(clippy::too_many_arguments)]
async fn assemble_release_inputs_with_envelopes<F, Fut, R>(
    chain_tip: u64,
    created_at_height: u64,
    scanned_ranges: &[(u64, u64)],
    selected: Vec<OwnedOutput>,
    mut decoy_pool: Vec<DecoyCandidate>,
    mut seen_decoy_keys: HashSet<String>,
    account: &bth_account_keys::AccountKey,
    kem_keypair: Option<&bth_crypto_pq::MlKem768KeyPair>,
    mut fetch_outputs: F,
    rng: &mut R,
) -> Result<Vec<ReleaseInput>, ReleaseError>
where
    F: FnMut(u64, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<RpcBlockOutputs>, ReleaseError>>,
    R: rand_core::Rng + ?Sized,
{
    for (lo, hi) in missing_envelope_ranges(chain_tip, scanned_ranges, &selected) {
        let extra_blocks = fetch_outputs(lo, hi).await?;
        collect_block_candidates(
            &extra_blocks,
            account,
            kem_keypair,
            created_at_height,
            None,
            &mut decoy_pool,
            &mut seen_decoy_keys,
        )?;
    }

    let selected_real_keys: HashSet<String> = selected
        .iter()
        .map(|o| normalized_target_key(&o.target_key))
        .collect();

    let aged_pool: Vec<(&RpcOutput, u64)> = decoy_pool
        .iter()
        .filter(|c| !selected_real_keys.contains(&normalized_target_key(&c.output.target_key)))
        .filter(|c| is_eligible_release_decoy(&c.output, created_at_height))
        .filter_map(|c| chain_tip.checked_sub(c.height).map(|age| (&c.output, age)))
        .collect();

    let needed_per_input = bth_transaction_clsag::DEFAULT_RING_SIZE - 1;
    let mut inputs = Vec::with_capacity(selected.len());
    for owned in selected {
        let real_age = chain_tip
            .checked_sub(owned.height)
            .filter(|&age| age >= MIN_DECOY_AGE_BLOCKS)
            .ok_or_else(|| {
                ReleaseError::Rpc(format!(
                    "selected reserve input {}:{} at height {} has fewer than {} confirmations at tip {}",
                    owned.tx_hash, owned.output_index, owned.height, MIN_DECOY_AGE_BLOCKS, chain_tip
                ))
            })?;
        let decoys: Vec<RpcOutput> =
            select_aged_decoys(&aged_pool, needed_per_input, real_age, rng)
                .map_err(|e| match e {
                    DecoySelectionError::InsufficientDecoys {
                        required,
                        available,
                    } => ReleaseError::Rpc(format!(
                        "insufficient decoys for release: need {required} confirmed (>= {MIN_DECOY_AGE_BLOCKS} blocks, non-import-tagged) decoys, have {available}"
                    )),
                })?
                .into_iter()
                .cloned()
                .collect();
        inputs.push(ReleaseInput { owned, decoys });
    }

    Ok(inputs)
}

/// Derive the key image of a reserve-owned output (node-identical), for the
/// spent-status query. Delegates to [`OwnedOutput::key_image`], the same
/// recovery the release signer uses: hybrid outputs go through ML-KEM
/// decapsulation (issue #972) and V2 lottery payouts through their context
/// with the `x·G == P` check (#1657), so the spent-status key image always
/// matches the one the node records.
fn release_input_key_image(
    account: &bth_account_keys::AccountKey,
    owned: &OwnedOutput,
    kem_keypair: Option<&bth_crypto_pq::MlKem768KeyPair>,
) -> Result<String, ReleaseError> {
    owned
        .key_image(account, kem_keypair)
        .map_err(|e| ReleaseError::Config(format!("reserve output key image: {e}")))
}

/// Greedily select reserve outputs covering `amount + fee`: principal before
/// lottery surplus, and largest first within each (so the fewest inputs, and
/// hence rings, are used).
///
/// Spending principal first means a release that principal can cover behaves
/// exactly as before #1657, and the surplus stays separately visible in the
/// proof of reserves. A V2 payout is used only when principal alone falls
/// short. Its change then returns to the reserve as an ordinary output, which
/// can only raise the principal figure and never the mintable supply (minting
/// is driven by memo-matched deposits only).
fn select_inputs(mut owned: Vec<OwnedOutput>, required: u64) -> Option<Vec<OwnedOutput>> {
    owned.sort_by_key(|entry| (entry.is_lottery_payout(), std::cmp::Reverse(entry.amount)));
    let mut selected = Vec::new();
    let mut total = 0u64;
    for o in owned {
        if total >= required {
            break;
        }
        total = total.saturating_add(o.amount);
        selected.push(o);
    }
    if total >= required {
        Some(selected)
    } else {
        None
    }
}

#[async_trait]
impl Releaser for BthReleaser {
    async fn prepare_release(
        &self,
        order: &BridgeOrder,
        auth: &ReleaseAuthorization,
    ) -> Result<PreparedRelease, ReleaseError> {
        // Threshold authorization FIRST: no reserve spend is ever
        // constructed without a verified federation attestation bound to
        // this exact order id, amount, and recipient (ADR 0002).
        validate_release_attestation(order, auth, &self.federation, self.config.release_threshold)?;

        // Live transport must be configured (RPC + reserve keys). Absent it,
        // stay fail-safe: the engine leaves the order BurnConfirmed for a
        // clean retry — no reserve funds move.
        let (Some(rpc), Some(reserve)) = (self.rpc.as_ref(), self.reserve.as_ref()) else {
            return Err(ReleaseError::NotImplemented(
                "BTH release not wired: configure bth.rpc_url + view_key_file + spend_key_file"
                    .to_string(),
            ));
        };

        // Recipient: a FRESH one-time stealth output is derived below from the
        // authorized recipient address (ADR 0004). We pay net_amount() — the
        // gross burn minus the bridge fee (the attestation binds this exact
        // value).
        let recipient = decode_recipient_address(&auth.recipient)
            .map_err(|e| ReleaseError::Config(format!("release recipient address: {e}")))?;
        let amount = auth.amount;
        let required = amount
            .checked_add(RELEASE_FEE)
            .ok_or_else(|| ReleaseError::Config("release amount + fee overflow".into()))?;

        // The tx's created_at_height (and so the import-epoch tag on the
        // recipient output, plus the epoch import cluster excluded from decoys
        // per #1868) is derived from ONE confirmed tip reading at assembly
        // time, never from the order or a queue (#1740). A tip whose inclusion
        // window would cross an import-epoch boundary is refused up front as
        // retryable before scanning `chain_getOutputs`: nothing is recorded,
        // the order stays BurnConfirmed, and a later pass builds it once the
        // tip is inside the new epoch.
        let chain_tip = rpc.chain_tip().await?;
        let created_at_height =
            release_created_at_height(chain_tip).map_err(|e| ReleaseError::Rpc(e.to_string()))?;

        // 1-3. Load confirmed (`>= 10` blocks, #1898), spendable, factor-1,
        // reserve-owned outputs (ADR 0003) + a height-stamped decoy pool
        // excluding the release's epoch import cluster (#1868); select inputs
        // covering amount + fee.
        let (owned, decoy_pool, seen_decoy_keys, scan_start) = self
            .load_reserve_state_at(rpc, reserve, chain_tip, created_at_height)
            .await?;
        let selected = select_inputs(owned, required).ok_or_else(|| {
            ReleaseError::Rpc(format!(
                "reserve has insufficient spendable factor-1 outputs (>= {MIN_DECOY_AGE_BLOCKS} confirmations) to release {amount} (+{RELEASE_FEE} fee)"
            ))
        })?;

        // 6. Ring decoys per input (#1898): ensure the decoy pool covers the
        // full `[age - W, age + W]` envelope of every selected reserve input
        // (fetching any older blocks outside `[scan_start, chain_tip]`),
        // exclude all selected real inputs across the tx, and draw
        // `DEFAULT_RING_SIZE - 1` age-matched decoys per input via OsRng.
        let mut rng = bth_util_from_random::OsRng;
        let inputs = assemble_release_inputs_with_envelopes(
            chain_tip,
            created_at_height,
            &[(scan_start, chain_tip)],
            selected,
            decoy_pool,
            seen_decoy_keys,
            reserve.account(),
            reserve.kem_keypair(),
            |lo, hi| async move { rpc.get_outputs(lo, hi).await.map_err(ReleaseError::from) },
            &mut rng,
        )
        .await?;

        // 4-5, 7. Build + CLSAG-sign: fresh stealth recipient output, change
        // back to the reserve, self-verified against the node's verifier.
        //
        // Pass the reserve's ML-KEM secret (when a PQ seed is configured) so a
        // hybrid reserve input can be spent via hybrid one-time-key recovery
        // (issue #972). A classical-only reserve passes `None`, and a hybrid
        // input then fails loudly rather than producing an invalid tx (#970).
        let tx = build_release_tx(
            reserve.account(),
            &recipient,
            amount,
            RELEASE_FEE,
            &inputs,
            chain_tip,
            reserve.kem_keypair(),
            &mut rng,
        )
        .map_err(|e| ReleaseError::Config(format!("release tx construction failed: {e}")))?;

        // 8. Serialize to the exact bincode wire format tx_submit accepts.
        let raw = bincode::serialize(&tx)
            .map_err(|e| ReleaseError::Config(format!("release tx serialize failed: {e}")))?;
        let tx_hash = hex::encode(tx.hash());
        info!(
            "Prepared BTH release for order {}: tx {} spending {} reserve input(s)",
            order.id,
            tx_hash,
            tx.inputs.len()
        );
        Ok(PreparedRelease { tx_hash, raw })
    }

    async fn broadcast(&self, prepared: &PreparedRelease) -> Result<(), ReleaseError> {
        let Some(rpc) = self.rpc.as_ref() else {
            return Err(ReleaseError::NotImplemented(
                "BTH release RPC not configured".to_string(),
            ));
        };
        // Relay-time height check (#1740): never relay a release whose
        // created_at_height is above the confirmed tip (the builder never
        // produces one, so the recorded bytes are foreign or tampered) or that
        // the next block would reject as stale. Both errors are retryable and
        // leave the order ReleasePending.
        let tx: Transaction = bincode::deserialize(&prepared.raw)
            .map_err(|e| ReleaseError::Config(format!("recorded release tx decode failed: {e}")))?;
        let tip = rpc.chain_tip().await?;
        check_release_height_for_relay(tx.created_at_height, tip).map_err(|e| {
            ReleaseError::Rpc(format!("refusing to relay {}: {e}", prepared.tx_hash))
        })?;

        let tx_hex = hex::encode(&prepared.raw);
        match rpc.submit_tx(&tx_hex).await {
            Ok(node_hash) => {
                if node_hash != prepared.tx_hash {
                    // The node hashes the tx it received; a mismatch means the
                    // wire bytes decode to a different tx than we recorded.
                    // Treat as a transport error so the engine retries the
                    // recorded bytes rather than trusting a divergent hash.
                    return Err(ReleaseError::Rpc(format!(
                        "node returned tx hash {node_hash}, expected {}",
                        prepared.tx_hash
                    )));
                }
                debug!("Broadcast BTH release tx {}", prepared.tx_hash);
                Ok(())
            }
            Err(RpcError::Node { code, message }) => {
                let lower = message.to_lowercase();
                // Idempotent re-broadcast: the node already has (or already
                // mined) this exact tx. On BTH the tell is a duplicate key
                // image or an "already"/"exists" rejection of OUR recorded tx
                // — success, the tx was submitted before a restart.
                if lower.contains("already")
                    || lower.contains("exists")
                    || lower.contains("duplicate")
                    || lower.contains("key image")
                {
                    warn!(
                        "BTH release tx {} already known to the node ({message}); treating as broadcast",
                        prepared.tx_hash
                    );
                    Ok(())
                } else {
                    Err(ReleaseError::Rpc(format!(
                        "tx_submit rejected ({code}): {message}"
                    )))
                }
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn check_confirmation(
        &self,
        _order: &BridgeOrder,
        dest_tx: &str,
    ) -> Result<ReleaseConfirmation, ReleaseError> {
        let Some(rpc) = self.rpc.as_ref() else {
            return Err(ReleaseError::NotImplemented(
                "BTH release RPC not configured".to_string(),
            ));
        };

        match rpc.get_transaction(dest_tx).await? {
            TxInclusion::Confirmed { confirmations, .. } => {
                let required = self.config.release_confirmations_required as u64;
                // required == 0 (SCP externalization finality): in-a-block ==
                // final. Otherwise wait for the configured depth.
                if confirmations >= required.max(1) {
                    Ok(ReleaseConfirmation::Confirmed)
                } else {
                    Ok(ReleaseConfirmation::Pending { confirmations })
                }
            }
            TxInclusion::Pending => Ok(ReleaseConfirmation::Pending { confirmations: 0 }),
            TxInclusion::Unknown => {
                // The node has never seen this tx. It is NOT safe to unwind on
                // "unseen" alone — a re-broadcast may still land it, and BTH
                // has no on-chain order-id guard, so re-signing while the old
                // tx could land risks a double release. Only report Dropped
                // when the tx PROVABLY cannot land: its inputs' key images are
                // spent by a DIFFERENT transaction. We cannot recover the
                // input key images from `dest_tx` alone here, so we keep the
                // order Pending (the engine re-broadcasts the recorded bytes)
                // rather than fabricate a Dropped. A stuck release surfaces via
                // the reserve reconciliation / operator alerting (#825).
                debug!(
                    "BTH release tx {dest_tx} not yet seen by the node; holding Pending for re-broadcast"
                );
                Ok(ReleaseConfirmation::Pending { confirmations: 0 })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_bridge_core::{AttestationSignature, Chain};
    use ed25519_dalek::{Signer, SigningKey};

    fn test_config(signers: &[&SigningKey], threshold: u32) -> BthConfig {
        BthConfig {
            rpc_url: "http://localhost:7101".to_string(),
            ws_url: "ws://localhost:7101/ws".to_string(),
            view_key_file: None,
            spend_key_file: None,
            pq_seed_file: None,
            confirmations_required: 0,
            reserve_address: Some("bth_reserve_addr".to_string()),
            release_signers: signers
                .iter()
                .map(|k| hex::encode(k.verifying_key().as_bytes()))
                .collect(),
            release_threshold: threshold,
            release_confirmations_required: 0,
        }
    }

    fn burn_order() -> BridgeOrder {
        let mut order = BridgeOrder::new_burn(
            Chain::Ethereum,
            1_000_000_000_000,
            1_000_000_000,
            "0x1234567890abcdef1234567890abcdef12345678".to_string(),
            "bth_user_stealth_addr".to_string(),
            "0xburntx".to_string(),
            0,
        );
        order.set_status(bth_bridge_core::OrderStatus::BurnConfirmed);
        order
    }

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn signed_auth(
        order: &BridgeOrder,
        keys: &[&SigningKey],
        threshold: u32,
    ) -> ReleaseAuthorization {
        let mut auth = ReleaseAuthorization {
            order_id: order.order_id_bytes(),
            amount: order.net_amount(),
            recipient: order.dest_address.clone(),
            threshold,
            signatures: vec![],
        };
        let digest = auth.digest();
        for key in keys {
            auth.signatures.push(AttestationSignature {
                signer: key.verifying_key().as_bytes().to_vec(),
                signature: key.sign(&digest).to_bytes().to_vec(),
            });
        }
        auth
    }

    fn federation(keys: &[&SigningKey]) -> Vec<VerifyingKey> {
        keys.iter().map(|k| k.verifying_key()).collect()
    }

    #[test]
    fn test_valid_threshold_attestation_accepted() {
        let (k1, k2, k3) = (signing_key(1), signing_key(2), signing_key(3));
        let order = burn_order();
        let auth = signed_auth(&order, &[&k1, &k2], 2);
        let fed = federation(&[&k1, &k2, &k3]);

        assert!(validate_release_attestation(&order, &auth, &fed, 2).is_ok());
    }

    #[test]
    fn test_below_threshold_rejected() {
        let (k1, k2) = (signing_key(1), signing_key(2));
        let order = burn_order();
        let fed = federation(&[&k1, &k2]);

        // Fewer than t signatures.
        let auth = signed_auth(&order, &[&k1], 2);
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        // The SAME signer twice does not meet a threshold of 2.
        let auth = signed_auth(&order, &[&k1, &k1], 2);
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        // A claimed threshold below the configured federation floor is
        // rejected even if its own signature count is met.
        let auth = signed_auth(&order, &[&k1], 1);
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));
    }

    #[test]
    fn test_wrong_binding_rejected() {
        let (k1, k2) = (signing_key(1), signing_key(2));
        let order = burn_order();
        let fed = federation(&[&k1, &k2]);

        // Bound to a DIFFERENT order id (replay from another order).
        let mut auth = signed_auth(&order, &[&k1, &k2], 2);
        auth.order_id = [0u8; 32];
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        // Amount tampered after signing: field check catches the mismatch
        // with the order before any signature is even inspected.
        let mut auth = signed_auth(&order, &[&k1, &k2], 2);
        auth.amount += 1;
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        // Recipient tampered after signing.
        let mut auth = signed_auth(&order, &[&k1, &k2], 2);
        auth.recipient = "attacker_addr".to_string();
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));
    }

    #[test]
    fn test_signature_over_wrong_digest_rejected() {
        let (k1, k2) = (signing_key(1), signing_key(2));
        let order = burn_order();
        let fed = federation(&[&k1, &k2]);

        // Signatures made over a DIFFERENT payload (stale authorization for
        // another amount) pasted into an auth whose fields match the order:
        // Ed25519 verification over the digest catches it.
        let mut stale = signed_auth(&order, &[&k1, &k2], 2);
        stale.amount = order.net_amount() + 5; // signed digest binds this
        let digest = stale.digest();
        let mut auth = signed_auth(&order, &[], 2);
        for key in [&k1, &k2] {
            auth.signatures.push(AttestationSignature {
                signer: key.verifying_key().as_bytes().to_vec(),
                signature: key.sign(&digest).to_bytes().to_vec(),
            });
        }
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));
    }

    #[test]
    fn test_non_federation_signer_rejected() {
        let (k1, k2, outsider) = (signing_key(1), signing_key(2), signing_key(9));
        let order = burn_order();
        let fed = federation(&[&k1, &k2]);

        // A valid signature from a key OUTSIDE the configured federation
        // must be rejected, even alongside a valid member signature.
        let auth = signed_auth(&order, &[&k1, &outsider], 2);
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));
    }

    #[test]
    fn test_malformed_signature_material_rejected() {
        let (k1, k2) = (signing_key(1), signing_key(2));
        let order = burn_order();
        let fed = federation(&[&k1, &k2]);

        let mut auth = signed_auth(&order, &[&k1, &k2], 2);
        auth.signatures[0].signer = vec![1u8; 16]; // not 32 bytes
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        let mut auth = signed_auth(&order, &[&k1, &k2], 2);
        auth.signatures[0].signature = vec![0u8; 63]; // not 64 bytes
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed, 2),
            Err(ReleaseError::Attestation(_))
        ));

        // A corrupted (non-verifying) signature fails the WHOLE attestation
        // even when enough other valid signatures exist.
        let k3 = signing_key(3);
        let fed3 = federation(&[&k1, &k2, &k3]);
        let mut auth = signed_auth(&order, &[&k1, &k2, &k3], 2);
        auth.signatures[2].signature = vec![0u8; 64];
        assert!(matches!(
            validate_release_attestation(&order, &auth, &fed3, 2),
            Err(ReleaseError::Attestation(_))
        ));
    }

    #[test]
    fn test_releaser_config_validation() {
        let (k1, k2) = (signing_key(1), signing_key(2));

        // Valid.
        assert!(BthReleaser::new(test_config(&[&k1, &k2], 2)).is_ok());

        // Missing reserve address disables release submission.
        let mut cfg = test_config(&[&k1, &k2], 2);
        cfg.reserve_address = None;
        assert!(matches!(
            BthReleaser::new(cfg),
            Err(ReleaseError::Config(_))
        ));

        // Threshold unsatisfiable by the configured signer set.
        let cfg = test_config(&[&k1, &k2], 3);
        assert!(matches!(
            BthReleaser::new(cfg),
            Err(ReleaseError::Config(_))
        ));

        // Malformed federation key.
        let mut cfg = test_config(&[&k1], 1);
        cfg.release_signers = vec!["zz-not-hex".to_string()];
        assert!(matches!(
            BthReleaser::new(cfg),
            Err(ReleaseError::Config(_))
        ));

        // #842: a configured federation with threshold 0 must be refused —
        // it would authorize reserve spends with zero signatures.
        let cfg = test_config(&[&k1, &k2], 0);
        assert!(matches!(
            BthReleaser::new(cfg),
            Err(ReleaseError::Config(_))
        ));

        // The documented dev-only escape hatch (no signers, threshold 0)
        // still constructs.
        let cfg = test_config(&[], 0);
        assert!(BthReleaser::new(cfg).is_ok());
    }

    #[tokio::test]
    async fn test_prepare_release_gates_on_attestation_before_construction() {
        let (k1, k2) = (signing_key(1), signing_key(2));
        // test_config configures NO reserve key files, so the live transport
        // is unwired: the construction path fails safe with NotImplemented
        // (leaving the order BurnConfirmed), and the attestation gate must
        // still fire first.
        let releaser = BthReleaser::new(test_config(&[&k1, &k2], 2)).unwrap();
        let order = burn_order();

        // A bad attestation is rejected as Attestation (the gate fires BEFORE
        // any reserve key material is touched or any tx is constructed).
        let auth = signed_auth(&order, &[&k1], 2);
        assert!(matches!(
            releaser.prepare_release(&order, &auth).await,
            Err(ReleaseError::Attestation(_))
        ));

        // A valid attestation passes the gate and reaches the transport,
        // which — with no reserve keys configured — fails safe rather than
        // moving reserve funds.
        let auth = signed_auth(&order, &[&k1, &k2], 2);
        assert!(matches!(
            releaser.prepare_release(&order, &auth).await,
            Err(ReleaseError::NotImplemented(_))
        ));
    }

    #[tokio::test]
    async fn test_prepare_release_unreachable_rpc_is_retryable_not_false_success() {
        // A releaser WITH reserve keys but an unreachable node must surface a
        // retryable Rpc error — never a false success (which would let the
        // engine record a nonexistent release tx). This is the fail-safe
        // posture the exactly-once guard depends on.
        let dir = tempfile::tempdir().unwrap();
        let account = bth_account_keys::AccountKey::random(&mut bth_util_from_random::OsRng);
        let view_path = dir.path().join("view.hex");
        let spend_path = dir.path().join("spend.hex");
        std::fs::write(
            &view_path,
            hex::encode(account.view_private_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(
            &spend_path,
            hex::encode(account.spend_private_key().to_bytes()),
        )
        .unwrap();

        let (k1, k2) = (signing_key(1), signing_key(2));
        let mut config = test_config(&[&k1, &k2], 2);
        // A port nothing listens on: the RPC call must fail (not hang forever
        // — reqwest's connect fails fast on a closed port).
        config.rpc_url = "http://127.0.0.1:1/".to_string();
        config.view_key_file = Some(view_path.to_string_lossy().into_owned());
        config.spend_key_file = Some(spend_path.to_string_lossy().into_owned());

        let releaser = BthReleaser::new(config).unwrap();

        // A decodable recipient address (view||spend base58) so the failure is
        // the RPC reach, not the recipient decode. Re-sign the auth to bind
        // this recipient.
        let recipient = bth_account_keys::AccountKey::random(&mut bth_util_from_random::OsRng)
            .default_subaddress();
        let mut recipient_bytes = Vec::with_capacity(64);
        recipient_bytes.extend_from_slice(&recipient.view_public_key().to_bytes());
        recipient_bytes.extend_from_slice(&recipient.spend_public_key().to_bytes());
        let recipient_addr = bs58::encode(recipient_bytes).into_string();

        let mut order = burn_order();
        order.dest_address = recipient_addr;
        let auth = signed_auth(&order, &[&k1, &k2], 2);

        match releaser.prepare_release(&order, &auth).await {
            Err(ReleaseError::Rpc(_)) => {} // retryable, order stays BurnConfirmed
            other => panic!("expected a retryable Rpc error, got {other:?}"),
        }
    }

    /// #1657: input selection spends principal before lottery surplus, and
    /// reaches for a V2 payout only when principal alone falls short.
    #[test]
    fn test_select_inputs_spends_principal_before_lottery_surplus() {
        use crate::bth_lottery::LotteryContext;
        let out = |amount: u64, lottery: bool| OwnedOutput {
            tx_hash: format!("{amount}"),
            output_index: 0,
            height: 1,
            target_key: String::new(),
            public_key: String::new(),
            amount,
            subaddress_index: 0,
            factor_one: true,
            kem_ciphertext: None,
            lottery_context: lottery.then(|| LotteryContext {
                version: 2,
                base_index: 0,
                tweak: "07".repeat(32),
                ordinal: 0,
                height: 1,
            }),
        };
        let owned = vec![out(5_000, true), out(1_000, false), out(2_000, false)];

        // Principal covers it: the (larger) payout is left untouched.
        let picked = select_inputs(owned.clone(), 2_500).unwrap();
        assert!(picked.iter().all(|o| !o.is_lottery_payout()));
        assert_eq!(picked.iter().map(|o| o.amount).sum::<u64>(), 3_000);

        // Principal falls short: the payout is spendable surplus.
        let picked = select_inputs(owned.clone(), 4_000).unwrap();
        assert_eq!(picked.len(), 3);
        assert!(picked.last().unwrap().is_lottery_payout());

        // Even all of it cannot cover more than exists.
        assert!(select_inputs(owned, 9_000).is_none());
    }

    // ---- #1898 + #1868: release input/decoy age selection & C6 safety ----

    use std::collections::{BTreeMap, BTreeSet, HashMap};

    use bth_account_keys::AccountKey;
    use bth_cluster_tax::{
        first_tag_retention_violation, import_cluster_id, import_cluster_id_for_height, SpendRing,
        TagPair, BRIDGE_IMPORT_EPOCH_BLOCKS,
    };
    use bth_transaction_clsag::{TxOutput, DEFAULT_RING_SIZE};
    use bth_transaction_types::{
        ClusterId, ClusterTagEntry, ClusterTagVector, MIN_STORED_WEIGHT, TAG_WEIGHT_SCALE,
    };
    use rand::{rngs::StdRng, SeedableRng};

    use crate::bth_scan::{age_similarity_window_width, RELEASE_MAX_TX_AGE};

    fn rpc_from_tx_output(out: &TxOutput, tx_hash: &str, index: u32) -> RpcOutput {
        RpcOutput {
            tx_hash: tx_hash.to_string(),
            output_index: index,
            target_key: hex::encode(out.target_key),
            public_key: hex::encode(out.public_key),
            amount: out.amount,
            cluster_tags: out
                .cluster_tags
                .entries
                .iter()
                .map(|e| (e.cluster_id.0, e.weight as u64))
                .collect(),
            e_memo: None,
            kem_ciphertext: out.kem_ciphertext.as_ref().map(hex::encode),
            lottery: false,
            crypto_output_index: None,
            lottery_context: None,
        }
    }

    fn make_stranger_output(
        rng: &mut StdRng,
        amount: u64,
        tags: ClusterTagVector,
        label: &str,
        index: u32,
    ) -> (TxOutput, RpcOutput) {
        let acct = AccountKey::random(rng);
        let tx_out =
            TxOutput::new_with_cluster_tags(amount, &acct.default_subaddress(), None, tags);
        let rpc = rpc_from_tx_output(&tx_out, label, index);
        (tx_out, rpc)
    }

    /// Exact port of the node's Rule 1 + Rule 2 + C6 block-validation check
    /// (`botho/src/ledger/store.rs::{first_malformed_output_tags,
    /// check_output_clusters_on_ring, check_cluster_tag_inheritance}`,
    /// `CONSENSUS_TAG_DECAY_RATE == 0`), so `bth-bridge-service` tests prove
    /// full C6 acceptance without linking the `botho` node binary crate.
    fn node_check_cluster_tag_rules(
        input_rings: &[Vec<(ClusterTagVector, u64)>],
        outputs: &[TxOutput],
        including_block_height: u64,
    ) -> Result<(), String> {
        // Rule 1 (#1857): every output tag vector is canonical/valid.
        if let Some(idx) = outputs.iter().position(|o| !o.cluster_tags.is_valid()) {
            return Err(format!("output {idx} has malformed cluster tags"));
        }

        // Rule 2 (#1857): output clusters must appear on some ring entry or be
        // the including block's epoch bridge-import cluster.
        let import_cluster = import_cluster_id_for_height(including_block_height).0;
        let ring_clusters: BTreeSet<u64> = input_rings
            .iter()
            .flatten()
            .flat_map(|(tags, _)| tags.entries.iter().map(|e| e.cluster_id.0))
            .collect();
        for (i, output) in outputs.iter().enumerate() {
            for entry in &output.cluster_tags.entries {
                let c = entry.cluster_id.0;
                if c != import_cluster && !ring_clusters.contains(&c) {
                    return Err(format!(
                        "output {i} names cluster {c} absent from every ring"
                    ));
                }
            }
        }

        // C6 (#576 / #581): per-ring maximum member mass, summed across rings,
        // with CONSENSUS_TAG_DECAY_RATE = 0.
        let scale = TAG_WEIGHT_SCALE as u128;
        let mut input_masses: BTreeMap<u64, u128> = BTreeMap::new();
        for ring in input_rings {
            let mut ring_max: BTreeMap<u64, u128> = BTreeMap::new();
            for (tags, value) in ring {
                let mut member_mass: BTreeMap<u64, u128> = BTreeMap::new();
                for entry in &tags.entries {
                    let mass = (*value as u128) * (entry.weight as u128) / scale;
                    *member_mass.entry(entry.cluster_id.0).or_insert(0) += mass;
                }
                for (cluster, mass) in member_mass {
                    let slot = ring_max.entry(cluster).or_insert(0);
                    *slot = (*slot).max(mass);
                }
            }
            for (cluster, mass) in ring_max {
                *input_masses.entry(cluster).or_insert(0) += mass;
            }
        }

        let mut output_masses: BTreeMap<u64, u128> = BTreeMap::new();
        for out in outputs {
            for entry in &out.cluster_tags.entries {
                let mass = (out.amount as u128) * (entry.weight as u128) / scale;
                *output_masses.entry(entry.cluster_id.0).or_insert(0) += mass;
            }
        }

        for (cluster, &input_mass) in &input_masses {
            let expected = input_mass; // decay_factor == TAG_WEIGHT_SCALE
            let actual = output_masses.get(cluster).copied().unwrap_or(0);
            let tolerance = (input_mass / 1000).max(1);
            if actual > expected + tolerance {
                return Err(format!(
                    "cluster {cluster} tag inflation: output mass {actual} exceeds expected {expected} (input mass {input_mass}, tolerance {tolerance})"
                ));
            }
        }

        Ok(())
    }

    /// (a) Unconfirmed outputs (`age < 10`) are never picked as spendable
    /// reserve inputs or as ring decoys (#1898).
    #[tokio::test]
    async fn test_unconfirmed_outputs_excluded_from_inputs_and_decoys() {
        let mut rng = StdRng::from_seed([0x81u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        let chain_tip = 1_000u64;
        let created_at_height = release_created_at_height(chain_tip).unwrap();

        // Reserve has a large unconfirmed output at height 995 (age 5 < 10)
        // and a confirmed output at height 950 (age 50 >= 10).
        let young_res = TxOutput::new(50_000_000_000_000, &reserve.default_subaddress());
        let mature_res = TxOutput::new(10_000_000_000_000, &reserve.default_subaddress());

        // Decoys: 15 unconfirmed outputs at heights 991..=1000 (ages 0..=9)
        // placed FIRST in block order, plus 18 confirmed outputs at height 950.
        let mut blocks = Vec::new();
        for h in 991..=1_000u64 {
            let (_, decoy_rpc) = make_stranger_output(
                &mut rng,
                1_000_000_000,
                ClusterTagVector::empty(),
                "young",
                h as u32,
            );
            let mut outputs = vec![decoy_rpc];
            if h == 995 {
                outputs.push(rpc_from_tx_output(&young_res, "res_young", 0));
            }
            blocks.push(RpcBlockOutputs { height: h, outputs });
        }
        let mut mature_block_outputs = vec![rpc_from_tx_output(&mature_res, "res_mature", 0)];
        for i in 0..18u32 {
            let (_, decoy_rpc) = make_stranger_output(
                &mut rng,
                1_000_000_000,
                ClusterTagVector::empty(),
                "mature",
                i,
            );
            mature_block_outputs.push(decoy_rpc);
        }
        blocks.push(RpcBlockOutputs {
            height: 950,
            outputs: mature_block_outputs,
        });

        let mut owned = Vec::new();
        let mut decoy_pool = Vec::new();
        let mut seen = HashSet::new();
        collect_block_candidates(
            &blocks,
            &reserve,
            None,
            created_at_height,
            Some(&mut owned),
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();
        assert_eq!(owned.len(), 2, "both reserve outputs scanned with heights");

        // Input confirmation floor: the larger age-5 output is dropped; only
        // the age-50 output is spendable.
        let confirmed = filter_confirmed_inputs(owned.clone(), chain_tip);
        assert_eq!(confirmed.len(), 1);
        assert_eq!(confirmed[0].tx_hash, "res_mature");
        assert_eq!(confirmed[0].height, 950);

        // If ONLY the unconfirmed reserve output existed, selection fails cleanly.
        let only_young = filter_confirmed_inputs(
            owned.into_iter().filter(|o| o.height == 995).collect(),
            chain_tip,
        );
        assert!(select_inputs(only_young, 1_000_000_000).is_none());

        // Decoy confirmation floor: 18 confirmed + 10 unconfirmed = 28 in pool,
        // but 19 confirmed decoys are required, so assembly refuses.
        let err = assemble_release_inputs_with_envelopes(
            chain_tip,
            created_at_height,
            &[(0, chain_tip)],
            confirmed.clone(),
            decoy_pool.clone(),
            seen.clone(),
            &reserve,
            None,
            |_lo, _hi| async { Ok(vec![]) },
            &mut rng,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&err, ReleaseError::Rpc(m) if m.contains("have 18")),
            "expected insufficient confirmed decoys (18), got {err:?}"
        );

        // Add the 19th confirmed decoy at height 950 (age 50): now assembly
        // succeeds across many seeds and NEVER picks any age < 10 decoy.
        let (_, nineteenth) = make_stranger_output(
            &mut rng,
            1_000_000_000,
            ClusterTagVector::empty(),
            "mature19",
            19,
        );
        collect_block_candidates(
            &[RpcBlockOutputs {
                height: 950,
                outputs: vec![nineteenth],
            }],
            &reserve,
            None,
            created_at_height,
            None,
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();

        let young_keys: HashSet<String> = decoy_pool
            .iter()
            .filter(|c| chain_tip - c.height < MIN_DECOY_AGE_BLOCKS)
            .map(|c| c.output.target_key.clone())
            .collect();
        assert_eq!(young_keys.len(), 10);

        for seed in 0..16u8 {
            let mut trial_rng = StdRng::from_seed([seed; 32]);
            let assembled = assemble_release_inputs_with_envelopes(
                chain_tip,
                created_at_height,
                &[(0, chain_tip)],
                confirmed.clone(),
                decoy_pool.clone(),
                seen.clone(),
                &reserve,
                None,
                |_lo, _hi| async { Ok(vec![]) },
                &mut trial_rng,
            )
            .await
            .unwrap();
            assert_eq!(assembled[0].decoys.len(), DEFAULT_RING_SIZE - 1);
            assert!(
                assembled[0]
                    .decoys
                    .iter()
                    .all(|d| !young_keys.contains(&d.target_key)),
                "unconfirmed output must never be picked as a decoy"
            );
        }
    }

    /// (b1) Decoys are drawn randomly from the random-offset ±5% age window
    /// around each reserve input (never sequentially in pool order), and all
    /// selected real inputs across a multi-input tx are excluded from every
    /// ring (#1898).
    #[tokio::test]
    async fn test_decoys_drawn_from_random_offset_age_window_not_pool_order_and_exclude_all_real_inputs(
    ) {
        let mut rng = StdRng::from_seed([0x82u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        let chain_tip = 5_000u64;
        let created_at_height = release_created_at_height(chain_tip).unwrap();

        // Two reserve inputs at distinct ages:
        // - input A at height 4_000 (real_age = 1_000, W = 100, envelope [900, 1_100])
        // - input B at height 2_000 (real_age = 3_000, W = 300, envelope [2_700,
        //   3_300])
        let res_a = TxOutput::new(3_000_000_000_000, &reserve.default_subaddress());
        let res_b = TxOutput::new(3_000_000_000_000, &reserve.default_subaddress());

        // Build blocks from height 1_000..=4_990 (ascending height = oldest
        // first in pool order, exactly as `chain_getOutputs` returns them!),
        // with 1 stranger output every 5 blocks -> dense across both envelopes.
        let mut blocks = Vec::new();
        let mut key_to_height: HashMap<String, u64> = HashMap::new();
        for h in (1_000..=4_990u64).step_by(5) {
            let (_, decoy) = make_stranger_output(
                &mut rng,
                2_000_000_000,
                ClusterTagVector::empty(),
                "chain",
                h as u32,
            );
            key_to_height.insert(decoy.target_key.clone(), h);
            let mut outputs = vec![decoy];
            if h == 4_000 {
                outputs.push(rpc_from_tx_output(&res_a, "res_a", 0));
            }
            if h == 2_000 {
                outputs.push(rpc_from_tx_output(&res_b, "res_b", 0));
            }
            blocks.push(RpcBlockOutputs { height: h, outputs });
        }

        let mut owned = Vec::new();
        let mut decoy_pool = Vec::new();
        let mut seen = HashSet::new();
        collect_block_candidates(
            &blocks,
            &reserve,
            None,
            created_at_height,
            Some(&mut owned),
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();

        let confirmed = filter_confirmed_inputs(owned, chain_tip);
        let selected = select_inputs(confirmed, 5_000_000_000_000).unwrap();
        assert_eq!(selected.len(), 2, "both reserve inputs needed");

        // Also inject a synthetic duplicate of selected[1]'s target key into
        // `decoy_pool` to verify `assemble_release_inputs_with_envelopes`
        // actively strips all selected real inputs across the transaction.
        let mut pool_with_real = decoy_pool.clone();
        pool_with_real.insert(
            0,
            DecoyCandidate {
                output: RpcOutput {
                    tx_hash: "dup_real".into(),
                    output_index: 0,
                    target_key: selected[1].target_key.to_ascii_uppercase(),
                    public_key: selected[1].public_key.clone(),
                    amount: selected[1].amount,
                    cluster_tags: vec![],
                    e_memo: None,
                    kem_ciphertext: None,
                    lottery: false,
                    crypto_output_index: None,
                    lottery_context: None,
                },
                height: selected[1].height,
            },
        );

        let pool_prefix: Vec<String> = decoy_pool
            .iter()
            .take(DEFAULT_RING_SIZE - 1)
            .map(|c| c.output.target_key.clone())
            .collect();
        let real_keys: HashSet<String> = selected
            .iter()
            .map(|o| normalized_target_key(&o.target_key))
            .collect();

        let mut first_ring_a: Option<Vec<String>> = None;
        let mut saw_shifted_young = false; // decoy age < 950 (outside centred ±5% band!)
        let mut saw_shifted_old = false; // decoy age > 1_050 (outside centred ±5% band!)
        let mut saw_distinct_draws = false;

        for seed in 0..32u8 {
            let mut trial_rng = StdRng::from_seed([seed.wrapping_add(10); 32]);
            let inputs = assemble_release_inputs_with_envelopes(
                chain_tip,
                created_at_height,
                &[(0, chain_tip)],
                selected.clone(),
                pool_with_real.clone(),
                seen.clone(),
                &reserve,
                None,
                |_lo, _hi| async { Ok(vec![]) },
                &mut trial_rng,
            )
            .await
            .unwrap();
            assert_eq!(inputs.len(), 2);

            for ri in &inputs {
                let real_age = chain_tip - ri.owned.height;
                let width = age_similarity_window_width(real_age);
                let mut ages = Vec::with_capacity(ri.decoys.len());
                for d in &ri.decoys {
                    assert!(
                        !real_keys.contains(&normalized_target_key(&d.target_key)),
                        "no selected real input may ever appear as a decoy"
                    );
                    let h = *key_to_height.get(&d.target_key).unwrap();
                    ages.push(chain_tip - h);
                }
                let min_age = *ages.iter().min().unwrap();
                let max_age = *ages.iter().max().unwrap();
                assert!(
                    min_age.min(real_age) + width >= max_age.max(real_age),
                    "decoys {ages:?} + real_age {real_age} must fit inside one window of width {width}"
                );
                if real_age == 1_000 {
                    if ages.iter().any(|&a| a < 950) {
                        saw_shifted_young = true;
                    }
                    if ages.iter().any(|&a| a > 1_050) {
                        saw_shifted_old = true;
                    }
                    let keys: Vec<String> =
                        ri.decoys.iter().map(|d| d.target_key.clone()).collect();
                    assert_ne!(keys, pool_prefix, "must not take sequential pool prefix");
                    if let Some(prev) = &first_ring_a {
                        if prev != &keys {
                            saw_distinct_draws = true;
                        }
                    } else {
                        first_ring_a = Some(keys);
                    }
                }
            }
        }
        assert!(
            saw_distinct_draws,
            "different seeds must draw different rings"
        );
        assert!(
            saw_shifted_young && saw_shifted_old,
            "geometric window must reach both sides of the envelope [910, 1099]"
        );
    }

    /// (b2) Sparse age window falls back by nearest age `|age - real_age|`
    /// (#1898).
    #[tokio::test]
    async fn test_decoys_nearest_age_fallback_when_window_is_sparse() {
        let mut rng = StdRng::from_seed([0x83u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        let chain_tip = 5_000u64;
        let created_at_height = release_created_at_height(chain_tip).unwrap();

        // Real input at height 4_000 -> real_age = 1_000, envelope [900, 1_100].
        let res = TxOutput::new(5_000_000_000_000, &reserve.default_subaddress());
        let owned = scan_reserve_output_at(
            &rpc_from_tx_output(&res, "res_sparse", 0),
            4_000,
            &reserve,
            None,
        )
        .unwrap()
        .unwrap();

        // Only 5 decoys at exact real_age = 1_000 (inside every random-offset
        // window), 14 near-band decoys at ages 750..764 (distance 236..250),
        // and 30 far decoys at ages 4_500..4_530 (distance 3_500..3_530, placed
        // first in pool order!). Nearest-age fallback must pick the 5 in-window
        // + 14 near-band decoys, never any of the 30 far decoys.
        let mut blocks = Vec::new();
        let mut far_keys = HashSet::new();
        for age in 4_500..4_530u64 {
            let h = chain_tip - age;
            let (_, d) = make_stranger_output(
                &mut rng,
                1_000_000,
                ClusterTagVector::empty(),
                "far",
                h as u32,
            );
            far_keys.insert(d.target_key.clone());
            blocks.push(RpcBlockOutputs {
                height: h,
                outputs: vec![d],
            });
        }
        for age in 750..764u64 {
            let h = chain_tip - age;
            let (_, d) = make_stranger_output(
                &mut rng,
                1_000_000,
                ClusterTagVector::empty(),
                "near",
                h as u32,
            );
            blocks.push(RpcBlockOutputs {
                height: h,
                outputs: vec![d],
            });
        }
        let mut exact_outputs = Vec::new();
        for i in 0..5u32 {
            let (_, d) =
                make_stranger_output(&mut rng, 1_000_000, ClusterTagVector::empty(), "in_win", i);
            exact_outputs.push(d);
        }
        blocks.push(RpcBlockOutputs {
            height: 4_000,
            outputs: exact_outputs,
        });

        let mut decoy_pool = Vec::new();
        let mut seen = HashSet::new();
        collect_block_candidates(
            &blocks,
            &reserve,
            None,
            created_at_height,
            None,
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();

        let inputs = assemble_release_inputs_with_envelopes(
            chain_tip,
            created_at_height,
            &[(0, chain_tip)],
            vec![owned],
            decoy_pool,
            seen,
            &reserve,
            None,
            |_lo, _hi| async { Ok(vec![]) },
            &mut rng,
        )
        .await
        .unwrap();
        assert_eq!(inputs[0].decoys.len(), 19);
        assert!(
            inputs[0]
                .decoys
                .iter()
                .all(|d| !far_keys.contains(&d.target_key)),
            "nearest-age fallback must pick ages 750..764 + 1000, never ages 4500..4530"
        );
    }

    /// (b3) Older reserve inputs whose `[age - W, age + W]` envelope extends
    /// outside `[tip - RESERVE_SCAN_WINDOW, tip]` trigger targeted extra
    /// `chain_getOutputs` fetches covering their exact missing age envelope
    /// (#1898).
    #[tokio::test]
    async fn test_older_reserve_input_outside_scan_window_fetches_its_age_envelope() {
        let mut rng = StdRng::from_seed([0x84u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        // tip = 25_000 is inside epoch 1 (17_280..34_560), well away from boundary.
        let chain_tip = 25_000u64;
        let created_at_height = release_created_at_height(chain_tip).unwrap();
        let scan_start = chain_tip - RESERVE_SCAN_WINDOW; // 15_000

        // 1. Recent input at height 20_000 (age 5_000, geometric envelope ages [4_546,
        //    5_499] -> heights [19_501, 20_454] subset of [15_000, 25_000]): zero
        //    missing ranges.
        let recent_owned = scan_reserve_output_at(
            &rpc_from_tx_output(
                &TxOutput::new(5_000_000_000_000, &reserve.default_subaddress()),
                "res_recent",
                0,
            ),
            20_000,
            &reserve,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            missing_envelope_ranges(chain_tip, &[(scan_start, chain_tip)], &[recent_owned]),
            Vec::<(u64, u64)>::new()
        );

        // 2. Boundary input at height 15_200 (inside RESERVE_SCAN_WINDOW, but age =
        //    9_800 -> geometric envelope ages [8_910, 10_779] -> heights [14_221,
        //    16_090] extends 779 blocks below scan_start = 15_000).
        let edge_owned = scan_reserve_output_at(
            &rpc_from_tx_output(
                &TxOutput::new(5_000_000_000_000, &reserve.default_subaddress()),
                "res_edge",
                0,
            ),
            15_200,
            &reserve,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            missing_envelope_ranges(chain_tip, &[(scan_start, chain_tip)], &[edge_owned]),
            vec![(14_221, 14_999)]
        );

        // 3. Old reserve input at height 5_000 (< scan_start = 15_000): real_age =
        //    20_000 -> geometric envelope ages [18_182, 21_999] -> envelope heights
        //    [3_001, 6_818].
        let old_owned = scan_reserve_output_at(
            &rpc_from_tx_output(
                &TxOutput::new(5_000_000_000_000, &reserve.default_subaddress()),
                "res_old",
                0,
            ),
            5_000,
            &reserve,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            missing_envelope_ranges(
                chain_tip,
                &[(scan_start, chain_tip)],
                std::slice::from_ref(&old_owned)
            ),
            vec![(3_001, 6_818)]
        );

        // Initial `[15_000, 25_000]` scan only saw recent decoys around 20_000.
        let mut initial_blocks = Vec::new();
        let mut recent_keys = HashSet::new();
        for i in 0..25u64 {
            let (_, d) = make_stranger_output(
                &mut rng,
                1_000_000_000,
                ClusterTagVector::empty(),
                "recent_decoy",
                i as u32,
            );
            recent_keys.insert(d.target_key.clone());
            initial_blocks.push(RpcBlockOutputs {
                height: 20_000 + i,
                outputs: vec![d],
            });
        }
        let mut decoy_pool = Vec::new();
        let mut seen = HashSet::new();
        collect_block_candidates(
            &initial_blocks,
            &reserve,
            None,
            created_at_height,
            None,
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();

        // Mock `chain_getOutputs` serving `[3_000, 7_000]` with 30 age-matched
        // decoys at height 5_000 PLUS an old reserve-owned output (which must
        // NOT leak into the decoy pool).
        let old_reserve_bystander = rpc_from_tx_output(
            &TxOutput::new(9_000_000_000_000, &reserve.default_subaddress()),
            "old_reserve_bystander",
            0,
        );
        let old_reserve_bystander_key = old_reserve_bystander.target_key.clone();
        let mut envelope_outputs = vec![old_reserve_bystander];
        let mut envelope_keys = HashSet::new();
        for i in 0..30u32 {
            let (_, d) = make_stranger_output(
                &mut rng,
                1_000_000_000,
                ClusterTagVector::empty(),
                "old_env_decoy",
                i,
            );
            envelope_keys.insert(d.target_key.clone());
            envelope_outputs.push(d);
        }

        let fetched_ranges = std::cell::RefCell::new(Vec::new());
        let inputs = assemble_release_inputs_with_envelopes(
            chain_tip,
            created_at_height,
            &[(scan_start, chain_tip)],
            vec![old_owned],
            decoy_pool,
            seen,
            &reserve,
            None,
            |lo, hi| {
                fetched_ranges.borrow_mut().push((lo, hi));
                let block = RpcBlockOutputs {
                    height: 5_000,
                    outputs: envelope_outputs.clone(),
                };
                async move { Ok(vec![block]) }
            },
            &mut rng,
        )
        .await
        .unwrap();

        assert_eq!(
            *fetched_ranges.borrow(),
            vec![(3_001, 6_818)],
            "must issue exactly one extra chain_getOutputs call for the missing envelope"
        );
        assert_eq!(inputs[0].decoys.len(), 19);
        for d in &inputs[0].decoys {
            assert_ne!(
                d.target_key, old_reserve_bystander_key,
                "reserve-owned outputs in extra envelope blocks must never become decoys"
            );
            assert!(
                envelope_keys.contains(&d.target_key) && !recent_keys.contains(&d.target_key),
                "old reserve input must draw age-matched decoys from [3_000, 7_000], not recent [15_000, 25_000]"
            );
        }
    }

    /// (c) Decoys carrying the current epoch's `import_cluster_id` (whether
    /// full 100% releases, decayed downstream spends, or 0-mass entries) are
    /// excluded so a release constructed in an epoch with prior smaller bridge
    /// releases passes full node validation (`Transaction::is_valid_structure`
    /// + `verify_ring_signatures` + Rule 1 + Rule 2 + C6
    /// `check_cluster_tag_inheritance` + protocol-10.0.0 tag retention)
    /// (#1868, #1898).
    #[tokio::test]
    async fn test_same_epoch_import_cluster_decoys_excluded_and_release_passes_node_c6_validation()
    {
        let mut rng = StdRng::from_seed([0x85u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        let recipient = AccountKey::random(&mut rng).default_subaddress();

        // Active bridge epoch 1: tip = K + 5_000.
        let chain_tip = BRIDGE_IMPORT_EPOCH_BLOCKS + 5_000;
        let created_at_height = release_created_at_height(chain_tip).unwrap();
        let this_epoch_import = import_cluster_id_for_height(created_at_height).0;
        let prev_epoch_import = import_cluster_id(0).0;
        assert_ne!(this_epoch_import, prev_epoch_import);

        let input_height = chain_tip - 500;
        let reserve_amount = 10_000_000_000_000u64; // 10 BTH
        let release_amount = 5_000_000_000_000u64; // 5 BTH (>> 100-pico prior unwraps)
        let reserve_tx_out = TxOutput::new(reserve_amount, &reserve.default_subaddress());
        let reserve_rpc = rpc_from_tx_output(&reserve_tx_out, "reserve_utxo", 0);

        // Simulated ledger UTXO store: target_key -> (ClusterTagVector, amount).
        let mut utxo_ledger: HashMap<[u8; 32], (ClusterTagVector, u64)> = HashMap::new();
        utxo_ledger.insert(
            reserve_tx_out.target_key,
            (ClusterTagVector::empty(), reserve_amount),
        );

        let mut block_outputs = vec![reserve_rpc];
        let mut contaminated_keys: HashSet<[u8; 32]> = HashSet::new();

        // 1. 30 prior small bridge releases (100 picocredits, 100% this-epoch import
        //    tag) placed FIRST so an unfiltered picker would hit them.
        let full_this_import = ClusterTagVector::single(ClusterId(this_epoch_import));
        for i in 0..30u32 {
            let (tx_out, rpc) =
                make_stranger_output(&mut rng, 100, full_this_import.clone(), "prior_release", i);
            utxo_ledger.insert(tx_out.target_key, (tx_out.cluster_tags, tx_out.amount));
            contaminated_keys.insert(tx_out.target_key);
            block_outputs.push(rpc);
        }

        // 2. 10 downstream spends carrying partial decayed this-epoch import weight
        //    mixed with domestic cluster 42, PLUS one 1-picocredit UTXO with
        //    MIN_STORED_WEIGHT (rounded mass == 0, still a C6 ring entry!).
        let domestic_and_import = ClusterTagVector::from_pairs(&[
            (ClusterId(42), 600_000),
            (ClusterId(this_epoch_import), 50_000),
        ]);
        for i in 0..10u32 {
            let (tx_out, rpc) = make_stranger_output(
                &mut rng,
                500,
                domestic_and_import.clone(),
                "downstream_spend",
                i,
            );
            utxo_ledger.insert(tx_out.target_key, (tx_out.cluster_tags, tx_out.amount));
            contaminated_keys.insert(tx_out.target_key);
            block_outputs.push(rpc);
        }
        let zero_mass_import = ClusterTagVector {
            entries: vec![ClusterTagEntry {
                cluster_id: ClusterId(this_epoch_import),
                weight: MIN_STORED_WEIGHT,
            }],
            decay_state: None,
        };
        let (zero_tx_out, zero_rpc) =
            make_stranger_output(&mut rng, 1, zero_mass_import, "zero_mass_import", 0);
        utxo_ledger.insert(
            zero_tx_out.target_key,
            (zero_tx_out.cluster_tags, zero_tx_out.amount),
        );
        contaminated_keys.insert(zero_tx_out.target_key);
        block_outputs.push(zero_rpc);

        // 3. 10 prior-epoch import outputs (epoch 0, value 100) + 12 domestic /
        //    untagged outputs (22 total >= 19 needed ONLY because prior-epoch import
        //    outputs remain eligible!).
        let prev_import_tags = ClusterTagVector::single(ClusterId(prev_epoch_import));
        for i in 0..10u32 {
            let (tx_out, rpc) =
                make_stranger_output(&mut rng, 100, prev_import_tags.clone(), "prev_epoch_rel", i);
            utxo_ledger.insert(tx_out.target_key, (tx_out.cluster_tags, tx_out.amount));
            block_outputs.push(rpc);
        }
        let domestic_tags = ClusterTagVector::single(ClusterId(77));
        for i in 0..12u32 {
            let tags = if i.is_multiple_of(2) {
                ClusterTagVector::empty()
            } else {
                domestic_tags.clone()
            };
            let (tx_out, rpc) = make_stranger_output(&mut rng, 50_000, tags, "domestic", i);
            utxo_ledger.insert(tx_out.target_key, (tx_out.cluster_tags, tx_out.amount));
            block_outputs.push(rpc);
        }

        let blocks = vec![RpcBlockOutputs {
            height: input_height,
            outputs: block_outputs,
        }];

        let mut owned = Vec::new();
        let mut decoy_pool = Vec::new();
        let mut seen = HashSet::new();
        collect_block_candidates(
            &blocks,
            &reserve,
            None,
            created_at_height,
            Some(&mut owned),
            &mut decoy_pool,
            &mut seen,
        )
        .unwrap();
        assert_eq!(
            decoy_pool.len(),
            22,
            "all 41 same-epoch import outputs excluded; 10 prev-epoch + 12 domestic kept"
        );

        let confirmed = filter_confirmed_inputs(owned, chain_tip);
        let selected = select_inputs(confirmed, release_amount + RELEASE_FEE).unwrap();
        let inputs = assemble_release_inputs_with_envelopes(
            chain_tip,
            created_at_height,
            &[(0, chain_tip)],
            selected,
            decoy_pool,
            seen,
            &reserve,
            None,
            |_lo, _hi| async { Ok(vec![]) },
            &mut rng,
        )
        .await
        .unwrap();

        let tx = build_release_tx(
            &reserve,
            &recipient,
            release_amount,
            RELEASE_FEE,
            &inputs,
            chain_tip,
            None,
            &mut rng,
        )
        .expect("release tx builds and self-verifies");

        // Structural + CLSAG cryptographic validity.
        tx.is_valid_structure().unwrap();
        tx.verify_ring_signatures().unwrap();

        // Resolve every ring member against `utxo_ledger`, as `validate_ordinary_body`
        // does.
        let resolved_rings: Vec<Vec<(ClusterTagVector, u64)>> = tx
            .inputs
            .clsag()
            .iter()
            .map(|clsag| {
                clsag
                    .ring
                    .iter()
                    .map(|member| {
                        assert!(
                            !contaminated_keys.contains(&member.target_key),
                            "ring must not contain any current-epoch import-tagged decoy"
                        );
                        utxo_ledger
                            .get(&member.target_key)
                            .expect("every ring member resolves in UTXO set (C3)")
                            .clone()
                    })
                    .collect()
            })
            .collect();

        // Full node Rule 1 + Rule 2 + C6 passes across every includable block
        // height in `[chain_tip + 1, created_at_height + RELEASE_MAX_TX_AGE]`.
        for include_h in (chain_tip + 1)..=(tx.created_at_height + RELEASE_MAX_TX_AGE) {
            node_check_cluster_tag_rules(&resolved_rings, &tx.outputs, include_h)
                .unwrap_or_else(|e| panic!("node C6 validation failed at height {include_h}: {e}"));
        }

        // Protocol 10.0.0 retained-weight floor (`first_tag_retention_violation`)
        // also accepts the release outputs.
        let tag_pairs_per_ring: Vec<Vec<(u64, Vec<TagPair>)>> = resolved_rings
            .iter()
            .map(|ring| {
                ring.iter()
                    .map(|(tags, amount)| {
                        let pairs: Vec<TagPair> = tags
                            .entries
                            .iter()
                            .map(|e| (e.cluster_id.0, e.weight))
                            .collect();
                        (*amount, pairs)
                    })
                    .collect()
            })
            .collect();
        let member_refs: Vec<Vec<(u64, &[TagPair])>> = tag_pairs_per_ring
            .iter()
            .map(|ring| {
                ring.iter()
                    .map(|(amt, pairs)| (*amt, pairs.as_slice()))
                    .collect()
            })
            .collect();
        let spend_rings: Vec<SpendRing<'_>> = tx
            .inputs
            .clsag()
            .iter()
            .zip(&member_refs)
            .map(|(clsag, members)| SpendRing {
                pseudo_amount: clsag.pseudo_output_amount,
                members: members.as_slice(),
            })
            .collect();
        let output_tag_vecs: Vec<Vec<TagPair>> = tx
            .outputs
            .iter()
            .map(|o| {
                o.cluster_tags
                    .entries
                    .iter()
                    .map(|e| (e.cluster_id.0, e.weight))
                    .collect()
            })
            .collect();
        let output_tag_slices: Vec<&[TagPair]> =
            output_tag_vecs.iter().map(Vec::as_slice).collect();
        assert_eq!(
            first_tag_retention_violation(&spend_rings, &output_tag_slices),
            None,
            "release outputs satisfy protocol 10.0.0 cluster-tag retention"
        );

        // Counterexample proof (#1868): had even ONE of the 100-picocredit (or
        // 0-mass) same-epoch import-tagged outputs entered the ring, C6 rejects
        // this exact release with "tag inflation".
        let mut contaminated_rings = resolved_rings;
        contaminated_rings[0][1] = (full_this_import, 100);
        let c6_err = node_check_cluster_tag_rules(&contaminated_rings, &tx.outputs, chain_tip + 1)
            .unwrap_err();
        assert!(c6_err.contains("tag inflation"), "got: {c6_err}");
    }

    /// End-to-end `BthReleaser::prepare_release` test over a live loopback
    /// JSON-RPC server: verifies confirmation floor on reserve inputs/decoys,
    /// `clusterTagsDec` current-epoch import-cluster decoy exclusion (#1868),
    /// extra `chain_getOutputs` envelope fetch below `RESERVE_SCAN_WINDOW`
    /// (#1898), and full node C6 validation on the serialized
    /// `PreparedRelease`.
    #[tokio::test]
    async fn test_prepare_release_end_to_end_over_rpc_enforces_age_envelope_and_c6() {
        use std::sync::{Arc, Mutex};

        let mut rng = StdRng::from_seed([0x91u8; 32]);
        let reserve = AccountKey::random(&mut rng);
        let recipient_acct = AccountKey::random(&mut rng);
        let recipient = recipient_acct.default_subaddress();
        let chain_tip = 25_000u64; // inside epoch 1 (17_280..34_560)
        let this_epoch_import = import_cluster_id_for_height(chain_tip).0;

        let mut utxo_ledger: HashMap<[u8; 32], (ClusterTagVector, u64)> = HashMap::new();
        let mut json_blocks: BTreeMap<u64, serde_json::Value> = BTreeMap::new();

        let to_rpc_json = |tx_out: &TxOutput, tx_hash: &str, idx: u32| {
            serde_json::json!({
                "txHash": tx_hash,
                "outputIndex": idx,
                "targetKey": hex::encode(tx_out.target_key),
                "publicKey": hex::encode(tx_out.public_key),
                "amountCommitment": hex::encode(tx_out.amount.to_le_bytes()),
                // Omit numeric `clusterTags` on tagged rows so `clusterTagsDec`
                // lossless decoding is exercised end-to-end over HTTP.
                "clusterTags": [],
                "clusterTagsDec": tx_out
                    .cluster_tags
                    .entries
                    .iter()
                    .map(|e| serde_json::json!([e.cluster_id.0.to_string(), e.weight]))
                    .collect::<Vec<_>>(),
            })
        };

        // Unconfirmed reserve output at 24_996 (age 4 < 10) + unconfirmed decoys:
        // neither may be selected.
        let young_res = TxOutput::new(20_000_000_000_000, &reserve.default_subaddress());
        utxo_ledger.insert(
            young_res.target_key,
            (ClusterTagVector::empty(), young_res.amount),
        );
        let mut young_entries = vec![to_rpc_json(&young_res, "young_res", 0)];
        for i in 0..10u32 {
            let (tx_out, _) =
                make_stranger_output(&mut rng, 50_000, ClusterTagVector::empty(), "young_dec", i);
            utxo_ledger.insert(
                tx_out.target_key,
                (ClusterTagVector::empty(), tx_out.amount),
            );
            young_entries.push(to_rpc_json(&tx_out, "young_dec", i));
        }
        json_blocks.insert(
            24_996,
            serde_json::json!({ "height": 24_996, "outputs": young_entries }),
        );

        // Confirmed reserve input at height 15_200 (inside [15_000, 25_000],
        // age = 9_800, W = 980 -> envelope heights [14_220, 16_180], requiring
        // an extra `chain_getOutputs(14_220, 14_999)` fetch!).
        let mature_res = TxOutput::new(5_000_000_000_000, &reserve.default_subaddress());
        utxo_ledger.insert(
            mature_res.target_key,
            (ClusterTagVector::empty(), mature_res.amount),
        );
        let mut block_15200 = vec![to_rpc_json(&mature_res, "mature_res", 0)];
        // 25 same-epoch import-tagged outputs at 15_200 (value 100): must ALL be
        // excluded!
        let import_tags = ClusterTagVector::single(ClusterId(this_epoch_import));
        let mut import_keys = HashSet::new();
        for i in 0..25u32 {
            let (tx_out, _) =
                make_stranger_output(&mut rng, 100, import_tags.clone(), "same_import", i);
            import_keys.insert(tx_out.target_key);
            utxo_ledger.insert(
                tx_out.target_key,
                (tx_out.cluster_tags.clone(), tx_out.amount),
            );
            block_15200.push(to_rpc_json(&tx_out, "same_import", i));
        }
        // Only 5 clean decoys inside [15_000, 25_000]: the remaining 14+ MUST
        // come from the extra envelope fetch `[14_220, 14_999]`!
        for i in 0..5u32 {
            let (tx_out, _) =
                make_stranger_output(&mut rng, 50_000, ClusterTagVector::empty(), "in_scan", i);
            utxo_ledger.insert(
                tx_out.target_key,
                (ClusterTagVector::empty(), tx_out.amount),
            );
            block_15200.push(to_rpc_json(&tx_out, "in_scan", i));
        }
        json_blocks.insert(
            15_200,
            serde_json::json!({ "height": 15_200, "outputs": block_15200 }),
        );

        // 20 clean decoys at height 14_600 (inside the older half `[14_220, 14_999]`
        // of `mature_res`'s age envelope, outside `[15_000, 25_000]`).
        let mut block_14600 = Vec::new();
        let mut older_env_keys = HashSet::new();
        for i in 0..20u32 {
            let (tx_out, _) =
                make_stranger_output(&mut rng, 50_000, ClusterTagVector::empty(), "older_env", i);
            older_env_keys.insert(tx_out.target_key);
            utxo_ledger.insert(
                tx_out.target_key,
                (ClusterTagVector::empty(), tx_out.amount),
            );
            block_14600.push(to_rpc_json(&tx_out, "older_env", i));
        }
        json_blocks.insert(
            14_600,
            serde_json::json!({ "height": 14_600, "outputs": block_14600 }),
        );
        // Terminal blocks at each queried end_height (a real chain at tip
        // 25_000 is dense across 0..=25_000, so `page_outputs` sees `last ==
        // end_height` without an extra empty tail probe).
        for end_h in [14_999u64, chain_tip] {
            json_blocks.insert(end_h, serde_json::json!({ "height": end_h, "outputs": [] }));
        }

        let get_outputs_calls: Arc<Mutex<Vec<(u64, u64)>>> = Arc::new(Mutex::new(Vec::new()));
        let calls_for_handler = get_outputs_calls.clone();
        let blocks_for_handler = Arc::new(json_blocks);

        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(req): axum::Json<serde_json::Value>| {
                let calls = calls_for_handler.clone();
                let blocks = blocks_for_handler.clone();
                async move {
                    let method = req["method"].as_str().unwrap_or("");
                    let result = match method {
                        "getChainInfo" => serde_json::json!({ "height": chain_tip }),
                        "chain_getOutputs" => {
                            let s = req["params"]["start_height"].as_u64().unwrap();
                            let e = req["params"]["end_height"].as_u64().unwrap();
                            calls.lock().unwrap().push((s, e));
                            let slice: Vec<_> =
                                blocks.range(s..=e).map(|(_, b)| b.clone()).collect();
                            serde_json::Value::Array(slice)
                        }
                        "chain_areKeyImagesSpent" => {
                            let imgs = req["params"]["keyImages"].as_array().unwrap();
                            serde_json::Value::Array(
                                imgs.iter()
                                    .map(
                                        |_| serde_json::json!({ "spent": false, "pending": false }),
                                    )
                                    .collect(),
                            )
                        }
                        other => panic!("unexpected RPC method: {other}"),
                    };
                    axum::Json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": result }))
                }
            }),
        );

        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = (&mut shutdown_rx).await;
                })
                .await
                .unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let view_path = dir.path().join("view.hex");
        let spend_path = dir.path().join("spend.hex");
        std::fs::write(
            &view_path,
            hex::encode(reserve.view_private_key().to_bytes()),
        )
        .unwrap();
        std::fs::write(
            &spend_path,
            hex::encode(reserve.spend_private_key().to_bytes()),
        )
        .unwrap();

        let (k1, k2) = (signing_key(1), signing_key(2));
        let mut cfg = test_config(&[&k1, &k2], 2);
        cfg.rpc_url = format!("http://{addr}/");
        cfg.view_key_file = Some(view_path.to_string_lossy().into_owned());
        cfg.spend_key_file = Some(spend_path.to_string_lossy().into_owned());
        let releaser = BthReleaser::new(cfg).unwrap();

        let mut recipient_bytes = Vec::with_capacity(64);
        recipient_bytes.extend_from_slice(&recipient.view_public_key().to_bytes());
        recipient_bytes.extend_from_slice(&recipient.spend_public_key().to_bytes());
        let mut order = burn_order();
        order.dest_address = bs58::encode(recipient_bytes).into_string();
        let auth = signed_auth(&order, &[&k1, &k2], 2);

        let prepared = releaser
            .prepare_release(&order, &auth)
            .await
            .expect("prepare_release succeeds end-to-end over JSON-RPC");

        let _ = shutdown_tx.send(());
        server.await.unwrap();

        assert_eq!(
            *get_outputs_calls.lock().unwrap(),
            vec![(15_000, 25_000), (14_221, 14_999)],
            "must scan recent window then fetch the missing older envelope half"
        );

        let tx: Transaction = bincode::deserialize(&prepared.raw).unwrap();
        assert_eq!(hex::encode(tx.hash()), prepared.tx_hash);
        tx.is_valid_structure().unwrap();
        tx.verify_ring_signatures().unwrap();
        assert_eq!(tx.inputs.len(), 1);
        assert_eq!(
            tx.inputs.clsag()[0].pseudo_output_amount,
            mature_res.amount,
            "confirmed 5 BTH input spent; unconfirmed 20 BTH input skipped"
        );

        let ring = &tx.inputs.clsag()[0].ring;
        assert!(
            ring.iter().any(|m| older_env_keys.contains(&m.target_key)),
            "ring must include decoys fetched from the [14_221, 14_999] extra envelope"
        );
        let resolved: Vec<Vec<(ClusterTagVector, u64)>> = vec![ring
            .iter()
            .map(|m| {
                assert!(
                    !import_keys.contains(&m.target_key),
                    "clusterTagsDec same-epoch import decoy must not appear in ring"
                );
                assert_ne!(m.target_key, young_res.target_key);
                utxo_ledger.get(&m.target_key).unwrap().clone()
            })
            .collect()];
        node_check_cluster_tag_rules(&resolved, &tx.outputs, chain_tip + 1)
            .expect("deserialized PreparedRelease passes full node C6 validation");
    }
}
