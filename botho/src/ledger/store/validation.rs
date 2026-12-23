//! Shared ordinary validation and lottery candidate algorithm. V1 adapters
//! retain their existing reads/errors; experimental adapters pin a strict
//! pre-state.
use super::{writer::WriteTables, *};
use crate::ledger::{ledger_timestamp_within_future_bound, timestamp_after_mtp};
/// Which commitment `header.tx_root` must equal.
#[derive(Clone, Copy)]
pub(in crate::ledger) enum RootRule {
    /// V1: the flat ordinary-transaction root (`Block::compute_tx_root`).
    /// No production block uses it since protocol 7.0.0 (#1640); retained so
    /// the shared ordinary checks still name the V1 rule explicitly.
    #[allow(dead_code)]
    Legacy,
    /// V2 (#1286, protocol 7.0.0): the recomputed body root
    /// (`lottery_v2::root`), which commits the minting tx, the ordinary root,
    /// every payout record (target, keys, ciphertext, derivation context) and
    /// the lottery summary, so the block hash commits to the payouts.
    BodyV2([u8; 32]),
}
/// One input for the protocol 10.0.0 tag rules: `(pseudo_output_amount,
/// [(member amount, member tags as (cluster, weight))])`.
pub(in crate::ledger) type SpendInputTags = (u64, Vec<(u64, Vec<(u64, u32)>)>);

/// A tag vector as `(cluster id, weight)` pairs.
pub(in crate::ledger) fn tag_pairs(tags: &ClusterTagVector) -> Vec<(u64, u32)> {
    tags.entries
        .iter()
        .map(|e| (e.cluster_id.0, e.weight))
        .collect()
}

fn spend_ring_views(rings: &[SpendInputTags]) -> Vec<Vec<(u64, &[(u64, u32)])>> {
    rings
        .iter()
        .map(|(_, members)| members.iter().map(|(a, t)| (*a, t.as_slice())).collect())
        .collect()
}

fn spend_rings<'a>(
    rings: &[SpendInputTags],
    views: &'a [Vec<(u64, &'a [(u64, u32)])>],
) -> Vec<bth_cluster_tax::SpendRing<'a>> {
    rings
        .iter()
        .zip(views)
        .map(|((pseudo, _), members)| bth_cluster_tax::SpendRing {
            pseudo_amount: *pseudo,
            members,
        })
        .collect()
}

// The pure retention kernel restates these two tag-vector limits; keep them
// equal to the node's.
const _: () = assert!(
    bth_cluster_tax::RETENTION_MIN_STORED_WEIGHT == bth_transaction_types::MIN_STORED_WEIGHT
);
const _: () =
    assert!(bth_cluster_tax::RETENTION_MAX_CLUSTER_TAGS == bth_transaction_types::MAX_CLUSTER_TAGS);

#[derive(Clone, Copy)]
pub(in crate::ledger) enum ReadPolicy {
    Legacy,
    Strict,
}

pub(in crate::ledger) trait ValidationReads {
    fn get_utxo_by_target_key(&self, key: &[u8; 32]) -> Result<Option<Utxo>, LedgerError>;
    fn get_cluster_wealth(&self, id: u64) -> Result<u128, LedgerError>;
    fn is_bridge_import_cluster(&self, id: u64) -> Result<bool, LedgerError>;
    fn is_key_image_spent(&self, key: &[u8; 32]) -> Result<Option<u64>, LedgerError>;
    fn verify_transaction(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        // Verify key images haven't been spent (double-spend check).
        //
        // A DB error here is a node-local operational failure, NOT a statement
        // that the transaction is invalid. We distinguish two outcomes and fail
        // CLOSED on the error path (audit cycle 6, M7):
        //   - lookup succeeds and finds the key image spent -> reject as invalid
        //     (`LedgerError::InvalidBlock`, the existing/correct verdict)
        //   - lookup returns Err (DB failure) -> propagate the DB error up via `?` so
        //     the caller aborts/retries. Previously this used `if let Ok(Some(..))`,
        //     which silently treated a DB error as "not spent" and let a double-spend
        //     pass (fail-open). Propagating with `?` preserves the happy-path verdict
        //     exactly while closing the fail-open hole — a DB error never gets branded
        //     as block-invalid.
        for (i, input) in tx.inputs.clsag().iter().enumerate() {
            if let Some(spent_height) = self.is_key_image_spent(&input.key_image)? {
                return Err(LedgerError::InvalidBlock(format!(
                    "Input {} uses key image already spent at height {}",
                    i, spent_height
                )));
            }
        }

        // Verify CLSAG ring signatures
        tx.verify_ring_signatures()
            .map_err(|e| LedgerError::InvalidBlock(format!("Invalid ring signature: {}", e)))?;

        Ok(())
    }
    fn verify_ring_members(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        for (input_idx, input) in tx.inputs.clsag().iter().enumerate() {
            // Track whether the claimed per-input pseudo-output amount matches
            // any resolved ring member's real UTXO amount. The real input is
            // hidden among decoys, so we cannot identify it directly — but the
            // CLSAG balance proof asserts the real member's committed amount
            // equals `pseudo_output_amount`, and every ring member is verified
            // below to match a real UTXO. Requiring the pseudo-output amount to
            // equal some ring member's UTXO amount therefore binds it to a real
            // UTXO and prevents a producer claiming an inflated input amount to
            // unbalance the transaction-level sum (audit finding I4; composes
            // with the C3 commitment check below).
            let mut pseudo_amount_bound = false;

            for (member_idx, member) in input.ring.iter().enumerate() {
                let utxo = self
                    .get_utxo_by_target_key(&member.target_key)?
                    .ok_or_else(|| {
                        LedgerError::InvalidBlock(format!(
                            "Input {} ring member {} target_key not in UTXO set",
                            input_idx, member_idx
                        ))
                    })?;
                let expected = RingMember::from_output(&utxo.output);
                if expected != *member {
                    return Err(LedgerError::InvalidBlock(format!(
                        "Input {} ring member {} does not match UTXO (target_key/public_key/commitment mismatch — possible counterfeit amount)",
                        input_idx, member_idx
                    )));
                }
                if utxo.output.amount == input.pseudo_output_amount {
                    pseudo_amount_bound = true;
                }
            }

            if !pseudo_amount_bound {
                return Err(LedgerError::InvalidBlock(format!(
                    "Input {} pseudo-output amount {} does not match any resolved ring member's UTXO amount (possible counterfeit input amount)",
                    input_idx, input.pseudo_output_amount
                )));
            }
        }
        Ok(())
    }
    fn verify_cluster_tag_inheritance(
        &self,
        tx: &BothoTransaction,
        height: u64,
    ) -> Result<(), LedgerError> {
        let mut input_rings: Vec<Vec<(ClusterTagVector, u64)>> = Vec::new();
        for input in tx.inputs.clsag() {
            let mut ring: Vec<(ClusterTagVector, u64)> = Vec::new();
            for member in &input.ring {
                if let Some(utxo) = self.get_utxo_by_target_key(&member.target_key)? {
                    ring.push((utxo.output.cluster_tags.clone(), utxo.output.amount));
                }
            }
            input_rings.push(ring);
        }
        check_cluster_tag_inheritance(
            &input_rings,
            &tx.outputs,
            bth_cluster_tax::import_cluster_id_for_height(height).0,
        )
    }
    /// Every input's pseudo-output amount and resolved ring members
    /// `(amount, tags)`, for the protocol 10.0.0 tag rules (#1687). A member
    /// that does not resolve is skipped (C3 rejects such a ring first).
    fn resolve_spend_rings(
        &self,
        tx: &BothoTransaction,
    ) -> Result<Vec<SpendInputTags>, LedgerError> {
        let mut rings = Vec::with_capacity(tx.inputs.clsag().len());
        for input in tx.inputs.clsag() {
            let mut members = Vec::with_capacity(input.ring.len());
            for member in &input.ring {
                if let Some(utxo) = self.get_utxo_by_target_key(&member.target_key)? {
                    members.push((utxo.output.amount, tag_pairs(&utxo.output.cluster_tags)));
                }
            }
            rings.push((input.pseudo_output_amount, members));
        }
        Ok(rings)
    }
    /// The ADR-0007 import floor read from the INPUTS (protocol 10.0.0,
    /// #1687): each input's value (its pseudo-output amount) at the largest
    /// import share among its spend candidates, blended with 1x
    /// (`bth_cluster_tax::import_floor_factor_from_inputs`). The spender cannot
    /// lower it by rewriting its output tags, and a decoy cannot dilute it.
    /// Import membership is the recorded set, fail-closed on DB error.
    fn import_floor_factor_from_inputs(&self, tx: &BothoTransaction) -> Result<u64, LedgerError> {
        let rings = self.resolve_spend_rings(tx)?;
        let mut imports = std::collections::BTreeSet::new();
        for (_, members) in &rings {
            for (_, tags) in members {
                for &(c, _) in tags {
                    if self.is_bridge_import_cluster(c)? {
                        imports.insert(c);
                    }
                }
            }
        }
        let views = spend_ring_views(&rings);
        let spend_rings = spend_rings(&rings, &views);
        Ok(bth_cluster_tax::import_floor_factor_from_inputs(
            &spend_rings,
            &|c| imports.contains(&c),
        ))
    }
    /// The retained-weight floor (protocol 10.0.0, #1687): every output of an
    /// ordinary transfer keeps at least `CONSENSUS_MIN_TAG_RETENTION` (95%) of
    /// each cluster's weight that every spend candidate of a ring carries
    /// (`bth_cluster_tax::first_tag_retention_violation`, which documents the
    /// honest-wallet slack, pruning and truncation exemptions). A settlement is
    /// exempt: it must reclassify all value to background (C8) and pays the
    /// capitalized charge for it.
    fn verify_cluster_tag_retention(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        if tx.settlement.is_some() {
            return Ok(());
        }
        let rings = self.resolve_spend_rings(tx)?;
        let views = spend_ring_views(&rings);
        let spend_rings = spend_rings(&rings, &views);
        let outputs: Vec<Vec<(u64, u32)>> = tx
            .outputs
            .iter()
            .map(|o| tag_pairs(&o.cluster_tags))
            .collect();
        let output_refs: Vec<&[(u64, u32)]> = outputs.iter().map(Vec::as_slice).collect();
        match bth_cluster_tax::first_tag_retention_violation(&spend_rings, &output_refs) {
            None => Ok(()),
            Some(v) => Err(LedgerError::InvalidBlock(format!(
                "output {} keeps weight {} on cluster {}, below the retained-weight floor {} \
                 (protocol 10.0.0, #1687)",
                v.output, v.actual, v.cluster, v.required
            ))),
        }
    }
    fn verify_settlement(&self, tx: &BothoTransaction) -> Result<(), LedgerError> {
        let Some(settlement) = &tx.settlement else {
            return Ok(());
        };

        // Tag-rewrite rule: a settlement produces ONLY background value.
        for (i, out) in tx.outputs.iter().enumerate() {
            if !out.cluster_tags.is_empty() {
                return Err(LedgerError::InvalidBlock(format!(
                    "settlement output {} is not background (carries {} cluster tag(s)); \
                     a settlement must reclassify all value to factor-1",
                    i,
                    out.cluster_tags.len()
                )));
            }
        }

        // Certified value must equal the summed (all-background) outputs.
        let output_sum = tx
            .outputs
            .iter()
            .fold(0u64, |acc, o| acc.saturating_add(o.amount));
        if settlement.settled_value != output_sum {
            return Err(LedgerError::InvalidBlock(format!(
                "settlement settled_value {} does not equal output sum {}",
                settlement.settled_value, output_sum
            )));
        }

        Ok(())
    }
    /// Every per-transaction rule block application enforces on an ordinary
    /// transfer, for a block at `block_height` built on this pre-state (#1920).
    ///
    /// This is the per-transaction part of [`Self::validate_ordinary_body`]
    /// plus the writer's [`Self::verify_transaction`] (key images unspent,
    /// CLSAG signatures) and its key-image recording: first the uniqueness of
    /// the transaction's own key images (`add_block` records each input's key
    /// image through its write transaction, so a repeat within one transaction
    /// is a collision there), then the same functions in the same order as the
    /// block validator: ML-KEM ciphertext shape, C9 structure (ring size,
    /// output cap, dust; protocol 10.0.0), C5 staleness, C3 ring
    /// members, Rule 1 tag shape and C6 tag inheritance, C7 fee floor, C8
    /// settlement structure, then key images and signatures. Every one of
    /// these is a reason `add_block` rejects the block, so their order only
    /// picks which reason is reported. It omits only the checks that span
    /// transactions (the fee-sum overflow guard and key-image uniqueness
    /// across the block), which the caller applies across its candidate set.
    ///
    /// Every rule here reads only the transaction, `block_height` and the
    /// committed pre-state, so a transaction that passes here is accepted by
    /// block application of a block at `block_height` on the same pre-state,
    /// and one that fails would make that block invalid. The block builder's
    /// skip (`Ledger::retain_block_valid_transfers`) and the SCP value check
    /// (`Ledger::check_transfer_for_block`) both call this, so they apply
    /// exactly the rule the block validator applies.
    ///
    /// Keep this in step with `validate_ordinary_body`: a per-transaction rule
    /// added there must be added here too, or the builder can emit a block
    /// the validator rejects (a terminal consensus failure).
    fn verify_transfer_for_block(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<(), LedgerError> {
        let mut own_key_images = std::collections::BTreeSet::new();
        for (i, input) in tx.inputs.clsag().iter().enumerate() {
            if !own_key_images.insert(input.key_image) {
                return Err(LedgerError::InvalidBlock(format!(
                    "Input {} repeats a key image of an earlier input of the same transaction",
                    i
                )));
            }
        }
        for (out_idx, output) in tx.outputs.iter().enumerate() {
            crate::consensus::check_kem_ciphertext(&output.kem_ciphertext).map_err(|e| {
                LedgerError::InvalidBlock(format!("output {} ML-KEM ciphertext: {}", out_idx, e))
            })?;
            crate::consensus::TransactionValidator::check_encrypted_memo(out_idx, &output.e_memo)
                .map_err(|e| {
                LedgerError::InvalidBlock(format!("output {} encrypted memo: {}", out_idx, e))
            })?;
        }
        check_transfer_structure(tx)?;
        crate::consensus::TransactionValidator::check_transaction_size(tx)
            .map_err(|e| LedgerError::InvalidBlock(e.to_string()))?;
        if is_stale_transfer_at(tx, block_height) {
            return Err(LedgerError::InvalidBlock(format!(
                "stale: created_at_height {} + MAX_TX_AGE {} < block height {}",
                tx.created_at_height, MAX_TX_AGE, block_height
            )));
        }
        if is_future_dated_transfer_at(tx, block_height) {
            return Err(LedgerError::InvalidBlock(format!(
                "future-dated: created_at_height {} > block height {} (protocol 10.0.0, #1740)",
                tx.created_at_height, block_height
            )));
        }
        self.verify_ring_members(tx)?;
        if let Some(i) = first_malformed_output_tags(&tx.outputs) {
            return Err(LedgerError::InvalidBlock(format!(
                "output {} has malformed cluster tags ({} entries)",
                i,
                tx.outputs[i].cluster_tags.len()
            )));
        }
        self.verify_cluster_tag_inheritance(tx, block_height)?;
        self.verify_cluster_tag_retention(tx)?;
        self.verify_consensus_fee_floor(tx, block_height)?;
        self.verify_settlement(tx)?;
        self.verify_transaction(tx)
    }
    fn verify_consensus_fee_floor(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<(), LedgerError> {
        let floor = self.consensus_fee_floor(tx, block_height)?;
        if tx.fee < floor {
            return Err(LedgerError::InvalidBlock(format!(
                "transfer tx fee {} is below the consensus fee floor {} (height {})",
                tx.fee, floor, block_height
            )));
        }
        Ok(())
    }
    fn consensus_fee_floor(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
    ) -> Result<u64, LedgerError> {
        self.fee_floor_at_base(tx, block_height, CONSENSUS_FEE_BASE)
    }
    /// The consensus fee floor with the size term priced at `fee_base`
    /// picocredits per byte instead of the neutral [`CONSENSUS_FEE_BASE`].
    ///
    /// At `CONSENSUS_FEE_BASE` this IS the consensus floor (block validity).
    /// At the mempool's congestion base (`Mempool::relay_fee_base`) it is the
    /// relay admission minimum: `Mempool::add_tx` prices the same base curve
    /// and demurrage at the same inclusion height, differing only in that
    /// base. RPC `estimateFee` quotes a wallet's draft transaction through
    /// this one function (#2001), so every send path pays what consensus and
    /// relay will require, including the epoch-0 exit charge (#1685) and the
    /// import floor read from the inputs (#1687).
    fn fee_floor_at_base(
        &self,
        tx: &BothoTransaction,
        block_height: u64,
        fee_base: u64,
    ) -> Result<u64, LedgerError> {
        use bth_cluster_tax::{FeeConfig, TransactionType as FeeTransactionType};

        // Consensus fee config: the canonical, fixed FeeConfig. This is a pure
        // constant (no node-local state), so every node computes the identical
        // curve. It matches the mempool's `FeeConfig::default()`.
        let fee_config = FeeConfig::default();

        // Base minimum fee (size + cluster factor + output penalty + memos),
        // priced at `fee_base` (CONSENSUS_FEE_BASE for the consensus floor).
        let tx_size_bytes = tx.estimate_size();
        let num_outputs = tx.outputs.len();
        let num_memos = tx.outputs.iter().filter(|o| o.has_memo()).count();

        // effective cluster wealth from the tx's OUTPUT tags weighted against
        // committed global per-cluster wealth (fail-closed on DB error, M7).
        let cluster_wealth = self.effective_cluster_wealth_from_outputs(&tx.outputs)?;

        let base_minimum_fee = fee_config.minimum_fee_dynamic_with_outputs(
            FeeTransactionType::Hidden,
            tx_size_bytes,
            cluster_wealth,
            num_outputs,
            num_memos,
            fee_base,
        );

        // Demurrage charge. Resolve the ring members from the committed UTXO
        // set: (value, created_at) for the age quantile here; the factor
        // floor resolves (pseudo amount, members) per input itself
        // (`ring_floored_factor_for_tx`). Fail-closed on DB error.
        let output_sum: u64 = tx
            .outputs
            .iter()
            .fold(0u64, |acc, o| acc.saturating_add(o.amount));

        let mut ring_age_members: Vec<(u64, u64)> = Vec::new();
        for input in tx.inputs.clsag() {
            for member in &input.ring {
                if let Some(utxo) = self.get_utxo_by_target_key(&member.target_key)? {
                    ring_age_members.push((utxo.output.amount, utxo.created_at));
                }
            }
        }

        let policy = crate::monetary::mainnet_policy();
        let blocks_per_year = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);

        // H2/B1: max-quantile age (value-independent order statistic) instead of
        // the value-weighted mean centroid — fresh decoys can no longer drag
        // the demurrage clock to zero.
        let elapsed = bth_cluster_tax::ring_elapsed_quantile(
            &ring_age_members,
            block_height,
            CONSENSUS_RING_AGE_QUANTILE_BPS,
        );

        // B2: floor the spender-claimed factor at the ring floor so
        // background-tagged outputs cannot escape a wealthy ring. Protocol
        // 10.0.0 (#1686): per input the max over the amount-matched members,
        // value-weighted by pseudo-output amount, so decoys cannot dilute it.
        let claimed_factor = fee_config.cluster_factor(cluster_wealth);
        let demurrage_factor =
            self.ring_floored_factor_for_tx(claimed_factor, tx, &fee_config.cluster_curve)?;

        // ADR 0007 (#938): the bridge-import floor. Imported wealth (tagged to a
        // bridge-import cluster) is priced at ≥ F on its import-tagged fraction,
        // so an unwrapped coin cannot be spent at background factor-1 until it
        // circulates the tag off. This is a SEPARATE lower bound from the
        // ring floor above: both are `max` against the demurrage
        // factor, so composing them is a single dominating `max` — no
        // double-floor. It only ever RAISES the factor, and only for value that
        // actually traces to a recorded import cluster.
        //
        // Protocol 10.0.0 (#1687): the floor is ALSO read from the inputs
        // (`import_floor_factor_from_inputs`, the candidates' maximum import
        // share), so dropping the output tags no longer removes it. The
        // output read stays as a further `max` (it prices a release's freshly
        // tagged import output).
        let import_floor = self
            .import_floor_factor_from_outputs(&tx.outputs)?
            .max(self.import_floor_factor_from_inputs(tx)?);
        let demurrage_factor = demurrage_factor.max(import_floor);

        // #925 (background-reset leak, #834): total demurrage is
        // `max(accrued_to_date, capitalized_reset_charge)`. The capitalized term
        // prices a genuine class DOWNGRADE — the spender-declared output factor
        // `claimed_factor` dropping below the composed input-class floor
        // `demurrage_factor` (ring floor B2 + ADR-0007 import floor) — at
        // capitalized future demurrage over the shared
        // `SETTLEMENT_HORIZON_BLOCKS`, mirroring #831's settlement charge. It
        // fires ONLY on a downgrade (`claimed_factor < demurrage_factor`); an
        // in-class or background→background spend has `claimed_factor ==
        // demurrage_factor` ⇒ zero capitalized, so honest holds pay only their
        // accrued-to-date demurrage exactly as before. The young-coin exploit
        // (elapsed ≈ 0 ⇒ accrued ≈ 0) is now caught by the capitalized term.
        // Pure integer math; only ever RAISES the floor (liveness-safe).
        // #1685: the accrued term reads the in-class rate (0 in epoch 0); the
        // capitalized term (downgrade / settlement / import toll) reads the
        // exit-pricing rate, which has no epoch-0 holiday.
        let demurrage = bth_cluster_tax::spend_demurrage_charge_with_exit_rate(
            output_sum,
            demurrage_factor,
            claimed_factor,
            elapsed,
            policy.demurrage_rate_bps(block_height),
            policy.exit_pricing_rate_bps(block_height),
            blocks_per_year,
        );

        Ok(base_minimum_fee.saturating_add(demurrage))
    }
    fn effective_cluster_wealth_from_outputs(
        &self,
        outputs: &[TxOutput],
    ) -> Result<u128, LedgerError> {
        // Exact value-weighted mean (#1876, protocol 9.0.0):
        // floor(Σ_out Σ_tag value_fraction·W_global / Σ_out amount) with a
        // 256-bit numerator (`bth_cluster_tax::wide::WeightedMean`).
        //
        // `get_cluster_wealth` is full-u128 (16-byte accumulator, #626 PR2)
        // and monotonic, so `value_fraction × W_global` and its sum can exceed
        // u128::MAX. Before 9.0.0 they saturated at u128::MAX and were then
        // divided by the unsaturated total value. That did NOT pin the result
        // to u128::MAX / factor 6000 as the old comment claimed: it LOWERED
        // the claimed wealth (and the progressive base fee) for large outputs.
        //
        // `value_fraction = floor(amount × weight / TAG_WEIGHT_SCALE)` keeps
        // its per-entry floor (it fits u128: u64 × u32), so every input the
        // old arithmetic did not overflow gives a bit-identical result. With
        // well-formed tags (Σ weight <= TAG_WEIGHT_SCALE per output, Rule 1)
        // the mean is at most the largest cluster wealth, so it fits u128; a
        // malformed vector can push it higher, and the result is then clamped
        // at u128::MAX (factor 6000), the conservative direction.
        let mut mean = bth_cluster_tax::wide::WeightedMean::new();

        for output in outputs {
            mean.add_weight(output.amount as u128);
            for entry in &output.cluster_tags.entries {
                let value_fraction =
                    (output.amount as u128 * entry.weight as u128) / (TAG_WEIGHT_SCALE as u128);
                let global_wealth = self.get_cluster_wealth(entry.cluster_id.0)?;
                mean.add_product(value_fraction, global_wealth);
            }
        }

        // Zero total value gives 0, as before.
        Ok(mean.floor())
    }
    fn import_floor_factor_from_outputs(&self, outputs: &[TxOutput]) -> Result<u64, LedgerError> {
        use bth_cluster_tax::{ClusterFactorCurve, BRIDGE_IMPORT_FACTOR_FLOOR};

        let background = ClusterFactorCurve::FACTOR_SCALE as u128; // 1× in FACTOR_SCALE
        let floor = BRIDGE_IMPORT_FACTOR_FLOOR as u128; // F in FACTOR_SCALE

        let mut total_value: u128 = 0;
        let mut import_value: u128 = 0;

        for output in outputs {
            let amount = output.amount as u128;
            total_value = total_value.saturating_add(amount);
            for entry in &output.cluster_tags.entries {
                if self.is_bridge_import_cluster(entry.cluster_id.0)? {
                    let tagged =
                        amount.saturating_mul(entry.weight as u128) / (TAG_WEIGHT_SCALE as u128);
                    import_value = import_value.saturating_add(tagged);
                }
            }
        }

        if total_value == 0 {
            return Ok(ClusterFactorCurve::FACTOR_SCALE);
        }
        // Clamp defensively: a malformed tag set could push import_value past
        // total_value; the blend must never exceed F.
        let import_value = import_value.min(total_value);
        let background_value = total_value - import_value;

        // Value-weighted blend of F (import fraction) and 1× (rest).
        let blended = (floor
            .saturating_mul(import_value)
            .saturating_add(background.saturating_mul(background_value)))
            / total_value;
        Ok(blended as u64)
    }
    /// One ring member's effective cluster wealth from its tags,
    /// `Σ_tag floor(weight × W_global / TAG_WEIGHT_SCALE)`, fail-closed on DB
    /// error.
    ///
    /// Exact per tag (#1876, protocol 9.0.0): before 9.0.0 the product
    /// saturated at u128::MAX BEFORE the divide, which lowered the member's
    /// wealth to u128::MAX / TAG_WEIGHT_SCALE for any cluster past ~3.4e32
    /// pico. The per-tag floor is kept, so non-overflowing inputs are
    /// bit-identical to before. The sum saturates; each term is already
    /// exact, so the saturating sum equals min(true sum, u128::MAX): a final
    /// clamp (factor 6000, the conservative direction) that well-formed tags
    /// (Σ weight <= TAG_WEIGHT_SCALE) never reach.
    fn ring_member_wealth(&self, tags: &[(u64, u32)]) -> Result<u128, LedgerError> {
        let mut member_wealth: u128 = 0;
        for &(cluster, weight) in tags {
            // `get_cluster_wealth` is full-u128 (16-byte LE accumulator).
            let global_wealth = self.get_cluster_wealth(cluster)?;
            member_wealth = member_wealth.saturating_add(bth_cluster_tax::wide::mul_div_floor(
                weight as u128,
                global_wealth,
                TAG_WEIGHT_SCALE as u128,
            ));
        }
        Ok(member_wealth)
    }
    /// The ring floor on the demurrage factor (protocol 10.0.0, #1686),
    /// `max(claimed_factor, floor)`. `rings` are the inputs as
    /// [`Self::resolve_spend_rings`] returns them: each input's
    /// `pseudo_output_amount` and resolved members `(amount, tags)`.
    ///
    /// Each member's effective wealth is resolved fail-closed
    /// ([`Self::ring_member_wealth`]); the floor is the pure, shared
    /// `bth_cluster_tax::amount_matched_ring_floor_factor`: per input, the
    /// MAX wealth over the members whose amount equals the pseudo-output
    /// amount (the spend candidates, `bth_cluster_tax::amount_matched`, the
    /// same selection the #1687 rules use); across inputs, the value-weighted
    /// mean by pseudo-output amount; then the curve, as the claimed side.
    ///
    /// Before 10.0.0 this was `ring_centroid_implied_factor`, the
    /// value-weighted mean over every member of every ring pooled. The
    /// spender picks the decoys, so high-value background decoys diluted it
    /// (#1686: a 1 BTH coin from a 10M BTH cluster with 100k BTH decoys paid
    /// 0% of the undiluted downgrade charge). A decoy cannot lower the new
    /// floor: the spent member is always a candidate of its input.
    fn ring_floored_factor(
        &self,
        claimed_factor: u64,
        rings: &[SpendInputTags],
        curve: &bth_cluster_tax::ClusterFactorCurve,
    ) -> Result<u64, LedgerError> {
        let mut wealths: Vec<Vec<(u64, u128)>> = Vec::with_capacity(rings.len());
        for (_, members) in rings {
            let mut resolved = Vec::with_capacity(members.len());
            for (amount, tags) in members {
                resolved.push((*amount, self.ring_member_wealth(tags)?));
            }
            wealths.push(resolved);
        }
        let inputs: Vec<bth_cluster_tax::RingFloorInput<'_>> = rings
            .iter()
            .zip(&wealths)
            .map(|((pseudo, _), members)| bth_cluster_tax::RingFloorInput {
                pseudo_amount: *pseudo,
                members,
            })
            .collect();
        let floor = bth_cluster_tax::amount_matched_ring_floor_factor(&inputs, curve);
        Ok(claimed_factor.max(floor))
    }
    /// [`Self::ring_floored_factor`] over `tx`'s inputs, resolved from the
    /// committed UTXO set by [`Self::resolve_spend_rings`] (the same
    /// resolution the #1687 import floor and retention rule read). The
    /// consensus fee floor and mempool admission both call this.
    fn ring_floored_factor_for_tx(
        &self,
        claimed_factor: u64,
        tx: &BothoTransaction,
        curve: &bth_cluster_tax::ClusterFactorCurve,
    ) -> Result<u64, LedgerError> {
        let rings = self.resolve_spend_rings(tx)?;
        self.ring_floored_factor(claimed_factor, &rings, curve)
    }
    /// The full shared ordinary block checks: the cheap header-only prefix
    /// ([`Self::validate_ordinary_header`]) followed by the body checks
    /// ([`Self::validate_ordinary_body`]), in that order. Returns the
    /// validated fee sum.
    fn validate_ordinary_block(
        &self,
        block: &Block,
        state: &ChainState,
        root: RootRule,
    ) -> Result<u64, LedgerError> {
        self.validate_ordinary_header(block, state)?;
        self.validate_ordinary_body(block, state, root)
    }
    /// The header-only prefix of the ordinary checks (#1670 §1): height,
    /// parent hash, minting-tx/header agreement, the coinbase ML-KEM
    /// ciphertext shape (#1677), chain-expected difficulty and PoW. Every
    /// check is a pure function of the block header, its minting tx and the
    /// pinned [`ChainState`]: no UTXO, context or block-table read. The V2
    /// validator (`lottery_v2::validate_block`) runs it BEFORE the candidate
    /// scan, so a gossiped fork block (wrong parent) or a block without PoW
    /// is rejected without paying for a scan or any payout derivation.
    fn validate_ordinary_header(
        &self,
        block: &Block,
        state: &ChainState,
    ) -> Result<(), LedgerError> {
        // Validate block height
        let expected_height = state.height + 1;
        if block.height() != expected_height {
            return Err(LedgerError::InvalidBlock(format!(
                "Expected height {}, got {}",
                expected_height,
                block.height()
            )));
        }

        // Validate prev_block_hash
        if block.header.prev_block_hash != state.tip_hash {
            return Err(LedgerError::InvalidBlock(
                "Previous block hash mismatch".to_string(),
            ));
        }

        // Header / minting-tx consistency: the minting tx must agree with the
        // header on the fields that feed PoW and emission. Otherwise a
        // producer can declare one difficulty/height/prev-hash in the header
        // (used by is_valid_pow and our checks here) and a different one in
        // the minting tx (which the SCP proposer path would have rejected).
        if block.minting_tx.block_height != block.height() {
            return Err(LedgerError::InvalidBlock(format!(
                "Minting tx height {} does not match header height {}",
                block.minting_tx.block_height,
                block.height()
            )));
        }
        if block.minting_tx.prev_block_hash != block.header.prev_block_hash {
            return Err(LedgerError::InvalidBlock(
                "Minting tx prev_block_hash does not match header".to_string(),
            ));
        }
        if block.minting_tx.difficulty != block.header.difficulty {
            return Err(LedgerError::InvalidBlock(
                "Minting tx difficulty does not match header".to_string(),
            ));
        }
        if block.minting_tx.minter_view_key != block.header.minter_view_key
            || block.minting_tx.minter_spend_key != block.header.minter_spend_key
        {
            return Err(LedgerError::InvalidBlock(
                "Minting tx minter keys do not match header".to_string(),
            ));
        }

        // Universal ML-KEM (6.0.0, #958/#973; ledger parity #1677): the
        // coinbase must carry exactly one ML-KEM-768 ciphertext, the same
        // rule SCP's `validate_minting_tx_intrinsic` applies. Without it a
        // block reaching `add_block` without SCP intrinsic validation (sync,
        // replay) could carry `Some(vec![])`, which `MintingTx::hash` aliases
        // with `None`. Shared function, so the two gates cannot drift; a no-op
        // when `KEM_CIPHERTEXT_ENFORCED` is false (no-PQ / pre-6.0.0 builds).
        crate::consensus::check_kem_ciphertext(&block.minting_tx.kem_ciphertext)
            .map_err(|e| LedgerError::InvalidBlock(format!("Coinbase ML-KEM ciphertext: {}", e)))?;

        // C1: Enforce chain-expected difficulty.
        //
        // is_valid_pow() only proves the PoW hash is below the header's *own*
        // difficulty field — without this check a producer can declare a
        // trivial difficulty and have us accept the block at near-zero PoW.
        if block.header.difficulty != state.difficulty {
            return Err(LedgerError::InvalidBlock(format!(
                "Block difficulty {:#x} does not match expected {:#x}",
                block.header.difficulty, state.difficulty
            )));
        }

        // Single-block sync/1 fit invariant (protocol 10.0.0, #2065): every
        // consensus-valid block must serialize to at most
        // `MAX_SYNC1_SINGLE_BLOCK_BYTES` (10,485,746 B) so a 1-block
        // `SyncResponse::Blocks` (13-byte bincode envelope) is strictly
        // `< MAX_RESPONSE_SIZE` (10 MiB) on `/botho/sync/1.0.0`. Checked here in
        // the header prefix so an oversized block is rejected before RandomX
        // PoW or the V2 lottery candidate scan.
        let block_bytes = bincode::serialized_size(block)
            .map_err(|e| LedgerError::Serialization(e.to_string()))?;
        if block_bytes > bth_transaction_types::constants::MAX_SYNC1_SINGLE_BLOCK_BYTES {
            return Err(LedgerError::InvalidBlock(format!(
                "Block serialized size {} exceeds sync/1 single-block limit {}",
                block_bytes,
                bth_transaction_types::constants::MAX_SYNC1_SINGLE_BLOCK_BYTES
            )));
        }

        // Validate PoW (against the now-verified expected difficulty).
        if !block.header.is_valid_pow() {
            return Err(LedgerError::InvalidBlock(
                "Invalid proof of work".to_string(),
            ));
        }
        Ok(())
    }
    /// The ordinary checks after the header prefix: reward, timestamps, the
    /// body root, output ciphertext shape, C9 structure (ring size, output cap,
    /// dust), fees, staleness, ring members, tag
    /// inheritance, fee floor and settlements. Callers must have run
    /// [`Self::validate_ordinary_header`] against the same `state` first.
    fn validate_ordinary_body(
        &self,
        block: &Block,
        state: &ChainState,
        root: RootRule,
    ) -> Result<u64, LedgerError> {
        // C2a: Recompute the block reward from the emission schedule and
        // chain state. Without this a producer can claim any reward, inflating
        // supply arbitrarily.
        let expected_reward = calculate_block_reward(block.height(), state.total_mined);
        if block.minting_tx.reward != expected_reward {
            return Err(LedgerError::InvalidBlock(format!(
                "Block reward {} does not match expected {} at height {}",
                block.minting_tx.reward,
                expected_reward,
                block.height()
            )));
        }

        // C2b: Timestamp sanity.
        //
        // Protocol 8.0.0 (#1848): the lower bound is median time past —
        // `timestamp > MTP(last 11 blocks)` — and it REPLACES the 7.x parent
        // monotonicity rule (`timestamp >= tip_timestamp`). Under the parent
        // rule one forward-dated tip (up to the future bound ahead) made every
        // honest `now` stamp invalid, so its producer became the only valid
        // minter. A single outlier cannot move an 11-block median. Backward
        // stamps relative to the parent are now legal; the difficulty
        // controller floors the observed gap (`observed_block_time`). The
        // future bound prevents a producer from biasing timestamp-derived
        // state forward. The header timestamp and the minting-tx timestamp
        // must agree (the SCP proposer path validates the minting tx's
        // timestamp; we hold the gossip path to the same rule).
        if block.minting_tx.timestamp != block.header.timestamp {
            return Err(LedgerError::InvalidBlock(
                "Minting tx timestamp does not match header".to_string(),
            ));
        }
        let median_time_past = state.median_time_past();
        if !timestamp_after_mtp(block.header.timestamp, median_time_past) {
            return Err(LedgerError::InvalidBlock(format!(
                "Block timestamp {} is not after median time past {}",
                block.header.timestamp, median_time_past
            )));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .map_err(|_| LedgerError::InvalidBlock("System time before UNIX epoch".to_string()))?;
        if !ledger_timestamp_within_future_bound(block.header.timestamp, now) {
            return Err(LedgerError::InvalidBlock(format!(
                "Block timestamp {} is too far in the future (now={})",
                block.header.timestamp, now
            )));
        }

        // C4: Verify the header root commits to the actual block body.
        //
        // header.tx_root feeds the header hash (the block's identity), but NOT
        // the PoW preimage (`BlockHeader::pow_hash`: nonce ‖ prev ‖ minter
        // keys), so a relay can swap the body under a valid PoW unless we
        // re-derive and compare here. Under V2 (protocol 7.0.0, #1640) the
        // root also commits every lottery payout record, so a payout
        // disagreement changes the block hash instead of hiding under it.
        let expected_tx_root = match root {
            RootRule::Legacy => Block::compute_tx_root(&block.transactions),
            RootRule::BodyV2(hash) => hash,
        };
        if block.header.tx_root != expected_tx_root {
            return Err(LedgerError::InvalidBlock(
                "Block tx_root does not match transactions".to_string(),
            ));
        }

        // Universal ML-KEM (#958/#973; ledger parity #1677): every ordinary
        // transaction output carries exactly one ML-KEM-768 ciphertext, the
        // rule SCP's `validate_transfer_tx` applies to the value. Lottery
        // payouts need no separate check: under V2 a payout's ciphertext must
        // equal its canonical record's, which inherits the winning output's
        // ciphertext verbatim (`lottery_v2::bind_outputs`), and that output
        // was itself shape-checked here when its block was applied.
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            for (out_idx, output) in tx.outputs.iter().enumerate() {
                crate::consensus::check_kem_ciphertext(&output.kem_ciphertext).map_err(|e| {
                    LedgerError::InvalidBlock(format!(
                        "Transaction {} output {} ML-KEM ciphertext: {}",
                        tx_idx, out_idx, e
                    ))
                })?;
            }
        }

        // C9 (protocol 10.0.0, #1684 / #1772, ADR 0014): structural consensus
        // rules. Every ring has at least `MIN_RING_SIZE` (20) members, a
        // transaction has between 1 and `MAX_OUTPUTS` (16) outputs, and no
        // output is below `DUST_THRESHOLD`. Before 10.0.0 only the mempool
        // checked these, so a proposer could include its own small-ring, dust
        // or over-wide transaction. The predicate is the one mempool admission
        // and SCP value validation call
        // (`Transaction::check_consensus_structure`), so the three cannot
        // drift. A pure function of the transaction (no reads), so proposer
        // and validators agree. `MIN_TX_FEE` is NOT part of it: fees are
        // priced by C7 (`consensus_fee_floor`).
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            check_transfer_structure(tx).map_err(|e| match e {
                LedgerError::InvalidBlock(msg) => {
                    LedgerError::InvalidBlock(format!("Transaction {}: {}", tx_idx, msg))
                }
                other => other,
            })?;
        }

        // Wire-size consensus rules (protocol 10.0.0, #2065): every output's
        // optional `EncryptedMemo` is fixed-width `ENCRYPTED_MEMO_SIZE` (66 B)
        // and every ordinary transfer serializes to at most
        // `MAX_TRANSACTION_SIZE` (100 KiB), matching SCP intrinsic validation
        // (`TransactionValidator::validate_transfer_tx`) and
        // `verify_transfer_for_block`.
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            for (out_idx, output) in tx.outputs.iter().enumerate() {
                crate::consensus::TransactionValidator::check_encrypted_memo(
                    out_idx,
                    &output.e_memo,
                )
                .map_err(|e| {
                    LedgerError::InvalidBlock(format!(
                        "Transaction {} output {} encrypted memo: {}",
                        tx_idx, out_idx, e
                    ))
                })?;
            }
            crate::consensus::TransactionValidator::check_transaction_size(tx)
                .map_err(|e| LedgerError::InvalidBlock(format!("Transaction {}: {}", tx_idx, e)))?;
        }

        // Fee-sum overflow guard (#599, #663). Per-tx fees are
        // attacker-influenced, so accumulate with `checked_add` and reject on
        // overflow with a typed error rather than wrapping silently or (under
        // `overflow-checks = true`, which the release profile now carries)
        // panicking the node. Runs here — right after the tx list is bound to
        // the header (C4) and before the expensive gates — so a crafted
        // overflow block is rejected early and deterministically: the check is
        // a pure function of the block contents, so proposer and validators
        // reach the same verdict (no fork). The validated sum is reused by the
        // fee-accounting section below.
        let block_fees: u64 = checked_block_fees(block)?;

        // C5 (issue #451): Deterministic height-based staleness backstop.
        //
        // Reject any block that contains a transfer tx that is too old relative
        // to the block's OWN height. This mirrors the staleness rule that the
        // SCP transfer-validity gate used to enforce against the local *current
        // tip* (`validate_transfer_tx`, removed in #451 because tip-dependence
        // is the #417-class fork condition). Evaluated against `block.height()`
        // — which is identical on every honest node applying block N — this
        // check is deterministic and cannot diverge across nodes.
        //
        // Honest block-builders already filter these out at build time
        // (`BlockBuilder::build_from_externalized`), so this is defense-in-depth
        // against a malformed/adversarial block, not the primary gate (it never
        // fires for blocks we build → no externalize-then-reject halt).
        if let Some(tx_idx) = first_stale_transfer_tx(block) {
            let tx = &block.transactions[tx_idx];
            return Err(LedgerError::InvalidBlock(format!(
                "Transaction {} is stale: created_at_height {} + MAX_TX_AGE {} < block height {}",
                tx_idx,
                tx.created_at_height,
                MAX_TX_AGE,
                block.height()
            )));
        }

        // C5b (protocol 10.0.0, #1740): a transfer may not be dated after the
        // block that includes it. Deterministic like C5 (the block's own
        // height). Together with Rule 2 this keeps a release from carrying a
        // future epoch's import-cluster id.
        if let Some(tx_idx) = block
            .transactions
            .iter()
            .position(|tx| is_future_dated_transfer_at(tx, block.height()))
        {
            let tx = &block.transactions[tx_idx];
            return Err(LedgerError::InvalidBlock(format!(
                "Transaction {} is future-dated: created_at_height {} > block height {}",
                tx_idx,
                tx.created_at_height,
                block.height()
            )));
        }

        // C3: Resolve every ring member against the UTXO set.
        //
        // CLSAG verifies signatures over the *claimed* ring; without this
        // check a producer can fabricate ring members (target_key they
        // control + arbitrary commitment) and the signature verifies while
        // the balance check passes against the fabricated amount, minting
        // value out of thin air. Mempool already does this for tx
        // admission, but blocks bypass the mempool.
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            self.verify_ring_members(tx).map_err(|e| {
                LedgerError::InvalidBlock(format!(
                    "Transaction {} ring member validation failed: {}",
                    tx_idx, e
                ))
            })?;
        }

        // C6 (issue #576, H2-B3): cluster-tag inflation guard.
        //
        // Wire the existing transaction-core conservation-of-mass validator
        // (`validate_cluster_tag_inheritance`) into the consensus path so a
        // block carrying a tx with tag-INFLATED outputs is rejected at block
        // acceptance, not merely at mempool admission (blocks bypass the
        // mempool). The check is a pure function of the transaction plus the
        // committed UTXO state — integer/`BTreeMap` only, no node-local state —
        // so a proposer and a validator reach the same verdict (no fork). It
        // runs after C3, which has already bound every ring member to a real
        // UTXO. See `check_cluster_tag_inheritance`.
        //
        // Protocol 8.0.0 (#1857) adds two rules on output tags here:
        // - Rule 1, first: every output's vector is `ClusterTagVector::is_valid` (at
        //   most 16 sorted, unique entries totalling at most 100%), so the C6 and
        //   fee-floor arithmetic below never see out-of-range vectors and one output
        //   can credit at most its own value to cluster wealth.
        // - Rule 2, inside the C6 call: an output may name a cluster absent from every
        //   ring member only if it is the bridge-import cluster of this block's epoch
        //   (`import_cluster_id_for_height(block.height())`).
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            if let Some(i) = first_malformed_output_tags(&tx.outputs) {
                return Err(LedgerError::InvalidBlock(format!(
                    "Transaction {} output {} has malformed cluster tags ({} entries); \
                     every output must satisfy ClusterTagVector::is_valid (#1857)",
                    tx_idx,
                    i,
                    tx.outputs[i].cluster_tags.len()
                )));
            }
            self.verify_cluster_tag_inheritance(tx, block.height())
                .map_err(|e| {
                    LedgerError::InvalidBlock(format!(
                        "Transaction {} cluster-tag inheritance validation failed: {}",
                        tx_idx, e
                    ))
                })?;
            // Protocol 10.0.0 (#1687): the retained-weight floor.
            self.verify_cluster_tag_retention(tx).map_err(|e| {
                LedgerError::InvalidBlock(format!(
                    "Transaction {} cluster-tag retention validation failed: {}",
                    tx_idx, e
                ))
            })?;
        }

        // C7 (issue #578, H1-B4): deterministic consensus fee floor.
        //
        // Reject any block containing a transfer tx whose `fee` is below the
        // consensus floor `base_minimum_fee + demurrage_charge` recomputed here
        // from the transaction and committed chain state at `block.height()`.
        // This is the sole enforcement of the demurrage stock-level term of the
        // Gini mechanism (a miner could otherwise include own/under-fee txs and
        // evade demurrage entirely). The floor is CONGESTION-FREE: the mempool's
        // node-local dynamic fee base (f64 EMA) is deliberately
        // excluded, so a node with a hot vs. cold congestion EMA accepts the
        // SAME set of blocks (design #574 Q1/Q2, audit cycle 6 M1). Runs after
        // C3 (ring resolution) and C6 (tag inheritance), reusing the same
        // committed-UTXO ring resolution, and BEFORE this block's outputs are
        // applied — so the proposer and every validator compute identical floors
        // (no fork). See `verify_consensus_fee_floor`.
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            self.verify_consensus_fee_floor(tx, block.height())
                .map_err(|e| match e {
                    LedgerError::InvalidBlock(msg) => LedgerError::InvalidBlock(format!(
                        "Transaction {} fee-floor validation failed: {}",
                        tx_idx, msg
                    )),
                    // Propagate DB errors unchanged (fail-closed, M7).
                    other => other,
                })?;
        }

        // C8 (issue #831): demurrage-settlement structural validity.
        //
        // A settlement is the sanctioned wrap on-ramp (#822/#825): it
        // reclassifies wealthy-cluster value down to factor-1/background in
        // exchange for wrap eligibility. C7 above already priced the capitalized
        // settlement charge — because a settlement's outputs are background, the
        // shared `spend_demurrage_charge` fires its `capitalized_reset_charge`
        // term (== `demurrage_settlement_charge`) at the ring-floored input
        // class, so an under-paid settlement is already rejected. This check
        // enforces the STRUCTURAL rules that make the `settlement` flag mean
        // exactly what `wrap_eligible` trusts: every output is background (the
        // tag-rewrite rule; the one sanctioned full mass-drop to background) and
        // the certified `settled_value` matches the outputs. Pure tag/integer
        // comparison — no node-local state, proposer == validator. Non-settlement
        // txs are untouched.
        for (tx_idx, tx) in block.transactions.iter().enumerate() {
            self.verify_settlement(tx).map_err(|e| match e {
                LedgerError::InvalidBlock(msg) => LedgerError::InvalidBlock(format!(
                    "Transaction {} settlement validation failed: {}",
                    tx_idx, msg
                )),
                other => other,
            })?;
        }

        Ok(block_fees)
    }
}
impl ValidationReads for Ledger {
    fn get_utxo_by_target_key(&self, key: &[u8; 32]) -> Result<Option<Utxo>, LedgerError> {
        Ledger::get_utxo_by_target_key(self, key)
    }
    fn get_cluster_wealth(&self, id: u64) -> Result<u128, LedgerError> {
        Ledger::get_cluster_wealth(self, id)
    }
    fn is_bridge_import_cluster(&self, id: u64) -> Result<bool, LedgerError> {
        Ledger::is_bridge_import_cluster(self, id)
    }
    fn is_key_image_spent(&self, key: &[u8; 32]) -> Result<Option<u64>, LedgerError> {
        Ledger::is_key_image_spent(self, key)
    }
}
/// C9 (protocol 10.0.0, #1684 / #1772, ADR 0014): the structural consensus
/// rules on one transfer, as a block-validity error.
///
/// Delegates to `Transaction::check_consensus_structure`, the predicate SCP
/// value validation and mempool admission share, so block application,
/// nomination and relay apply one rule set: ring size >= `MIN_RING_SIZE`,
/// 1..=`MAX_OUTPUTS` outputs, no output below `DUST_THRESHOLD`. No exemptions:
/// every `Transaction` in a block body is an ordinary transfer (settlements
/// included). The coinbase is a `MintingTx` and lottery payouts are derived
/// records, so neither passes through here.
pub(in crate::ledger) fn check_transfer_structure(
    tx: &BothoTransaction,
) -> Result<(), LedgerError> {
    tx.check_consensus_structure().map_err(|e| {
        LedgerError::InvalidBlock(format!("structural consensus rule violated: {}", e))
    })
}

fn candidate_record(
    row: Result<(&[u8], &[u8]), heed::Error>,
    policy: ReadPolicy,
    check_context: &mut dyn FnMut(&Utxo) -> Result<(), LedgerError>,
) -> Result<Option<Utxo>, LedgerError> {
    match policy {
        ReadPolicy::Legacy => Ok(row
            .ok()
            .and_then(|(_, value)| bincode::deserialize::<Utxo>(value).ok())),
        ReadPolicy::Strict => {
            let (key, value) = row.map_err(|e| LedgerError::Database(e.to_string()))?;
            let utxo: Utxo = crate::ledger::experimental::decode(value)?;
            if key != utxo.id.to_bytes() {
                return Err(LedgerError::InconsistentRecord("candidate key/id".into()));
            }
            check_context(&utxo)?;
            Ok(Some(utxo))
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub(in crate::ledger) fn lottery_candidates(
    tables: &WriteTables,
    txn: &heed::RoTxn<'_>,
    block_height: u64,
    seed: &[u8; 32],
    config: &LotteryDrawConfig,
    policy: ReadPolicy,
    mut check_context: &mut dyn FnMut(&Utxo) -> Result<(), LedgerError>,
) -> Result<Vec<LotteryCandidate>, LedgerError> {
    use bth_cluster_tax::ClusterFactorCurve;
    use std::{collections::HashMap, ops::Bound};

    /// Deterministic cap on the lottery candidate set. Must be the same
    /// for proposers and validators (consensus-critical).
    const MAX_LOTTERY_CANDIDATES: usize = 10_000;

    let mut candidates = Vec::new();
    // Per-cluster global wealth cache for this scan (u128, #626)
    let mut wealth_cache: HashMap<u64, u128> = HashMap::new();
    let factor_curve = ClusterFactorCurve::default_params();

    // Seed-derived 36-byte start offset into the UTXO-id keyspace. Consensus
    // callers pass the PoW-bound V2 lottery seed (#1676), never a raw
    // header hash.
    let offset_key = Ledger::lottery_candidate_offset_key(seed, block_height);
    let offset_slice: &[u8] = &offset_key;

    // Wraparound rotation: walk `[offset, end)` then `[start, offset)`.
    // The two half-open ranges partition the UTXO keyspace exactly once
    // (disjoint, no overlap, no double-count), so chaining them visits
    // every UTXO once, starting at the seed-derived offset and wrapping to
    // the start — a deterministic, per-block-rotating window. The cap break
    // stops collection once 10k eligible UTXOs are gathered; if the eligible
    // set is <= 10k we never break and collect them all.
    let upper = tables
        .utxo_db
        .range(
            txn,
            &(Bound::Included(offset_slice), Bound::<&[u8]>::Unbounded),
        )
        .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;
    let lower = tables
        .utxo_db
        .range(
            txn,
            &(Bound::<&[u8]>::Unbounded, Bound::Excluded(offset_slice)),
        )
        .map_err(|e| LedgerError::Database(format!("Failed to create iterator: {}", e)))?;

    for result in upper.chain(lower) {
        // CONSENSUS-CRITICAL: the candidate set (including the cap, the
        // seed-derived start offset, and the wraparound order) must be
        // identical for the block proposer and every validator, because
        // lottery verification re-runs the draw. The offset is a pure
        // function of (seed, height); LMDB range iteration order
        // is key order, a deterministic function of the UTXO set.
        if candidates.len() >= MAX_LOTTERY_CANDIDATES {
            break;
        }

        if let Some(utxo) = candidate_record(result, policy, &mut check_context)? {
            // Check eligibility: circulation window (mature but recently
            // created) and dust floor. The recency upper bound
            // (age <= circulation_window) is the Path C addition; it
            // must match LotteryCandidate::is_eligible so ρ (the reward-
            // cap denominator) is consistent across nodes.
            let age = block_height.saturating_sub(utxo.created_at);
            if age >= config.min_utxo_age
                && age <= config.circulation_window
                && utxo.output.amount >= config.min_utxo_value
            {
                // Convert ClusterTagVector to TagVector for entropy calculation
                let tag_vector = Ledger::cluster_tags_to_tag_vector(&utxo.output.cluster_tags);

                // Create candidate with UTXO ID (36 bytes: tx_hash || output_index)
                let utxo_id = utxo.id.to_bytes();

                // Effective cluster wealth for this UTXO: tag weights
                // against global per-cluster wealth (background
                // contributes zero), then mapped through the
                // fixed-point factor curve. Used by ClusterWeighted
                // winner selection; deterministic across nodes.
                let mut weighted: u128 = 0;
                for entry in &utxo.output.cluster_tags.entries {
                    let global = match wealth_cache.entry(entry.cluster_id.0) {
                        std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            // 16-byte LE u128 accumulator (#626). A
                            // wrong-width value fails closed (propagates)
                            // rather than silently reading as 0 wealth,
                            // which would mis-tilt the consensus lottery.
                            let w = match tables
                                .cluster_wealth_db
                                .get(txn, entry.cluster_id.0.to_le_bytes().as_slice())
                                .map_err(|e| {
                                    LedgerError::Database(format!(
                                        "Failed to get cluster wealth: {}",
                                        e
                                    ))
                                })? {
                                Some(bytes) => decode_cluster_wealth(bytes)?,
                                None => 0u128,
                            };
                            *e.insert(w)
                        }
                    };
                    weighted =
                        weighted.saturating_add((entry.weight as u128).saturating_mul(global));
                }
                // Full u128 effective wealth: `factor()` accepts u128
                // (log-domain curve, #626 PR 1), so the lottery tilt uses
                // the un-clamped accumulator directly.
                let effective_wealth = weighted / TAG_WEIGHT_SCALE as u128;
                // factor() returns FACTOR_SCALE units (1000..6000),
                // which LotteryCandidate uses directly (integer
                // fixed-point, consensus-deterministic)
                let cluster_factor = factor_curve.factor(effective_wealth);

                let candidate = LotteryCandidate::new(
                    utxo_id,
                    utxo.output.amount,
                    cluster_factor,
                    &tag_vector,
                    utxo.created_at,
                );

                candidates.push(candidate);
            }
        }
    }

    debug!(
        block_height = block_height,
        candidate_count = candidates.len(),
        "Found lottery validation candidates"
    );

    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::{v2::STRICT_SCANS, *};
    use crate::{
        consensus::ML_KEM_768_CIPHERTEXT_BYTES,
        transaction::{
            ClsagRingInput, EncryptedMemo, RingMember, Transaction, TxOutput, Utxo, UtxoId,
            ENCRYPTED_MEMO_SIZE, MIN_RING_SIZE, PICOCREDITS_PER_CREDIT,
        },
        wallet::Wallet,
    };
    use bth_transaction_types::{constants::MAX_SYNC1_SINGLE_BLOCK_BYTES, MAX_TRANSACTION_SIZE};
    use tempfile::TempDir;

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    fn open_test_ledger(dir: &Path) -> Ledger {
        let ledger = Ledger::open(dir).unwrap();
        ledger.set_difficulty(u64::MAX).unwrap();
        ledger
    }

    fn template_block(ledger: &Ledger, wallet: &Wallet, txs: Vec<Transaction>) -> Block {
        let state = ledger.get_chain_state().unwrap();
        let tip = ledger.get_tip().unwrap();
        let mut block = Block::new_template_with_txs(
            &tip,
            &wallet.default_address(),
            state.difficulty,
            calculate_block_reward(state.height + 1, state.total_mined),
            txs,
        );
        block.header.timestamp = state.fast_chain_timestamp();
        block.minting_tx.timestamp = block.header.timestamp;
        block
    }

    fn mine_empty(ledger: &Ledger, wallet: &Wallet) -> Block {
        let block = ledger
            .seal_block(template_block(ledger, wallet, vec![]))
            .unwrap();
        ledger.add_block(&block).unwrap();
        block
    }

    #[test]
    fn add_block_and_transfer_check_enforce_sync1_block_tx_and_memo_bounds() {
        let dir = TempDir::new().unwrap();
        let ledger = open_test_ledger(dir.path());
        let wallet = Wallet::from_mnemonic(WORDS).unwrap();
        let mut mined = Vec::new();
        for _ in 0..30 {
            mined.push(mine_empty(&ledger, &wallet));
        }

        let input: Utxo = ledger
            .get_utxo(&UtxoId::new(mined[2].hash(), 0))
            .unwrap()
            .unwrap();
        let fee = PICOCREDITS_PER_CREDIT;
        let state = ledger.get_chain_state().unwrap();
        let mut honest_out = TxOutput::new_hybrid_to_address(
            input.output.amount - fee,
            &wallet.default_address(),
            0,
            None,
            ClusterTagVector::empty(),
        )
        .unwrap();
        honest_out.e_memo = Some(EncryptedMemo {
            ciphertext: vec![0x5A; ENCRYPTED_MEMO_SIZE],
        });
        let honest_tx = wallet
            .create_private_transaction(
                std::slice::from_ref(&input),
                vec![honest_out],
                fee,
                state.height,
                &ledger,
            )
            .unwrap();

        assert!(matches!(
            ledger
                .check_transfer_for_block(&honest_tx, state.height, state.tip_hash)
                .unwrap(),
            crate::ledger::TransferBlockCheck::Valid
        ));

        // 1. Wrong-length EncryptedMemo (!= 66 B) is rejected by both
        //    `check_transfer_for_block` and `add_block`.
        for bad_len in [0usize, ENCRYPTED_MEMO_SIZE - 1, ENCRYPTED_MEMO_SIZE + 1] {
            let mut bad_memo_tx = honest_tx.clone();
            bad_memo_tx.outputs[0].e_memo = Some(EncryptedMemo {
                ciphertext: vec![0x33; bad_len],
            });
            match ledger
                .check_transfer_for_block(&bad_memo_tx, state.height, state.tip_hash)
                .unwrap()
            {
                crate::ledger::TransferBlockCheck::Invalid(msg) => {
                    assert!(msg.contains("encrypted memo"), "unexpected reason: {msg}");
                }
                other => panic!("expected Invalid for {bad_len}-B memo, got {other:?}"),
            }
            let sealed_bad_memo = ledger
                .seal_block(template_block(&ledger, &wallet, vec![bad_memo_tx]))
                .unwrap();
            let err = ledger.add_block(&sealed_bad_memo).unwrap_err();
            assert!(
                matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("encrypted memo")),
                "bad_len={bad_len}: got {err:?}"
            );
        }

        // 2. Oversized transfer (> 102,400 B) with valid 66-B memo is rejected by both
        //    `check_transfer_for_block` and `add_block`.
        let synth_ring: Vec<RingMember> = (0..MIN_RING_SIZE)
            .map(|i| RingMember {
                target_key: [i as u8 + 1; 32],
                public_key: [i as u8 + 51; 32],
                commitment: [i as u8 + 101; 32],
            })
            .collect();
        let oversized_inputs: Vec<ClsagRingInput> = (0..39u8)
            .map(|i| ClsagRingInput {
                ring: synth_ring.clone(),
                key_image: [i.wrapping_add(1); 32],
                commitment_key_image: [i.wrapping_add(129); 32],
                clsag_signature: vec![0u8; 32 + 32 * MIN_RING_SIZE],
                pseudo_output_amount: input.output.amount,
            })
            .collect();
        let oversized_tx = Transaction::new_clsag(
            oversized_inputs,
            vec![TxOutput {
                amount: input.output.amount - fee,
                target_key: [9u8; 32],
                public_key: [10u8; 32],
                e_memo: Some(EncryptedMemo {
                    ciphertext: vec![0x44; ENCRYPTED_MEMO_SIZE],
                }),
                cluster_tags: ClusterTagVector::empty(),
                kem_ciphertext: Some(vec![0x55; ML_KEM_768_CIPHERTEXT_BYTES]),
            }],
            fee,
            state.height,
        );
        assert!(bincode::serialized_size(&oversized_tx).unwrap() > MAX_TRANSACTION_SIZE as u64);
        match ledger
            .check_transfer_for_block(&oversized_tx, state.height, state.tip_hash)
            .unwrap()
        {
            crate::ledger::TransferBlockCheck::Invalid(msg) => {
                assert!(
                    msg.contains("Transaction serialized size"),
                    "unexpected reason: {msg}"
                );
            }
            other => panic!("expected Invalid for oversized tx, got {other:?}"),
        }
        let sealed_oversized_tx = ledger
            .seal_block(template_block(&ledger, &wallet, vec![oversized_tx]))
            .unwrap();
        let err = ledger.add_block(&sealed_oversized_tx).unwrap_err();
        assert!(
            matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("Transaction 0: Transaction serialized size")),
            "got {err:?}"
        );

        // 3. Oversized block (> 10,485,746 B) composed of <= 100 KiB transactions is
        //    rejected in `validate_ordinary_header` BEFORE any candidate scan.
        let mut near_cap_tx = honest_tx.clone();
        // 36 ring-20 inputs: 33 + 36 * 2,680 + 1,253 = 97,766 B <= 102,400 B.
        let mut inputs_36 = near_cap_tx.inputs.clsag().to_vec();
        while inputs_36.len() < 36 {
            let idx = inputs_36.len() as u8;
            inputs_36.push(ClsagRingInput {
                ring: synth_ring.clone(),
                key_image: [idx.wrapping_add(11); 32],
                commitment_key_image: [idx.wrapping_add(141); 32],
                clsag_signature: vec![0u8; 32 + 32 * MIN_RING_SIZE],
                pseudo_output_amount: input.output.amount,
            });
        }
        near_cap_tx = Transaction::new_clsag(
            inputs_36,
            near_cap_tx.outputs.clone(),
            near_cap_tx.fee,
            near_cap_tx.created_at_height,
        );
        assert!(bincode::serialized_size(&near_cap_tx).unwrap() <= MAX_TRANSACTION_SIZE as u64);
        // 108 x 97,766 B > 10,485,746 B.
        let oversized_block = template_block(&ledger, &wallet, vec![near_cap_tx; 108]);
        assert!(bincode::serialized_size(&oversized_block).unwrap() > MAX_SYNC1_SINGLE_BLOCK_BYTES);
        let scans_before = STRICT_SCANS.with(|n| n.get());
        let err = ledger.add_block(&oversized_block).unwrap_err();
        assert!(
            matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("exceeds sync/1 single-block limit")),
            "got {err:?}"
        );
        assert_eq!(
            STRICT_SCANS.with(|n| n.get()),
            scans_before,
            "oversized block must be rejected before starting a V2 lottery candidate scan"
        );
        assert_eq!(ledger.get_chain_state().unwrap().tip_hash, state.tip_hash);

        // 4. Honest valid spend block still seals and commits cleanly.
        let honest_block = ledger
            .seal_block(template_block(&ledger, &wallet, vec![honest_tx]))
            .unwrap();
        ledger.add_block(&honest_block).unwrap();
        assert_eq!(ledger.get_chain_state().unwrap().height, state.height + 1);
    }
}
