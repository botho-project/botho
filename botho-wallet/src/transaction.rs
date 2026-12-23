//! Transaction Building and Signing
//!
//! Handles local transaction construction and signing for the thin wallet.
//! All signing happens locally - private keys never leave the wallet.

use anyhow::{anyhow, Result};
use bth_account_keys::{AccountKey, PublicAddress};
use bth_crypto_keys::RistrettoPrivate;
#[cfg(test)]
use bth_crypto_ring_signature::onetime_keys::recover_public_subaddress_spend_key;
use bth_transaction_clsag::{
    lottery_v2, ClsagRingInput, RingMember, Transaction, TxOutput, MIN_RING_SIZE,
};
use bth_transaction_types::{ClusterId, ClusterTagEntry, ClusterTagVector};
use bth_util_from_random::OsRng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::{
    fee_estimation::StoredTags,
    keys::WalletKeys,
    ring_builder::{canonical_rpc_history, select_rpc_decoys_from_history},
    rpc_pool::{output_derivation, BlockOutputs, LotteryContext, OutputDerivation, RpcPool},
};

// The real transaction format lives in `bth-transaction-clsag` (the same crate
// the node exposes as `botho::transaction`). Re-export the consensus fee floor
// so callers (e.g. `commands::send`) can enforce it without importing the crate
// directly.
pub use bth_transaction_clsag::MIN_TX_FEE;

/// Picocredits per BTH.
pub const PICOCREDITS_PER_BTH: u64 = 1_000_000_000_000;
/// Historical name retained for source compatibility.
pub const PICOCREDITS_PER_CAD: u64 = PICOCREDITS_PER_BTH;

/// Minimum transaction fee (legacy display constant).
///
/// The consensus-enforced floor is [`MIN_TX_FEE`] (100_000_000 picocredits);
/// transaction building must never submit a fee below it. This smaller value is
/// retained only for backward-compatible display code.
pub const MIN_FEE: u64 = 1_000_000; // 0.000001 CAD

/// Cluster-tag decay rate for output inheritance.
///
/// Matches the node's `DEFAULT_CLUSTER_DECAY_RATE` so outputs built by the CLI
/// wallet inherit ancestry identically to node-built transactions.
pub const DEFAULT_CLUSTER_DECAY_RATE: u32 = 50_000;

/// Dust threshold - minimum output amount in picocredits.
/// Outputs below this value are rejected to prevent unspendable UTXOs.
/// Set to 1 microcredit (0.000001 CAD = 1_000_000 picocredits).
/// Change outputs below this threshold are added to the transaction fee
/// instead.
pub const DUST_THRESHOLD: u64 = 1_000_000;

/// A UTXO owned by this wallet
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedUtxo {
    /// Transaction hash that created this output
    pub tx_hash: [u8; 32],
    /// Output index in the transaction
    pub output_index: u32,
    /// Separately retained crypto index. Legacy cache identifiers stay
    /// unchanged.
    #[serde(default)]
    pub crypto_output_index: Option<u32>,
    /// Older caches without this discriminator require a rescan for MAX
    /// records.
    #[serde(default)]
    pub coinbase: bool,
    /// Lottery payout discriminator. With no [`Self::lottery_context`] this
    /// is a legacy receipt: retained for accounting, never independently
    /// spendable (#1286, #1450).
    #[serde(default)]
    pub lottery: bool,
    /// V2 lottery payout derivation context (#1642). Present only on V2
    /// payouts; it makes the payout independently spendable under its own
    /// key `x_base + T`. `serde(default)` keeps older caches loadable, and an
    /// older cache's payouts stay legacy until a rescan.
    #[serde(default)]
    pub lottery_context: Option<LotteryContext>,
    /// Amount in picocredits
    pub amount: u64,
    /// Block height where created
    pub created_at: u64,
    /// One-time target key (stealth spend key) - needed for signing
    pub target_key: [u8; 32],
    /// Ephemeral public key (for DH derivation) - needed for key recovery
    pub public_key: [u8; 32],
    /// Subaddress index that owns this output
    pub subaddress_index: u64,
    /// Cluster tag attribution for progressive fee calculation.
    /// Tracks wealth cluster attribution from the sender's history.
    /// Optional for backwards compatibility with older wallet files.
    #[serde(default)]
    pub cluster_tags: Option<StoredTags>,
    /// Unified ML-KEM-768 ciphertext (1088 bytes) for hybrid outputs, or `None`
    /// for a classical/legacy output. Present on every 6.0.0 output; retained
    /// so this UTXO can later be spent via hybrid one-time-key recovery (issue
    /// #970). `serde(default)` keeps older wallet files loadable.
    #[serde(default)]
    pub kem_ciphertext: Option<Vec<u8>>,
}

impl OwnedUtxo {
    /// Create a UTXO identifier
    pub fn id(&self) -> UtxoId {
        UtxoId {
            tx_hash: self.tx_hash,
            output_index: self.output_index,
        }
    }

    /// A legacy (context-less) lottery receipt, which cannot be spent.
    pub fn is_legacy_lottery(&self) -> bool {
        self.lottery && self.lottery_context.is_none()
    }

    /// This UTXO's derivation, or `None` for inconsistent metadata.
    fn derivation(&self) -> Option<OutputDerivation> {
        output_derivation(
            self.output_index,
            self.coinbase,
            self.lottery,
            self.crypto_output_index,
            self.lottery_context.as_ref(),
        )
    }

    /// Get cluster tags for fee estimation, returning empty tags if not set.
    pub fn tags(&self) -> StoredTags {
        self.cluster_tags.clone().unwrap_or_default()
    }

    /// Reconstruct the minimal on-chain [`TxOutput`] needed to run the unified
    /// scan/recover crypto. Only `target_key`, `public_key`, and
    /// `kem_ciphertext` participate in ownership/one-time-key derivation.
    fn as_tx_output(&self) -> TxOutput {
        TxOutput {
            amount: self.amount,
            target_key: self.target_key,
            public_key: self.public_key,
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: self.kem_ciphertext.clone(),
        }
    }

    /// Recover the one-time private key needed to spend this output on the
    /// unified hybrid scan/spend path (issue #970).
    ///
    /// For a hybrid UTXO (KEM ciphertext present) this decapsulates with the
    /// wallet's derived ML-KEM secret and folds the shared secret into the
    /// classical stealth derivation; a classical/legacy UTXO uses the pure
    /// view-key path. Both dispatch through
    /// [`TxOutput::recover_spend_key_for`].
    ///
    /// A V2 lottery payout goes through
    /// [`lottery_v2::recover_with_context`]: the base key is recovered for the
    /// base target `P − T·G` at the context's base index, then `x_base + T` is
    /// returned only if it proves `x·G = P` for this UTXO's own target.
    pub fn recover_spend_key(&self, keys: &WalletKeys) -> Option<RistrettoPrivate> {
        let output = self.as_tx_output();
        match self.derivation()? {
            OutputDerivation::Direct { index } => {
                recover_base_key(&output, keys, self.subaddress_index, index)
            }
            OutputDerivation::LotteryV2 { context } => {
                lottery_v2::recover_with_context(&output, &context, |base, index| {
                    recover_base_key(base, keys, self.subaddress_index, index)
                })
                .ok()
            }
        }
    }
}

/// Recover the one-time private key of a directly derived output (unified
/// hybrid path, issue #970).
pub(crate) fn recover_base_key(
    output: &TxOutput,
    keys: &WalletKeys,
    subaddress_index: u64,
    crypto_index: u32,
) -> Option<RistrettoPrivate> {
    scan_accounts(keys).into_iter().find_map(|account| {
        #[cfg(feature = "pq")]
        let private = output.recover_spend_key_for(
            account,
            keys.kem_keypair(),
            subaddress_index,
            crypto_index,
        )?;
        #[cfg(not(feature = "pq"))]
        let private = {
            let _ = crypto_index;
            if output.kem_ciphertext.is_some() {
                return None;
            }
            output.recover_spend_key(account, subaddress_index)?
        };
        // A well-formed output also yields a scalar under an unrelated account.
        (bth_crypto_keys::RistrettoPublic::from(&private).to_bytes() == output.target_key)
            .then_some(private)
    })
}

#[cfg(feature = "pq")]
const SCAN_ACCOUNT_COUNT: usize = 2;
#[cfg(not(feature = "pq"))]
const SCAN_ACCOUNT_COUNT: usize = 1;

pub(crate) fn scan_accounts(keys: &WalletKeys) -> [&AccountKey; SCAN_ACCOUNT_COUNT] {
    [
        keys.account_key(),
        #[cfg(feature = "pq")]
        keys.legacy_pq_classical(),
    ]
}

struct ScanAccount<'a> {
    account: &'a AccountKey,
    spend_public_keys: std::collections::HashMap<[u8; 32], u64>,
}

impl ScanAccount<'_> {
    fn add_indices(&mut self, indices: impl IntoIterator<Item = u64>) {
        let view = bth_account_keys::ViewAccountKey::from(self.account);
        self.spend_public_keys.extend(
            indices
                .into_iter()
                .map(|index| (view.subaddress_spend_public(index).to_bytes(), index)),
        );
    }
}

/// The base target `P − T·G` a V2 payout with target `P` and cumulative tweak
/// `T` is scanned against. `None` for a malformed target or tweak, or an
/// identity base.
//
// The shared `lottery_v2::base_target` (#1667) is exactly the base output
// recovery checks; it also rejects an identity target, which the previous local
// copy let through to a scan that could never prove `x·G = P` for it.
fn lottery_base_target(target_key: &[u8; 32], context: &lottery_v2::Context) -> Option<[u8; 32]> {
    lottery_v2::base_target(target_key, context).ok()
}

/// UTXO identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UtxoId {
    pub tx_hash: [u8; 32],
    pub output_index: u32,
}

// NOTE (issue #970): the separate `PqOwnedUtxo` / `PqWalletScanner` /
// `scan_pq_outputs` path (which used the pre-#957 `pq_onetime_keys` scheme) has
// been retired. Under protocol 6.0.0 every output is hybrid, so a single
// `WalletScanner`/`OwnedUtxo` path handles classical and hybrid outputs alike,
// detecting hybrids via ML-KEM decapsulation folded into the classical stealth
// check (`TxOutput::belongs_to_account`). The old code is preserved in git
// history (pre-#970).

// NOTE: The wallet's own flat `botho-tx-v1` Transaction/TxInput/TxOutput types
// (with cryptographically-broken stealth outputs) have been replaced by the
// real CLSAG format from `bth-transaction-clsag`, imported at the top of this
// module. The legacy types are quarantined in `transaction_legacy.rs` per
// CLAUDE.md code-preservation. See issue #614.

/// Convert wallet-local [`StoredTags`] into the on-chain [`ClusterTagVector`]
/// carried by outputs. Cluster IDs and parts-per-million weights map 1:1.
fn stored_tags_to_cluster_vector(tags: &StoredTags) -> ClusterTagVector {
    let entries = tags
        .tags
        .iter()
        .map(|&(id, weight)| ClusterTagEntry {
            cluster_id: ClusterId(id),
            weight,
        })
        .collect();
    ClusterTagVector {
        entries,
        decay_state: None,
    }
}

/// Compute the merged, decayed cluster-tag vector inherited by all outputs of a
/// transaction that spends `selected`. Mirrors the node's
/// `Wallet::compute_inherited_tags` (amount-weighted merge at
/// [`DEFAULT_CLUSTER_DECAY_RATE`]).
pub(crate) fn inherited_cluster_tags(selected: &[OwnedUtxo]) -> ClusterTagVector {
    let inputs: Vec<(ClusterTagVector, u64)> = selected
        .iter()
        .map(|u| (stored_tags_to_cluster_vector(&u.tags()), u.amount))
        .collect();
    ClusterTagVector::merge_weighted(&inputs, DEFAULT_CLUSTER_DECAY_RATE)
}

/// Serialize a signed transaction to hex for submission via `tx_submit`.
///
/// Uses the same bincode encoding the node's `tx_submit` handler deserializes
/// into `botho::transaction::Transaction`.
pub fn to_tx_hex(tx: &Transaction) -> Result<String> {
    let bytes = bincode::serialize(tx).map_err(|e| anyhow!("Failed to serialize tx: {}", e))?;
    Ok(hex::encode(bytes))
}

/// Encode a pricing copy without revealing spend authorization or key images.
pub(crate) fn fee_quote_hex(draft: Transaction) -> Result<String> {
    to_tx_hex(&draft.into_fee_quote())
}

/// Result of building a transfer transaction.
///
/// Contains the transaction and metadata needed for cluster tag propagation.
#[derive(Debug, Clone)]
pub struct TransferResult {
    /// The signed transaction ready for submission.
    pub transaction: Transaction,
    /// The actual fee (may be higher than requested if dust was absorbed).
    pub actual_fee: u64,
    /// The change output's public key, if a change output was created.
    /// This is used to track pending cluster tags for the change output.
    pub change_output_public_key: Option<[u8; 32]>,
    /// UTXOs that were selected as inputs for this transaction.
    /// Needed for computing blended cluster tags for the change output.
    pub selected_inputs: Vec<OwnedUtxo>,
}

/// Transaction builder for creating and signing transactions
pub struct TransactionBuilder {
    keys: WalletKeys,
    utxos: Vec<OwnedUtxo>,
    sync_height: u64,
}

impl TransactionBuilder {
    /// Build, sign and price a transfer against the node's fee floor
    /// (#2001).
    ///
    /// A fee retry keeps the original ordered rings, recipient and change keys.
    /// If the fee needs another input, only that input needs a new ring.
    pub async fn build_priced_transfer(
        &self,
        rpc: &mut RpcPool,
        recipient: &PublicAddress,
        amount: u64,
        seed_fee: u64,
    ) -> Result<TransferResult> {
        let mut transfer = self
            .build_transfer_with_metadata(rpc, recipient, amount, seed_fee.max(MIN_TX_FEE))
            .await?;
        for pass in 0..crate::fee_estimation::MAX_FEE_PASSES {
            let quote = rpc.quote_transfer_fee(transfer.transaction.clone()).await?;
            let Some(next) = crate::fee_estimation::next_fee_pass(transfer.actual_fee, &quote)
            else {
                return Ok(transfer);
            };
            if pass + 1 < crate::fee_estimation::MAX_FEE_PASSES {
                transfer = self.reprice_transfer(rpc, transfer, next).await?;
            }
        }
        Err(anyhow!(
            "Could not settle a fee meeting the node's fee floor after {} passes",
            crate::fee_estimation::MAX_FEE_PASSES
        ))
    }

    /// Create a new transaction builder
    pub fn new(keys: WalletKeys, utxos: Vec<OwnedUtxo>, sync_height: u64) -> Self {
        Self {
            keys,
            utxos,
            sync_height,
        }
    }

    /// Total inventory, bounded to the range of this single-transfer API.
    pub fn balance(&self) -> u64 {
        u64::try_from(self.total_balance()).unwrap_or(u64::MAX)
    }

    /// Total inventory for wallet reporting, including amounts above a single
    /// output.
    pub fn total_balance(&self) -> u128 {
        self.utxos.iter().map(|u| u128::from(u.amount)).sum()
    }

    /// Build and sign a CLSAG transaction (fetches decoy ring members via RPC).
    ///
    /// If the change amount is below `DUST_THRESHOLD`, it is added to the fee
    /// instead of creating an unspendable output.
    ///
    /// Returns just the transaction for simple use cases. For cluster tag
    /// propagation, use `build_transfer_with_metadata` instead.
    pub async fn build_transfer(
        &self,
        rpc: &mut RpcPool,
        recipient: &PublicAddress,
        amount: u64,
        fee: u64,
    ) -> Result<Transaction> {
        let result = self
            .build_transfer_with_metadata(rpc, recipient, amount, fee)
            .await?;
        Ok(result.transaction)
    }

    /// Build and sign a CLSAG transaction with full metadata.
    ///
    /// This is the live send path. For each selected input it fetches an
    /// age-similar decoy ring over RPC (`chain_getOutputs`), assembles a
    /// ring-size-20 CLSAG ring with the real input at a randomized position,
    /// and produces a transaction that bincode-round-trips through
    /// `botho::transaction::Transaction`.
    ///
    /// Returns `TransferResult` containing:
    /// - The signed transaction
    /// - The actual fee (may be higher if dust was absorbed)
    /// - The change output's public key (for cluster tag tracking, issue #249)
    /// - The selected input UTXOs (for computing blended tags)
    pub async fn build_transfer_with_metadata(
        &self,
        rpc: &mut RpcPool,
        recipient: &PublicAddress,
        amount: u64,
        fee: u64,
    ) -> Result<TransferResult> {
        // Validate amount
        if amount == 0 {
            return Err(anyhow!("Amount must be greater than 0"));
        }

        // Validate amount is above dust threshold
        if amount < DUST_THRESHOLD {
            return Err(anyhow!(
                "Amount {} is below dust threshold of {} picocredits",
                amount,
                DUST_THRESHOLD
            ));
        }

        let total_needed = amount
            .checked_add(fee)
            .ok_or_else(|| anyhow!("Amount overflow"))?;

        // Select UTXOs
        let (selected, total_selected) = self.select_utxos(total_needed)?;

        // Exclude our own inputs from every ring's decoy pool.
        let exclude_keys: Vec<[u8; 32]> = selected.iter().map(|u| u.target_key).collect();

        let decoy_rings = self.fetch_decoys(rpc, &selected, &exclude_keys).await?;

        self.build_signed_transaction(
            recipient,
            amount,
            fee,
            selected,
            total_selected,
            decoy_rings,
        )
    }

    async fn fetch_decoys(
        &self,
        rpc: &mut RpcPool,
        selected: &[OwnedUtxo],
        exclude_keys: &[[u8; 32]],
    ) -> Result<Vec<Vec<RingMember>>> {
        if selected.iter().any(|utxo| {
            self.sync_height.saturating_sub(utxo.created_at)
                < crate::decoy_selection::MIN_DECOY_AGE_BLOCKS
        }) {
            return Err(anyhow!("Input is too new to spend privately"));
        }

        // The full history also rejects stale cached aliases whose old cache
        // predates the additive lottery discriminator. Fetch once for all rings.
        let history = rpc.get_outputs(0, self.sync_height).await?;
        let canonical = canonical_rpc_history(&history);
        let decoys_needed = MIN_RING_SIZE - 1;
        let mut decoy_rings = Vec::with_capacity(selected.len());
        for utxo in selected {
            if !canonical.iter().flat_map(|b| &b.outputs).any(|out| {
                out.tx_hash == hex::encode(utxo.tx_hash)
                    && out.output_index == utxo.output_index
                    && out.target_key == hex::encode(utxo.target_key)
            }) {
                return Err(anyhow!(
                    "Selected input is not canonical; rescan wallet history"
                ));
            }
            decoy_rings.push(select_rpc_decoys_from_history(
                &history,
                self.sync_height,
                self.sync_height.saturating_sub(utxo.created_at),
                exclude_keys,
                decoys_needed,
                &mut OsRng,
            )?);
        }

        Ok(decoy_rings)
    }

    async fn reprice_transfer(
        &self,
        rpc: &mut RpcPool,
        previous: TransferResult,
        fee: u64,
    ) -> Result<TransferResult> {
        let mut selected = previous.selected_inputs;
        let mut rings: Vec<_> = previous
            .transaction
            .inputs
            .0
            .into_iter()
            .map(|i| i.ring)
            .collect();
        let mut outputs = previous.transaction.outputs;
        let amount = outputs[0].amount;
        let needed = amount
            .checked_add(fee)
            .ok_or_else(|| anyhow!("Amount overflow"))?;
        let mut total = selected
            .iter()
            .try_fold(0u64, |sum, u| sum.checked_add(u.amount))
            .ok_or_else(|| anyhow!("Input sum overflow"))?;
        if total < needed {
            // A previously quoted decoy cannot become a real input in the same
            // transfer. Keep the initial rings intact and select from the rest.
            let used = rings.iter().flatten().map(|m| m.target_key).collect();
            let (additional, added_value) = self.select_utxos_excluding(needed - total, &used)?;
            let all_real = selected
                .iter()
                .chain(&additional)
                .map(|u| u.target_key)
                .collect::<Vec<_>>();
            let decoys = self.fetch_decoys(rpc, &additional, &all_real).await?;
            rings.extend(Self::assemble_rings(&additional, decoys)?);
            total = total
                .checked_add(added_value)
                .ok_or_else(|| anyhow!("Input sum overflow"))?;
            selected.extend(additional);
            // All outputs must inherit the tags of the expanded input set.
            let tags = inherited_cluster_tags(&selected);
            for output in &mut outputs {
                output.cluster_tags = tags.clone();
            }
        }
        self.finish_transfer(outputs, 1, fee, total - needed, selected, rings)
    }

    /// Assemble and CLSAG-sign the transaction from pre-fetched decoy rings.
    ///
    /// Split out from the RPC decoy fetch so the full crypto assembly can be
    /// exercised in tests with fixture UTXOs and ring members (the live path
    /// sources `decoy_rings` from [`Self::build_transfer_with_metadata`]).
    ///
    /// `decoy_rings[i]` supplies the decoys for `selected[i]`; each must hold
    /// at least `MIN_RING_SIZE - 1` members.
    pub fn build_signed_transaction(
        &self,
        recipient: &PublicAddress,
        amount: u64,
        fee: u64,
        selected: Vec<OwnedUtxo>,
        total_selected: u64,
        decoy_rings: Vec<Vec<RingMember>>,
    ) -> Result<TransferResult> {
        self.build_signed_payments(
            &[(recipient, amount)],
            fee,
            selected,
            total_selected,
            decoy_rings,
        )
    }

    /// Assemble the ordered recipient outputs and sign them together with any
    /// change.
    pub(crate) fn build_signed_payments(
        &self,
        payments: &[(impl std::borrow::Borrow<PublicAddress>, u64)],
        fee: u64,
        selected: Vec<OwnedUtxo>,
        total_selected: u64,
        decoy_rings: Vec<Vec<RingMember>>,
    ) -> Result<TransferResult> {
        anyhow::ensure!(!payments.is_empty(), "At least one payment is required");
        let rings = Self::assemble_rings(&selected, decoy_rings)?;
        let total_needed = payments
            .iter()
            .try_fold(fee, |total, (_, amount)| total.checked_add(*amount))
            .ok_or_else(|| anyhow!("Amount overflow"))?;
        let change = total_selected
            .checked_sub(total_needed)
            .ok_or_else(|| anyhow!("Insufficient funds"))?;

        let inherited_tags = inherited_cluster_tags(&selected);
        let mut outputs = Vec::with_capacity(payments.len() + 1);
        for (index, (recipient, amount)) in payments.iter().enumerate() {
            let output = TxOutput::new_hybrid_to_address(
                *amount,
                recipient.borrow(),
                index as u32,
                None,
                inherited_tags.clone(),
            )
            .map_err(|e| anyhow!("recipient address is not post-quantum: {}", e))?;
            outputs.push(output);
        }

        self.finish_transfer(outputs, payments.len(), fee, change, selected, rings)
    }

    fn assemble_rings(
        selected: &[OwnedUtxo],
        decoy_rings: Vec<Vec<RingMember>>,
    ) -> Result<Vec<Vec<RingMember>>> {
        if selected.iter().any(OwnedUtxo::is_legacy_lottery) {
            return Err(anyhow!(
                "Legacy lottery payouts cannot be spent independently yet"
            ));
        }
        let mut input_keys = HashSet::new();
        if selected
            .iter()
            .any(|utxo| !input_keys.insert(utxo.target_key))
        {
            return Err(anyhow!("Duplicate input target"));
        }
        if decoy_rings.len() != selected.len() {
            return Err(anyhow!(
                "internal error: {} decoy rings for {} inputs",
                decoy_rings.len(),
                selected.len()
            ));
        }

        selected
            .iter()
            .zip(decoy_rings)
            .map(|(utxo, decoys)| {
                if decoys.len() < MIN_RING_SIZE - 1 {
                    return Err(anyhow!(
                        "insufficient decoys for ring: need {}, have {}",
                        MIN_RING_SIZE - 1,
                        decoys.len()
                    ));
                }
                let mut ring: Vec<_> = decoys.into_iter().take(MIN_RING_SIZE - 1).collect();
                ring.push(RingMember::from_output(&utxo.as_tx_output()));
                ring.shuffle(&mut OsRng);
                Ok(ring)
            })
            .collect()
    }

    fn finish_transfer(
        &self,
        mut outputs: Vec<TxOutput>,
        recipient_count: usize,
        fee: u64,
        change: u64,
        selected: Vec<OwnedUtxo>,
        rings: Vec<Vec<RingMember>>,
    ) -> Result<TransferResult> {
        let (actual_fee, change_output_public_key) = if change >= DUST_THRESHOLD {
            if let Some(existing) = outputs.get_mut(recipient_count) {
                existing.amount = change;
            } else {
                let change_output = TxOutput::new_hybrid_to_address(
                    change,
                    &self.keys.public_address(),
                    recipient_count as u32,
                    None,
                    outputs[0].cluster_tags.clone(),
                )
                .map_err(|e| anyhow!("wallet address is not post-quantum: {}", e))?;
                outputs.push(change_output);
            }
            (fee, Some(outputs[recipient_count].public_key))
        } else {
            outputs.truncate(recipient_count);
            (fee + change, None)
        };

        // Preliminary tx (no inputs) yields the signing hash bound by all
        // outputs, the fee, and the height — the CLSAG message.
        let preliminary =
            Transaction::new_clsag(Vec::new(), outputs.clone(), actual_fee, self.sync_height);
        let signing_hash = preliminary.signing_hash();

        let mut rng = OsRng;
        let mut ring_inputs = Vec::with_capacity(selected.len());

        for (utxo, ring) in selected.iter().zip(rings) {
            // Recover the one-time private key for this UTXO on the unified
            // hybrid scan/spend path (issue #970).
            let onetime_private = utxo.recover_spend_key(&self.keys).ok_or_else(|| {
                anyhow!(
                    "Failed to recover spend key for UTXO {}",
                    hex::encode(&utxo.tx_hash[0..8])
                )
            })?;

            let real_index = ring
                .iter()
                .position(|m| m.target_key == utxo.target_key)
                .ok_or_else(|| anyhow!("internal error: real input missing from ring"))?;

            let ring_input = ClsagRingInput::new(
                ring,
                real_index,
                &onetime_private,
                utxo.amount,
                &signing_hash,
                &mut rng,
            )
            .map_err(|e| anyhow!("Failed to create ring signature: {}", e))?;

            ring_inputs.push(ring_input);
        }

        let tx = Transaction::new_clsag(ring_inputs, outputs, actual_fee, self.sync_height);

        Ok(TransferResult {
            transaction: tx,
            actual_fee,
            change_output_public_key,
            selected_inputs: selected,
        })
    }

    /// Select input UTXOs to cover `target` using a largest-first algorithm.
    ///
    /// Returns the selected UTXOs and their total value. Exposed for tests and
    /// callers that want to preview which inputs a transfer would spend.
    pub fn select_inputs(&self, target: u64) -> Result<(Vec<OwnedUtxo>, u64)> {
        self.select_utxos(target)
    }

    /// Select UTXOs using largest-first algorithm
    fn select_utxos(&self, target: u64) -> Result<(Vec<OwnedUtxo>, u64)> {
        self.select_utxos_excluding(target, &HashSet::new())
    }

    fn select_utxos_excluding(
        &self,
        target: u64,
        used: &HashSet<[u8; 32]>,
    ) -> Result<(Vec<OwnedUtxo>, u64)> {
        if self.utxos.is_empty() {
            return Err(anyhow!("No UTXOs available"));
        }

        // Keep legacy payout receipts in balances while selecting only
        // independently spendable inputs (ordinary outputs and V2 payouts).
        // If those cannot fund the payment, explain why.
        let has_legacy_payouts = self.utxos.iter().any(OwnedUtxo::is_legacy_lottery);
        let mut sorted: Vec<_> = self
            .utxos
            .iter()
            .filter(|utxo| !utxo.is_legacy_lottery() && !used.contains(&utxo.target_key))
            .cloned()
            .collect();
        sorted.sort_by_key(|utxo| utxo.created_at);
        let mut seen = std::collections::HashSet::new();
        sorted.retain(|utxo| seen.insert(utxo.target_key));
        sorted.sort_by(|a, b| b.amount.cmp(&a.amount));

        let mut selected = Vec::new();
        let mut total = 0u64;

        for utxo in sorted {
            if total >= target {
                break;
            }
            total = total
                .checked_add(utxo.amount)
                .ok_or_else(|| anyhow!("Selected inputs exceed the transfer amount range"))?;
            selected.push(utxo);
        }

        if total < target {
            if has_legacy_payouts {
                return Err(anyhow!(
                    "Legacy lottery payouts cannot be spent independently yet"
                ));
            }
            return Err(anyhow!(
                "Insufficient funds: have {} picocredits, need {}",
                total,
                target
            ));
        }

        Ok((selected, total))
    }
}

/// Wallet scanner for finding owned outputs on the unified hybrid scan path.
///
/// Under protocol 6.0.0 every output is hybrid: detection decapsulates the
/// output's ML-KEM ciphertext with the wallet's derived ML-KEM secret and folds
/// the shared secret into the classical stealth check. A KEM-less
/// (classical/legacy) output is detected by the pure view-key check on the same
/// path. This single scanner replaces the retired `PqWalletScanner` (issue
/// #970).
pub struct WalletScanner<'a> {
    accounts: [ScanAccount<'a>; SCAN_ACCOUNT_COUNT],
    #[cfg(feature = "pq")]
    kem_keypair: &'a bth_crypto_pq::MlKem768KeyPair,
}

impl<'a> WalletScanner<'a> {
    /// Scan default and change outputs, including addresses from the original
    /// PQ helper.
    pub fn new(keys: &'a WalletKeys) -> Self {
        let accounts = scan_accounts(keys).map(|account| {
            let mut entry = ScanAccount {
                account,
                spend_public_keys: Default::default(),
            };
            entry.add_indices([
                bth_account_keys::DEFAULT_SUBADDRESS_INDEX,
                bth_account_keys::CHANGE_SUBADDRESS_INDEX,
            ]);
            entry
        });
        Self {
            accounts,
            #[cfg(feature = "pq")]
            kem_keypair: keys.kem_keypair(),
        }
    }

    /// Additionally scan a custody account's inclusive range of issued customer
    /// addresses.
    pub fn with_customer_subaddresses(self, range: std::ops::RangeInclusive<u64>) -> Result<Self> {
        anyhow::ensure!(!range.is_empty(), "invalid customer subaddress range");
        self.with_indices(range)
    }

    pub(crate) fn with_indices(
        mut self,
        indices: impl Iterator<Item = u64> + Clone,
    ) -> Result<Self> {
        let count = indices
            .size_hint()
            .1
            .ok_or_else(|| anyhow!("invalid customer subaddress range"))?;
        for entry in &mut self.accounts {
            entry.spend_public_keys.try_reserve(count)?;
            entry.add_indices(indices.clone());
        }
        Ok(self)
    }

    /// Scan block outputs for UTXOs belonging to this wallet on the single
    /// hybrid path (issue #970): classical and hybrid outputs alike.
    pub fn scan_outputs(&self, block_outputs: &[BlockOutputs]) -> Vec<OwnedUtxo> {
        let mut owned = Vec::new();

        for block in block_outputs {
            for output in &block.outputs {
                let Some(derivation) = output.derivation() else {
                    tracing::warn!("Skipping output with inconsistent crypto-index metadata");
                    continue;
                };
                // Parse all required keys
                let target_key = match Self::parse_key(&output.target_key) {
                    Some(k) => k,
                    None => continue,
                };
                let public_key = match Self::parse_key(&output.public_key) {
                    Some(k) => k,
                    None => continue,
                };
                let tx_hash = match Self::parse_hash(&output.tx_hash) {
                    Some(h) => h,
                    None => continue,
                };

                // Parse amount (stored as LE bytes in hex)
                let amount = Self::parse_amount(&output.amount_commitment);

                // Decode the unified ML-KEM ciphertext (hex) when present. Its
                // presence marks a hybrid output; `None` is classical/legacy.
                let Ok(kem_ciphertext) = output
                    .kem_ciphertext
                    .as_deref()
                    .map(hex::decode)
                    .transpose()
                else {
                    continue;
                };

                // A V2 lottery payout `P = P_base + T·G` is checked against its
                // base target `P − T·G` at the base index `j`. Recovery later
                // proves `x·G = P`; a forged tweak or index finds no owner.
                let (scan_target, crypto_index, lottery_context) = match derivation {
                    OutputDerivation::Direct { index } => (target_key, index, None),
                    OutputDerivation::LotteryV2 { context } => {
                        let Some(base) = lottery_base_target(&target_key, &context) else {
                            continue;
                        };
                        (base, context.base_index, output.lottery_context.clone())
                    }
                };

                // Unified ownership check (hybrid decapsulation folded into the
                // classical stealth check, or pure classical when KEM-less).
                if let Some(subaddress_index) = self.check_ownership(
                    &scan_target,
                    &public_key,
                    kem_ciphertext.as_deref(),
                    crypto_index,
                ) {
                    // Convert cluster tags from RPC format to StoredTags
                    let cluster_tags = Self::parse_cluster_tags(&output.cluster_tags);

                    owned.push(OwnedUtxo {
                        tx_hash,
                        output_index: output.output_index,
                        crypto_output_index: output.crypto_output_index,
                        coinbase: output.coinbase,
                        lottery: output.lottery,
                        lottery_context,
                        amount,
                        created_at: block.height,
                        target_key,
                        public_key,
                        subaddress_index,
                        cluster_tags,
                        kem_ciphertext,
                    });
                }
            }
        }

        owned
    }

    /// Check whether an output belongs to this wallet on the unified path.
    ///
    /// When `kem_ciphertext` is present (hybrid, the 6.0.0 case) this runs the
    /// #957 hybrid detector — ML-KEM decapsulation combined with the classical
    /// DH stealth check followed by a lookup in the wallet’s spend-key table. A
    /// `None` ciphertext falls through to the classical view-key check on
    /// the same path. Returns `Some(subaddress_index)` on a match.
    pub(crate) fn check_ownership(
        &self,
        target_key: &[u8; 32],
        public_key: &[u8; 32],
        kem_ciphertext: Option<&[u8]>,
        output_index: u32,
    ) -> Option<u64> {
        // Reconstruct the minimal on-chain output and dispatch through the
        // canonical unified detector so the thin wallet and node share crypto.
        let output = TxOutput {
            amount: 0,
            target_key: *target_key,
            public_key: *public_key,
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: kem_ciphertext.map(|c| c.to_vec()),
        };

        if kem_ciphertext.is_some() {
            #[cfg(feature = "pq")]
            {
                let views = self
                    .accounts
                    .each_ref()
                    .map(|entry| entry.account.view_private_key());
                let candidates = output.hybrid_recipient_spend_public_for_views(
                    views,
                    self.kem_keypair,
                    output_index,
                )?;
                return self
                    .accounts
                    .iter()
                    .zip(candidates)
                    .find_map(|(entry, candidate)| {
                        entry.spend_public_keys.get(&candidate.to_bytes()).copied()
                    });
            }
            #[cfg(not(feature = "pq"))]
            {
                let _ = output_index;
                return None;
            }
        }
        self.accounts.iter().find_map(|entry| {
            let candidate =
                output.classical_recipient_spend_public(entry.account.view_private_key())?;
            entry.spend_public_keys.get(&candidate.to_bytes()).copied()
        })
    }

    /// Classical-only ownership check retained for the reference unit tests.
    #[cfg(test)]
    fn check_ownership_classical(
        &self,
        target_key: &[u8; 32],
        public_key: &[u8; 32],
    ) -> Option<u64> {
        let view_private = self.accounts[0].account.view_private_key();

        // Parse keys
        let public_key_point = bth_crypto_keys::RistrettoPublic::try_from(&public_key[..]).ok()?;
        let target_key_point = bth_crypto_keys::RistrettoPublic::try_from(&target_key[..]).ok()?;

        // Recover the spend public key that would correspond to this output
        let recovered_spend_key =
            recover_public_subaddress_spend_key(view_private, &target_key_point, &public_key_point);

        // Check against default subaddress (index 0)
        let default_subaddr = self.accounts[0].account.default_subaddress();
        let default_spend = default_subaddr.spend_public_key();
        if recovered_spend_key.to_bytes() == default_spend.to_bytes() {
            return Some(0);
        }

        // Check against the change subaddress, reporting its real subaddress
        // index (u64::MAX - 1), which is what `recover_spend_key` expects
        // (#1674).
        let change_subaddr = self.accounts[0].account.change_subaddress();
        let change_spend = change_subaddr.spend_public_key();
        if recovered_spend_key.to_bytes() == change_spend.to_bytes() {
            return Some(bth_account_keys::CHANGE_SUBADDRESS_INDEX);
        }

        None
    }

    /// Parse a 32-byte key from hex string
    fn parse_key(hex_str: &str) -> Option<[u8; 32]> {
        let bytes = hex::decode(hex_str).ok()?;
        if bytes.len() >= 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes[..32]);
            Some(key)
        } else {
            None
        }
    }

    /// Parse a 32-byte hash from hex string
    fn parse_hash(hex_str: &str) -> Option<[u8; 32]> {
        Self::parse_key(hex_str)
    }

    /// Parse amount from commitment hex (stored as LE bytes)
    fn parse_amount(hex_str: &str) -> u64 {
        if let Ok(bytes) = hex::decode(hex_str) {
            if bytes.len() >= 8 {
                u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]))
            } else {
                0
            }
        } else {
            0
        }
    }

    /// Parse cluster tags from RPC format to StoredTags.
    ///
    /// RPC returns cluster tags as an array of [cluster_id, weight] pairs.
    /// Returns Some(StoredTags) if any tags are present, None otherwise.
    fn parse_cluster_tags(rpc_tags: &[[u64; 2]]) -> Option<StoredTags> {
        if rpc_tags.is_empty() {
            return None;
        }

        // Convert [cluster_id, weight] pairs to (u64, u32) tuples
        let tags: Vec<(u64, u32)> = rpc_tags
            .iter()
            .map(|&[id, weight]| (id, weight as u32))
            .collect();

        Some(StoredTags { tags })
    }
}

/// Rebuild the wallet's current inventory. The native wallet file stores a
/// height but no output inventory, so a height alone cannot resume this scan.
pub async fn wallet_balance_snapshot(
    rpc: &mut RpcPool,
    keys: &WalletKeys,
) -> Result<(Vec<OwnedUtxo>, u64)> {
    wallet_balance_snapshot_in_range(
        rpc,
        keys,
        0..=bth_account_keys::DEFAULT_CUSTOMER_SUBADDRESS_MAX,
    )
    .await
}

/// Rebuild the unspent inventory over the configured customer range plus
/// default and change.
pub async fn wallet_balance_snapshot_in_range(
    rpc: &mut RpcPool,
    keys: &WalletKeys,
    range: std::ops::RangeInclusive<u64>,
) -> Result<(Vec<OwnedUtxo>, u64)> {
    use bth_crypto_ring_signature::KeyImage;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct ScanBlock {
        #[serde(flatten)]
        block: BlockOutputs,
        #[serde(rename = "spentKeyImages")]
        spent: Option<Vec<String>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Pending {
        pending_key_images: Vec<String>,
    }

    let tip = rpc.get_chain_info().await?;
    let scanner = WalletScanner::new(keys).with_customer_subaddresses(range)?;
    let mut owned = BTreeMap::new();
    let mut public_spends = true;
    let mut height = 0u64;
    loop {
        let end = height.saturating_add(99).min(tip.height);
        let blocks: Vec<ScanBlock> = rpc
            .call(
                "chain_getOutputs",
                json!({"start_height":height,"end_height":end,"includeSpendImages":true}),
            )
            .await?;
        anyhow::ensure!(
            !blocks.is_empty(),
            "Incomplete wallet scan at height {height}"
        );
        let mut last = height;
        for (index, page) in blocks.into_iter().enumerate() {
            last = page.block.height;
            anyhow::ensure!(
                height.checked_add(index as u64) == Some(last) && last <= end,
                "Non-contiguous wallet scan"
            );
            for output in scanner.scan_outputs(std::slice::from_ref(&page.block)) {
                if output.is_legacy_lottery() {
                    continue;
                }
                let private = output
                    .recover_spend_key(keys)
                    .ok_or_else(|| anyhow!("Owned output key recovery failed"))?;
                let image = *KeyImage::from(&private).as_bytes();
                anyhow::ensure!(
                    owned.insert(image, output).is_none(),
                    "Duplicate wallet output key image"
                );
            }
            if let Some(images) = page.spent {
                for image in images {
                    owned.remove(&<[u8; 32] as hex::FromHex>::from_hex(image)?);
                }
            } else {
                public_spends = false;
            }
        }
        if last == tip.height {
            break;
        }
        height = last + 1;
    }
    if public_spends {
        let pending: Pending = rpc
            .call("getMempoolInfo", json!({"includeSpendImages":true}))
            .await?;
        for image in pending.pending_key_images {
            owned.remove(&<[u8; 32] as hex::FromHex>::from_hex(image)?);
        }
    } else if !owned.is_empty() {
        let images: Vec<_> = owned.keys().copied().collect();
        let encoded: Vec<_> = images.iter().map(hex::encode).collect();
        for (image, spent) in images
            .iter()
            .zip(rpc.wallet_spend_status(&encoded, &tip).await?)
        {
            if spent {
                owned.remove(image);
            }
        }
    }
    let anchor: serde_json::Value = rpc
        .call("getBlockByHeight", json!({"height":tip.height}))
        .await?;
    anyhow::ensure!(
        anchor["hash"].as_str() == Some(tip.tip_hash.as_str()),
        "Wallet scan tip changed"
    );
    let mut outputs: Vec<_> = owned.into_values().collect();
    outputs.sort_by_key(|u| (u.created_at, u.tx_hash, u.output_index));
    Ok((outputs, tip.height))
}

/// Sync wallet UTXOs with the network
pub async fn sync_wallet(
    rpc: &mut RpcPool,
    keys: &WalletKeys,
    from_height: u64,
) -> Result<(Vec<OwnedUtxo>, u64)> {
    // Get current chain height
    let chain_info = rpc.get_chain_info().await?;
    let current_height = chain_info.height;

    if from_height >= current_height {
        return Ok((vec![], current_height));
    }

    let scanner = WalletScanner::new(keys)
        .with_customer_subaddresses(0..=bth_account_keys::DEFAULT_CUSTOMER_SUBADDRESS_MAX)?;
    let mut all_utxos = Vec::new();

    // Scan in batches of 100 blocks
    const BATCH_SIZE: u64 = 100;
    let mut height = from_height;

    while height < current_height {
        let end_height = (height + BATCH_SIZE).min(current_height);

        let outputs = rpc.get_outputs(height, end_height).await?;
        let owned = scanner.scan_outputs(&outputs);
        all_utxos.extend(owned);

        height = end_height;
    }

    Ok((all_utxos, current_height))
}

/// Apply pending change tags to discovered UTXOs.
///
/// When a change output is discovered during sync, this function looks up
/// its pending tags (stored during transaction creation) and applies them.
/// This ensures cluster attribution properly propagates through change outputs.
///
/// Returns true if any pending tags were applied (indicating the pending tags
/// structure should be saved).
pub fn apply_pending_change_tags(
    utxos: &mut [OwnedUtxo],
    pending_tags: &mut crate::fee_estimation::PendingChangeTags,
) -> bool {
    let mut applied_any = false;

    for utxo in utxos.iter_mut() {
        // Look up pending tags by output public key
        if let Some(tags) = pending_tags.find_and_remove(&utxo.public_key) {
            utxo.cluster_tags = Some(tags);
            applied_any = true;
        }
    }

    applied_any
}

/// Format the exact balance, keeping at least six decimal places.
pub fn format_amount(picocredits: u64) -> String {
    format_balance(u128::from(picocredits))
}

/// Format an aggregate wallet balance without narrowing it to an output amount.
pub fn format_balance(picocredits: u128) -> String {
    let unit = u128::from(PICOCREDITS_PER_BTH);
    let whole = picocredits / unit;
    let fraction = format!("{:012}", picocredits % unit);
    let digits = fraction.trim_end_matches('0').len().max(6);
    format!("{whole}.{} BTH", &fraction[..digits])
}

/// Parse a BTH amount string to picocredits
pub fn parse_amount(input: &str) -> Result<u64> {
    let input = input.trim();
    let number = input
        .strip_suffix("BTH")
        .or_else(|| input.strip_suffix("CAD"))
        .unwrap_or(input);
    bth_transaction_types::parse_bth_amount(number).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_crypto_keys::RistrettoPublic;
    use bth_crypto_ring_signature::Scalar;

    #[test]
    fn owner_recovers_only_assigned_addresses_plus_default_and_change() {
        use bth_account_keys::CHANGE_SUBADDRESS_INDEX;

        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let foreign = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let assigned = 1_000_007;
        let scanner = WalletScanner::new(&keys)
            .with_customer_subaddresses(assigned..=assigned)
            .unwrap();
        for (index, expected) in [
            (0, Some(0)),
            (CHANGE_SUBADDRESS_INDEX, Some(CHANGE_SUBADDRESS_INDEX)),
            (assigned, Some(assigned)),
            (7, None),
        ] {
            for account in scan_accounts(&keys) {
                let recipient = account.subaddress(index);
                let classical = TxOutput::new(20_000_000_000, &recipient);
                let check = |output: &TxOutput| {
                    let found = scanner.check_ownership(
                        &output.target_key,
                        &output.public_key,
                        output.kem_ciphertext.as_deref(),
                        3,
                    );
                    assert_eq!(found, expected);
                    if let Some(owned) = found {
                        assert!(recover_base_key(output, &foreign, owned, 3).is_none());
                        assert!(recover_base_key(output, &keys, owned.wrapping_add(1), 3).is_none());
                        let spend = recover_base_key(output, &keys, owned, 3).unwrap();
                        assert_eq!(RistrettoPublic::from(&spend).to_bytes(), output.target_key);
                    }
                };
                check(&classical);
                #[cfg(feature = "pq")]
                {
                    let hybrid = TxOutput::new_hybrid(
                        20_000_000_000,
                        &recipient,
                        keys.kem_keypair().public_key(),
                        3,
                        None,
                        ClusterTagVector::empty(),
                    );
                    check(&hybrid);
                    assert!(scanner
                        .check_ownership(
                            &hybrid.target_key,
                            &hybrid.public_key,
                            hybrid.kem_ciphertext.as_deref(),
                            4
                        )
                        .is_none());
                }
            }
        }
        let other = TxOutput::new(20_000_000_000, &foreign.account_key().subaddress(assigned));
        assert!(scanner
            .check_ownership(&other.target_key, &other.public_key, None, 0)
            .is_none());
    }

    #[test]
    fn test_format_amount() {
        assert_eq!(format_amount(1_000_000_000_000), "1.000000 BTH");
        assert_eq!(format_amount(500_000_000_000), "0.500000 BTH");
        assert_eq!(format_amount(1_000_000), "0.000001 BTH");
        assert_eq!(format_amount(1), "0.000000000001 BTH");
        assert_eq!(format_amount(u64::MAX), "18446744.073709551615 BTH");
    }

    #[test]
    fn test_parse_amount() {
        assert_eq!(parse_amount("1.0").unwrap(), 1_000_000_000_000);
        assert_eq!(parse_amount("0.5").unwrap(), 500_000_000_000);
        assert_eq!(parse_amount("1.0 BTH").unwrap(), PICOCREDITS_PER_BTH);
        assert_eq!(parse_amount("1.0 CAD").unwrap(), 1_000_000_000_000);
    }

    #[test]
    fn test_utxo_selection() {
        let keys = WalletKeys::from_mnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art"
        ).unwrap();

        let utxos = vec![
            OwnedUtxo {
                tx_hash: [1u8; 32],
                output_index: 0,
                crypto_output_index: None,
                coinbase: false,
                lottery: false,
                lottery_context: None,
                amount: 1_000_000_000_000, // 1 CAD
                created_at: 1,
                target_key: [0u8; 32],
                public_key: [0u8; 32],
                subaddress_index: 0,
                cluster_tags: None,
                kem_ciphertext: None,
            },
            OwnedUtxo {
                tx_hash: [2u8; 32],
                output_index: 0,
                crypto_output_index: None,
                coinbase: false,
                lottery: false,
                lottery_context: None,
                amount: 500_000_000_000, // 0.5 CAD
                created_at: 2,
                target_key: [0u8; 32],
                public_key: [0u8; 32],
                subaddress_index: 0,
                cluster_tags: None,
                kem_ciphertext: None,
            },
        ];

        let builder = TransactionBuilder::new(keys, utxos, 100);
        assert_eq!(builder.balance(), 1_500_000_000_000);
    }

    // ------------------------------------------------------------------
    // CLSAG transaction-building tests (issue #614).
    //
    // These drive the real crypto path: fixture UTXOs owned by a wallet plus
    // fixture decoy ring members are assembled into a signed CLSAG tx via
    // `build_signed_transaction` (the RPC decoy fetch is bypassed so the
    // assembly is deterministic and CI-runnable). Live-testnet send is
    // deferred to the operator.
    // ------------------------------------------------------------------

    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
    // A distinct 24-word phrase for the recipient wallet.
    const RECIPIENT_MNEMONIC: &str = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";

    /// Create a UTXO that `keys` genuinely owns, by generating a real stealth
    /// output to the wallet's default subaddress and capturing its keys.
    fn owned_fixture_utxo(keys: &WalletKeys, amount: u64, created_at: u64) -> OwnedUtxo {
        let out = TxOutput::new(amount, &keys.public_address());
        let utxo = OwnedUtxo {
            tx_hash: [9u8; 32],
            output_index: 0,
            crypto_output_index: None,
            coinbase: false,
            lottery: false,
            lottery_context: None,
            amount,
            created_at,
            target_key: out.target_key,
            public_key: out.public_key,
            subaddress_index: 0,
            cluster_tags: None,
            kem_ciphertext: None,
        };
        // Sanity: the wallet must be able to recover the spend key.
        assert!(
            utxo.recover_spend_key(keys).is_some(),
            "fixture UTXO must be spendable by the wallet"
        );
        utxo
    }

    #[test]
    fn aggregate_balance_and_selected_input_range_are_distinct() {
        let keys = WalletKeys::generate().unwrap();
        let outputs = vec![
            owned_fixture_utxo(&keys, u64::MAX - 1, 1),
            owned_fixture_utxo(&keys, 2, 2),
        ];
        let wallet = TransactionBuilder::new(keys, outputs, 100);
        assert_eq!(wallet.total_balance(), u128::from(u64::MAX) + 1);
        assert_eq!(
            format_balance(wallet.total_balance()),
            "18446744.073709551616 BTH"
        );
        assert_eq!(wallet.balance(), u64::MAX);
        assert!(wallet
            .select_inputs(u64::MAX)
            .unwrap_err()
            .to_string()
            .contains("exceed"));
    }

    /// Build a ring of `n` random-but-valid decoy members.
    fn fixture_decoys(n: usize) -> Vec<RingMember> {
        let decoy_keys = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        (0..n)
            .map(|i| {
                let out = TxOutput::new(1_000 + i as u64, &decoy_keys.public_address());
                RingMember::from_output(&out)
            })
            .collect()
    }

    #[test]
    fn duplicate_targets_never_count_as_independent_inputs() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let recipient = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let original = owned_fixture_utxo(&keys, 500_000_000_000, 1);
        let mut alias = original.clone();
        alias.created_at = 90;
        alias.amount = 1_000_000_000_000;
        alias.output_index = 1;
        let builder = TransactionBuilder::new(keys, vec![alias.clone(), original.clone()], 100);
        let (selected, total) = builder.select_inputs(1).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(total, original.amount);
        assert!(builder.select_inputs(original.amount + 1).is_err());
        assert!(builder
            .build_signed_transaction(
                &recipient.public_address(),
                1,
                1,
                vec![original.clone(), alias],
                1_500_000_000_000,
                vec![],
            )
            .unwrap_err()
            .to_string()
            .contains("Duplicate input target"));
        assert_eq!(builder.balance(), 1_500_000_000_000); // history retained
    }

    #[test]
    fn legacy_lottery_balance_is_retained_but_cannot_be_selected_or_signed() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let recipient = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let mut payout = owned_fixture_utxo(&keys, 1_000_000_000_000, 90);
        payout.lottery = true;
        let builder = TransactionBuilder::new(keys, vec![payout.clone()], 100);
        assert_eq!(builder.balance(), payout.amount);
        assert!(builder
            .select_inputs(1)
            .unwrap_err()
            .to_string()
            .contains("Legacy lottery payouts"));
        assert!(builder
            .build_signed_transaction(
                &recipient.public_address(),
                1,
                1,
                vec![payout.clone()],
                payout.amount,
                vec![]
            )
            .unwrap_err()
            .to_string()
            .contains("Legacy lottery payouts"));
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let ordinary = owned_fixture_utxo(&keys, 500_000_000_000, 90);
        let mixed = TransactionBuilder::new(keys, vec![payout.clone(), ordinary.clone()], 100);
        assert_eq!(mixed.balance(), payout.amount + ordinary.amount);
        let (selected, total) = mixed.select_inputs(1).unwrap();
        assert_eq!(total, ordinary.amount);
        assert!(selected.iter().all(|utxo| !utxo.lottery));
        // Older ordinary caches remain compatible when the additive flag is absent.
        let mut encoded = serde_json::to_value(&payout).unwrap();
        encoded.as_object_mut().unwrap().remove("lottery");
        assert!(
            !serde_json::from_value::<OwnedUtxo>(encoded)
                .unwrap()
                .lottery
        );
    }

    #[test]
    fn test_build_signed_transaction_roundtrips_and_verifies() {
        use bth_transaction_clsag::Transaction as ClsagTx;

        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let recipient_keys = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let recipient = recipient_keys.public_address();

        let input_amount = 5_000_000_000_000u64; // 5 CAD
        let send_amount = 1_000_000_000_000u64; // 1 CAD
        let fee = MIN_TX_FEE;

        let utxo = owned_fixture_utxo(&keys, input_amount, 50);
        let builder = TransactionBuilder::new(keys.clone(), vec![utxo.clone()], 1_000);

        let decoy_rings = vec![fixture_decoys(MIN_RING_SIZE - 1)];
        let result = builder
            .build_signed_transaction(
                &recipient,
                send_amount,
                fee,
                vec![utxo],
                input_amount,
                decoy_rings,
            )
            .expect("build should succeed");

        let tx = &result.transaction;
        // Ring size is exactly MIN_RING_SIZE (20).
        assert_eq!(tx.inputs.len(), 1);
        assert_eq!(tx.inputs.clsag()[0].ring.len(), MIN_RING_SIZE);

        // Structure and balance/signature verification pass.
        assert!(tx.is_valid_structure().is_ok(), "structure must be valid");
        assert!(
            tx.verify_ring_signatures().is_ok(),
            "CLSAG ring signatures must verify"
        );

        // Bincode round-trip through the node's transaction type.
        let hex = to_tx_hex(tx).expect("serialize");
        let bytes = hex::decode(&hex).expect("hex decode");
        let decoded: ClsagTx = bincode::deserialize(&bytes).expect("deserialize as node tx");
        assert!(
            decoded.verify_ring_signatures().is_ok(),
            "round-tripped tx must still verify"
        );
        assert_eq!(decoded.fee, tx.fee);
        assert_eq!(decoded.outputs.len(), tx.outputs.len());
    }

    #[tokio::test]
    async fn fee_retry_preserves_ordered_rings_and_payment_outputs() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let receiver = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let first = owned_fixture_utxo(&keys, 3_000_000_000_000, 50);
        let mut second = owned_fixture_utxo(&keys, 2_000_000_000_000, 51);
        second.tx_hash = [8; 32];
        let total = first.amount + second.amount;
        let amount = 1_000_000_000_000;
        let selected = vec![first, second];
        let builder = TransactionBuilder::new(keys, selected.clone(), 1_000);
        let mut transfer = builder
            .build_signed_transaction(
                &receiver.public_address(),
                amount,
                MIN_TX_FEE,
                selected,
                total,
                vec![
                    fixture_decoys(MIN_RING_SIZE - 1),
                    fixture_decoys(MIN_RING_SIZE - 1),
                ],
            )
            .unwrap();
        let ordered_rings = |tx: &Transaction| {
            tx.inputs
                .clsag()
                .iter()
                .map(|input| bincode::serialize(&input.ring).unwrap())
                .collect::<Vec<_>>()
        };
        let rings = ordered_rings(&transfer.transaction);
        let recipient = bincode::serialize(&transfer.transaction.outputs[0]).unwrap();
        let original_change = transfer.transaction.outputs[1].clone();
        let mut rpc = RpcPool::new(crate::discovery::NodeDiscovery::new());
        for fee in [
            MIN_TX_FEE + DUST_THRESHOLD,
            MIN_TX_FEE + 2 * DUST_THRESHOLD,
            total - amount - DUST_THRESHOLD + 1,
        ] {
            transfer = builder
                .reprice_transfer(&mut rpc, transfer, fee)
                .await
                .unwrap();
            assert!(transfer.transaction.verify_ring_signatures().is_ok());
            assert_eq!(ordered_rings(&transfer.transaction), rings);
            assert_eq!(
                bincode::serialize(&transfer.transaction.outputs[0]).unwrap(),
                recipient
            );
            let change = total - amount - fee;
            if change >= DUST_THRESHOLD {
                let mut expected = original_change.clone();
                expected.amount = change;
                assert_eq!(transfer.transaction.outputs.len(), 2);
                assert_eq!(
                    bincode::serialize(&transfer.transaction.outputs[1]).unwrap(),
                    bincode::serialize(&expected).unwrap()
                );
                assert_eq!(transfer.change_output_public_key, Some(expected.public_key));
                assert_eq!(transfer.actual_fee, fee);
            } else {
                assert_eq!(transfer.transaction.outputs.len(), 1);
                assert_eq!(transfer.change_output_public_key, None);
                assert_eq!(transfer.actual_fee, fee + change);
            }
        }
    }

    #[test]
    fn fee_retry_funds_additional_inputs_from_unused_targets() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let previous_input = owned_fixture_utxo(&keys, 9_000_000_000, 50);
        let previous_decoy = owned_fixture_utxo(&keys, 8_000_000_000, 51);
        let available = owned_fixture_utxo(&keys, 2_000_000_000, 52);
        let spent_or_quoted = HashSet::from([previous_input.target_key, previous_decoy.target_key]);
        let builder = TransactionBuilder::new(
            keys,
            vec![previous_input, previous_decoy, available.clone()],
            1_000,
        );
        let (additional, value) = builder
            .select_utxos_excluding(1_000_000_000, &spent_or_quoted)
            .unwrap();
        assert_eq!(value, available.amount);
        assert_eq!(additional.len(), 1);
        assert_eq!(additional[0].target_key, available.target_key);
        assert!(builder
            .select_utxos_excluding(available.amount + 1, &spent_or_quoted)
            .is_err());
    }

    #[test]
    fn fee_quote_withholds_authorization_for_every_input() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let receiver = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let first = owned_fixture_utxo(&keys, 3_000_000_000_000, 50);
        let mut second = owned_fixture_utxo(&keys, 2_000_000_000_000, 51);
        second.tx_hash = [8; 32];
        let inputs = vec![first, second];
        let balance = inputs.iter().map(|input| input.amount).sum();
        let builder = TransactionBuilder::new(keys, inputs.clone(), 1_000);
        let original = builder
            .build_signed_transaction(
                &receiver.public_address(),
                1_000_000_000_000,
                MIN_TX_FEE,
                inputs,
                balance,
                vec![
                    fixture_decoys(MIN_RING_SIZE - 1),
                    fixture_decoys(MIN_RING_SIZE - 1),
                ],
            )
            .unwrap()
            .transaction;
        let bytes = hex::decode(fee_quote_hex(original.clone()).unwrap()).unwrap();
        let mut pricing: Transaction = bincode::deserialize(&bytes).unwrap();
        assert!(pricing.check_consensus_structure().is_ok());
        assert!(pricing.verify_ring_signatures().is_err());
        assert_eq!(pricing.estimate_size(), original.estimate_size());
        assert_eq!(pricing.inputs.len(), 2);
        for (quote, signed) in pricing.inputs.0.iter_mut().zip(original.inputs.clsag()) {
            assert_eq!(quote.key_image, [0; 32]);
            assert_eq!(quote.commitment_key_image, [0; 32]);
            assert_eq!(quote.clsag_signature, vec![0; signed.clsag_signature.len()]);
            quote.key_image = signed.key_image;
            quote.commitment_key_image = signed.commitment_key_image;
            quote.clsag_signature.clone_from(&signed.clsag_signature);
        }
        // Every other field, including ring membership, fee and outputs, is identical.
        assert_eq!(to_tx_hex(&pricing).unwrap(), to_tx_hex(&original).unwrap());
        assert!(original.verify_ring_signatures().is_ok());
    }

    /// Protocol 10.0.0 (#1687): an honest spend of tagged coins keeps at least
    /// 95% of each cluster's weight per unit of value (the consensus
    /// retained-weight floor). Two tagged inputs of different amounts, with
    /// the wallet's decoys (other amounts, so each input is its ring's only
    /// spend candidate and the floor binds): no output falls below it.
    #[test]
    fn honest_spend_of_tagged_coins_passes_the_retained_weight_floor() {
        use bth_cluster_tax::{first_tag_retention_violation, SpendRing, TagPair};

        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let recipient = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let mut a = owned_fixture_utxo(&keys, 3_000_000_000_000, 50);
        a.cluster_tags = Some(StoredTags {
            tags: vec![(0xFEDC_BA98_7654_3210, 700_000), (7, 250_000)],
        });
        let mut b = owned_fixture_utxo(&keys, 2_000_000_000_000, 51);
        b.tx_hash = [8u8; 32];
        b.cluster_tags = Some(StoredTags {
            tags: vec![(7, 950_000)],
        });
        let total = a.amount + b.amount;
        let builder = TransactionBuilder::new(keys, vec![a.clone(), b.clone()], 1_000);
        let tx = builder
            .build_signed_transaction(
                &recipient.public_address(),
                1_000_000_000_000,
                MIN_TX_FEE,
                vec![a.clone(), b.clone()],
                total,
                vec![
                    fixture_decoys(MIN_RING_SIZE - 1),
                    fixture_decoys(MIN_RING_SIZE - 1),
                ],
            )
            .unwrap()
            .transaction;

        let owned = [a, b];
        let tags_of = |amount: u64| -> Vec<TagPair> {
            owned
                .iter()
                .find(|u| u.amount == amount)
                .map(|u| u.tags().tags)
                .unwrap_or_default()
        };
        let members: Vec<Vec<(u64, Vec<TagPair>)>> = tx
            .inputs
            .clsag()
            .iter()
            .map(|input| {
                // Decoy members carry no tags; the real member is the one
                // whose amount the pseudo-output commits to.
                let real = tags_of(input.pseudo_output_amount);
                let mut ring = vec![(input.pseudo_output_amount, real)];
                ring.extend((0..MIN_RING_SIZE as u64 - 1).map(|i| (1_000 + i, Vec::new())));
                ring
            })
            .collect();
        let views: Vec<Vec<(u64, &[TagPair])>> = members
            .iter()
            .map(|m| m.iter().map(|(v, t)| (*v, t.as_slice())).collect())
            .collect();
        let rings: Vec<SpendRing> = tx
            .inputs
            .clsag()
            .iter()
            .zip(&views)
            .map(|(input, members)| SpendRing {
                pseudo_amount: input.pseudo_output_amount,
                members,
            })
            .collect();
        let outputs: Vec<Vec<TagPair>> = tx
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
        let output_views: Vec<&[TagPair]> = outputs.iter().map(Vec::as_slice).collect();
        assert!(!outputs[0].is_empty());
        assert_eq!(
            first_tag_retention_violation(&rings, &output_views),
            None,
            "the stock wallet's 5% decay meets the 95% retained-weight floor"
        );
    }

    #[test]
    fn test_output_is_detectable_by_recipient() {
        // The exact bug class the curator found: outputs must be detectable by
        // the recipient's stealth-address scanner.
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let recipient_keys = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();
        let recipient = recipient_keys.public_address();

        let input_amount = 5_000_000_000_000u64;
        let send_amount = 1_000_000_000_000u64;

        let utxo = owned_fixture_utxo(&keys, input_amount, 50);
        let builder = TransactionBuilder::new(keys.clone(), vec![utxo.clone()], 1_000);
        let decoy_rings = vec![fixture_decoys(MIN_RING_SIZE - 1)];

        let result = builder
            .build_signed_transaction(
                &recipient,
                send_amount,
                MIN_TX_FEE,
                vec![utxo],
                input_amount,
                decoy_rings,
            )
            .expect("build should succeed");

        // The first output is the recipient output.
        let out = &result.transaction.outputs[0];
        assert_eq!(out.amount, send_amount);

        // Protocol 6.0.0: every value-transfer output is a hybrid post-quantum
        // stealth output, so detection requires BOTH the classical view key and
        // the ML-KEM secret key (belongs_to_hybrid), scanned at the output's
        // index within the transaction.
        #[cfg(feature = "pq")]
        {
            let recipient_account = recipient_keys.account_key();
            let recipient_pq = recipient_keys.pq_account_key();
            assert_eq!(
                out.belongs_to_hybrid(recipient_account, recipient_pq.pq_kem_keypair(), 0),
                Some(bth_account_keys::DEFAULT_SUBADDRESS_INDEX),
                "recipient must detect the hybrid output on their default subaddress"
            );

            // The recipient output carries a 1,088-byte ML-KEM ciphertext.
            assert_eq!(
                out.kem_ciphertext.as_ref().map(|c| c.len()),
                Some(bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES),
                "recipient output must carry a 1088-byte ML-KEM ciphertext"
            );

            // The *sender* must NOT detect the recipient's output as their own.
            let sender_account = keys.account_key();
            let sender_pq = keys.pq_account_key();
            assert_eq!(
                out.belongs_to_hybrid(sender_account, sender_pq.pq_kem_keypair(), 0),
                None,
                "sender must not own the recipient's output"
            );

            // The change output (if any) must be detectable by the sender at its
            // own output index and carry a ciphertext of its own.
            if let Some(change_key) = result.change_output_public_key {
                let (idx, change_out) = result
                    .transaction
                    .outputs
                    .iter()
                    .enumerate()
                    .find(|(_, o)| o.public_key == change_key)
                    .expect("change output present");
                assert_eq!(
                    change_out.kem_ciphertext.as_ref().map(|c| c.len()),
                    Some(bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES),
                    "change output must carry a 1088-byte ML-KEM ciphertext"
                );
                assert!(
                    change_out
                        .belongs_to_hybrid(sender_account, sender_pq.pq_kem_keypair(), idx as u32)
                        .is_some(),
                    "sender must detect their own change output under the hybrid scheme"
                );
            }
        }

        // Classical fallback (`--no-default-features`): outputs are classical
        // stealth outputs and remain detectable via the DH scanner.
        #[cfg(not(feature = "pq"))]
        {
            let recipient_scanner = WalletScanner::new(&recipient_keys);
            assert_eq!(
                recipient_scanner.check_ownership(
                    &out.target_key,
                    &out.public_key,
                    out.kem_ciphertext.as_deref(),
                    0,
                ),
                Some(0),
                "recipient must detect the output on their default subaddress"
            );

            let sender_scanner = WalletScanner::new(&keys);
            assert_eq!(
                sender_scanner.check_ownership(
                    &out.target_key,
                    &out.public_key,
                    out.kem_ciphertext.as_deref(),
                    0,
                ),
                None,
                "sender must not own the recipient's output"
            );

            if let Some(change_key) = result.change_output_public_key {
                let (idx, change_out) = result
                    .transaction
                    .outputs
                    .iter()
                    .enumerate()
                    .find(|(_, o)| o.public_key == change_key)
                    .expect("change output present");
                assert!(
                    sender_scanner
                        .check_ownership(
                            &change_out.target_key,
                            &change_out.public_key,
                            change_out.kem_ciphertext.as_deref(),
                            idx as u32,
                        )
                        .is_some(),
                    "sender must detect their own change output"
                );
            }
        }
    }

    #[tokio::test]
    async fn test_young_input_rejected_cleanly() {
        // A UTXO younger than MIN_DECOY_AGE_BLOCKS must produce a clean,
        // user-facing error (no panic) before any ring is built. We reach the
        // young-input guard via the fetch path without needing a live node by
        // constructing the decoy fetch directly.

        // real_age = 5 (< 10) — guard must fire before any RPC call, so passing
        // a placeholder RpcPool is never dereferenced. We assert the guard by
        // calling the (RPC-independent) prefix through a helper that mirrors the
        // build path: real_age computed from a fresh UTXO.
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let _utxo = owned_fixture_utxo(&keys, 5_000_000_000_000, 995); // height 1000 - 995 = age 5

        // The guard lives at the top of fetch_decoy_ring_members and returns
        // before touching `rpc`, but Rust still requires a &mut RpcPool. Build a
        // disconnected pool; the guard returns first.
        let mut rpc = RpcPool::new(crate::discovery::NodeDiscovery::new());
        let err = crate::ring_builder::fetch_decoy_ring_members(
            &mut rpc,
            5,
            1_000,
            &[],
            MIN_RING_SIZE - 1,
        )
        .await
        .expect_err("young input must error");
        let msg = err.to_string();
        assert!(
            msg.contains("too new") && msg.contains("confirmations"),
            "expected a clean young-input message, got: {msg}"
        );
    }

    // ------------------------------------------------------------------
    // Unified hybrid scan/spend path tests (issue #970).
    //
    // The single `WalletScanner`/`OwnedUtxo` path replaces the retired
    // `PqWalletScanner`/`PqOwnedUtxo`. These drive the receiving side of the
    // universal-ML-KEM rollout: a hybrid output (built by the send path of
    // sub-issue 4 via `new_hybrid_to_address`) is serialized exactly as
    // `chain_getOutputs` emits it, the scanner detects it by ML-KEM
    // decapsulation, and the discovered UTXO recovers a one-time spend key.
    // ------------------------------------------------------------------
    #[cfg(feature = "pq")]
    mod hybrid_scan_tests {
        use super::*;
        use crate::rpc_pool::TxOutput as RpcTxOutput;

        const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
        const RECIPIENT_MNEMONIC: &str = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";

        /// Serialize an on-chain [`TxOutput`] into the thin-wallet RPC DTO
        /// exactly as the node's `chain_getOutputs` handler does (issue #970):
        /// the unified `kemCiphertext` field carries the hex ciphertext, or is
        /// absent/`None` for a classical output.
        fn rpc_output_from_txoutput(out: &TxOutput, output_index: u32) -> RpcTxOutput {
            RpcTxOutput {
                tx_hash: hex::encode([9u8; 32]),
                output_index,
                crypto_output_index: None,
                coinbase: false,
                lottery: false,
                lottery_context: None,
                winner_outpoint: None,
                ledger_outpoint: None,
                target_key: hex::encode(out.target_key),
                public_key: hex::encode(out.public_key),
                amount_commitment: hex::encode(out.amount.to_le_bytes()),
                cluster_tags: vec![],
                kem_ciphertext: out.kem_ciphertext.as_ref().map(hex::encode),
            }
        }

        /// End-to-end acceptance heart: send (sub-issue-4 path) → scanner
        /// detects → spend (input hybrid-recovery). A hybrid output addressed
        /// to the wallet is found by decapsulation, and the recovered
        /// one-time private key satisfies `x·G == target_key`, i.e. the
        /// funds are spendable.
        #[test]
        fn hybrid_output_is_scanned_and_spendable() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let amount = 1_000_000_000_000u64;
            let output_index = 0u32;

            // Send path (sub-issue 4): build a hybrid output to our own address.
            let out = TxOutput::new_hybrid_to_address(
                amount,
                &keys.public_address(),
                output_index,
                None,
                ClusterTagVector::empty(),
            )
            .expect("address must publish an ML-KEM key");
            assert_eq!(
                out.kem_ciphertext.as_ref().map(|c| c.len()),
                Some(bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES),
                "hybrid output must carry a 1,088-byte ciphertext",
            );

            // Scanner detects it on the single unified path.
            let scanner = WalletScanner::new(&keys);
            let blocks = vec![BlockOutputs {
                height: 100,
                outputs: vec![rpc_output_from_txoutput(&out, output_index)],
            }];
            let owned = scanner.scan_outputs(&blocks);
            assert_eq!(owned.len(), 1, "scanner must detect the hybrid output");
            assert_eq!(owned[0].amount, amount);
            assert!(
                owned[0].kem_ciphertext.is_some(),
                "discovered UTXO must retain its KEM ciphertext for spending",
            );

            // Spend: input hybrid-recovery yields a one-time key with x·G == P.
            let onetime = owned[0]
                .recover_spend_key(&keys)
                .expect("wallet must recover the one-time spend key");
            assert_eq!(
                RistrettoPublic::from(&onetime).to_bytes(),
                out.target_key,
                "recovered one-time private key must map to the output target_key",
            );
        }

        /// Back-compat: a classical output (no KEM ciphertext) still scans on
        /// the same unified path.
        #[test]
        fn classical_none_ciphertext_still_scans() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let amount = 2_000_000_000_000u64;
            let out = TxOutput::new(amount, &keys.public_address());
            assert!(
                out.kem_ciphertext.is_none(),
                "classical output has no KEM ct"
            );

            let scanner = WalletScanner::new(&keys);
            let blocks = vec![BlockOutputs {
                height: 7,
                outputs: vec![rpc_output_from_txoutput(&out, 0)],
            }];
            let owned = scanner.scan_outputs(&blocks);
            assert_eq!(owned.len(), 1, "classical output must scan on unified path");
            assert!(owned[0].kem_ciphertext.is_none());
            assert!(
                owned[0].recover_spend_key(&keys).is_some(),
                "classical UTXO must remain spendable",
            );
        }

        /// Negative: a hybrid output addressed to a stranger is invisible — our
        /// ML-KEM decapsulation yields a different secret and the stealth check
        /// fails (mirrors the #957 clsag negative test).
        #[test]
        fn hybrid_output_for_stranger_not_detected() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let stranger = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC).unwrap();

            let out = TxOutput::new_hybrid_to_address(
                500_000_000_000,
                &stranger.public_address(),
                0,
                None,
                ClusterTagVector::empty(),
            )
            .expect("stranger address publishes an ML-KEM key");

            let scanner = WalletScanner::new(&keys);
            let blocks = vec![BlockOutputs {
                height: 100,
                outputs: vec![rpc_output_from_txoutput(&out, 0)],
            }];
            assert!(
                scanner.scan_outputs(&blocks).is_empty(),
                "a stranger's hybrid output must not be detected",
            );
        }
    }

    // ------------------------------------------------------------------
    // V2 lottery payouts (#1642): payouts derived with the real
    // `lottery_v2` rules and emitted in the frozen #1641 RPC row shape.
    // ------------------------------------------------------------------
    mod lottery_v2_payouts {
        use super::*;
        use crate::{
            lottery_fixtures::{derive_payout, legacy_row, ordinary_row, payout_row, Payout},
            ring_builder::{canonical_rpc_history, prepare_rpc_decoy_pool},
        };
        use bth_crypto_ring_signature::KeyImage;
        use bth_transaction_clsag::lottery_v2::{Context, Outpoint};
        use serde_json::json;

        const SOURCE_INDEX: u32 = 3;
        const SOURCE_HASH: [u8; 32] = [0x11; 32];
        const PAYING_BLOCK: [u8; 32] = [0x22; 32];
        const PAYOUT: u64 = 2_000_000_000_000;

        fn source(keys: &WalletKeys) -> TxOutput {
            TxOutput::new_hybrid_to_address(
                5_000_000_000_000,
                &keys.public_address(),
                SOURCE_INDEX,
                None,
                ClusterTagVector::empty(),
            )
            .unwrap()
        }

        fn first_payout(src: &TxOutput) -> Payout {
            derive_payout(
                src,
                Outpoint {
                    hash: SOURCE_HASH,
                    index: SOURCE_INDEX,
                },
                Context {
                    base_index: SOURCE_INDEX,
                    tweak: [0; 32],
                },
                800,
                0,
                PAYOUT,
            )
        }

        fn history(rows: Vec<(u64, serde_json::Value)>) -> Vec<BlockOutputs> {
            serde_json::from_value(json!(rows
                .into_iter()
                .map(|(height, row)| json!({"height": height, "outputs": [row]}))
                .collect::<Vec<_>>()))
            .unwrap()
        }

        fn fixture(keys: &WalletKeys) -> (TxOutput, Payout, Vec<BlockOutputs>) {
            let src = source(keys);
            let payout = first_payout(&src);
            let blocks = history(vec![
                (10, ordinary_row(&src, SOURCE_HASH, SOURCE_INDEX)),
                (800, payout_row(&payout, PAYING_BLOCK, 1)),
            ]);
            (src, payout, blocks)
        }

        fn scan(keys: &WalletKeys, blocks: &[BlockOutputs]) -> Vec<OwnedUtxo> {
            WalletScanner::new(keys).scan_outputs(blocks)
        }

        fn image(key: &RistrettoPrivate) -> [u8; 32] {
            *KeyImage::from(key).as_bytes()
        }

        #[test]
        fn v2_payout_is_discovered_through_its_base_target() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let (src, payout, blocks) = fixture(&keys);
            assert_ne!(payout.output.target_key, src.target_key);
            let owned = scan(&keys, &blocks);
            assert_eq!(owned.len(), 2, "source and payout are both owned");
            let found = owned.iter().find(|u| u.lottery).unwrap();
            assert_eq!(found.target_key, payout.output.target_key);
            assert_eq!(found.output_index, 1);
            assert_eq!(found.tx_hash, PAYING_BLOCK);
            assert_eq!(found.crypto_output_index, Some(SOURCE_INDEX));
            assert_eq!(found.amount, PAYOUT);
            assert!(!found.is_legacy_lottery());
            let context = found.lottery_context.as_ref().unwrap();
            assert_eq!(context.base_index, SOURCE_INDEX);
            assert_eq!(context.tweak, hex::encode(payout.context.tweak));
            assert_eq!((context.ordinal, context.height), (0, 800));
            assert_eq!(found.tags().tags, vec![(7, 1_000_000)]);
            // The context survives a wallet-cache round trip.
            let cached: OwnedUtxo =
                serde_json::from_value(serde_json::to_value(found).unwrap()).unwrap();
            assert_eq!(cached.lottery_context, found.lottery_context);
        }

        #[test]
        fn v2_payout_key_proves_its_target_with_a_distinct_key_image() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let (src, payout, blocks) = fixture(&keys);
            let owned = scan(&keys, &blocks);
            let source_utxo = owned.iter().find(|u| !u.lottery).unwrap();
            let payout_utxo = owned.iter().find(|u| u.lottery).unwrap();
            let source_key = source_utxo.recover_spend_key(&keys).unwrap();
            let payout_key = payout_utxo.recover_spend_key(&keys).unwrap();
            assert_eq!(
                RistrettoPublic::from(&source_key).to_bytes(),
                src.target_key
            );
            assert_eq!(
                RistrettoPublic::from(&payout_key).to_bytes(),
                payout.output.target_key,
                "x·G = P for the payout's own target"
            );
            assert_ne!(image(&payout_key), image(&source_key));
            // The recovered key is exactly x_base + T.
            let base: &Scalar = source_key.as_ref();
            let tweak = Scalar::from_canonical_bytes(payout.context.tweak).unwrap();
            let payout_secret: &Scalar = payout_key.as_ref();
            assert_eq!(*payout_secret, base + tweak);
        }

        #[test]
        fn v2_payout_spend_verifies_and_source_stays_spendable() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let recipient = WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC)
                .unwrap()
                .public_address();
            let (_, payout, blocks) = fixture(&keys);
            let owned = scan(&keys, &blocks);
            // V2 rows are canonical inputs but never decoys.
            let canonical = canonical_rpc_history(&blocks);
            assert_eq!(canonical.iter().map(|b| b.outputs.len()).sum::<usize>(), 2);
            assert!(prepare_rpc_decoy_pool(&blocks, &[])
                .iter()
                .all(|m| m.target_key != payout.output.target_key));

            let builder = TransactionBuilder::new(keys.clone(), owned.clone(), 1_000);
            let (selected, _) = builder.select_inputs(5_000_000_000_001).unwrap();
            assert_eq!(selected.len(), 2, "selection may use the V2 payout");

            let mut images = Vec::new();
            for utxo in owned {
                let expected = image(&utxo.recover_spend_key(&keys).unwrap());
                let tx = builder
                    .build_signed_transaction(
                        &recipient,
                        PICOCREDITS_PER_CAD,
                        MIN_TX_FEE,
                        vec![utxo.clone()],
                        utxo.amount,
                        vec![fixture_decoys(MIN_RING_SIZE - 1)],
                    )
                    .expect("spend builds")
                    .transaction;
                assert!(tx.is_valid_structure().is_ok());
                assert!(tx.verify_ring_signatures().is_ok(), "CLSAG verifies");
                assert_eq!(tx.key_images(), vec![expected]);
                images.push(expected);
            }
            assert_ne!(images[0], images[1], "source and payout spend separately");
        }

        #[test]
        fn forged_context_yields_no_ownership() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let (src, payout, _) = fixture(&keys);
            let honest = payout_row(&payout, PAYING_BLOCK, 1);
            let forged_tweak = Scalar::from(5u64).to_bytes();
            let mut tweak = honest.clone();
            tweak["lotteryContext"]["tweak"] = json!(hex::encode(forged_tweak));
            let mut forgeries = vec![tweak];
            #[cfg(feature = "pq")]
            {
                // The hybrid derivation binds the index; classical does not.
                let mut index = honest.clone();
                index["lotteryContext"]["baseIndex"] = json!(SOURCE_INDEX + 1);
                index["cryptoOutputIndex"] = json!(SOURCE_INDEX + 1);
                forgeries.push(index);
            }
            for forged in forgeries {
                let owned = scan(&keys, &history(vec![(800, forged.clone())]));
                assert!(owned.is_empty(), "forged context discovered: {forged}");
            }
            // A cached UTXO with a forged context never yields a key.
            let blocks = history(vec![(800, honest)]);
            let mut utxo = scan(&keys, &blocks).pop().unwrap();
            utxo.lottery_context.as_mut().unwrap().tweak = hex::encode(forged_tweak);
            assert!(utxo.recover_spend_key(&keys).is_none());
            // Nor does the honest context applied to another target.
            let mut moved = scan(&keys, &blocks).pop().unwrap();
            moved.target_key = src.target_key;
            assert!(moved.recover_spend_key(&keys).is_none());
            // Malformed or inconsistent contexts are skipped, not reinterpreted.
            for (field, value) in [
                ("version", json!(1)),
                (
                    "tweak",
                    json!(hex::encode(payout.context.tweak).to_uppercase()),
                ),
                ("tweak", json!(hex::encode([0u8; 32]))),
                ("tweak", json!("ff".repeat(32))),
            ] {
                let mut row = payout_row(&payout, PAYING_BLOCK, 1);
                row["lotteryContext"][field] = value;
                assert!(scan(&keys, &history(vec![(800, row)])).is_empty());
            }
            let mut mismatched = payout_row(&payout, PAYING_BLOCK, 1);
            mismatched["cryptoOutputIndex"] = json!(1);
            assert!(scan(&keys, &history(vec![(800, mismatched)])).is_empty());
            let mut unflagged = payout_row(&payout, PAYING_BLOCK, 1);
            unflagged["lottery"] = json!(false);
            assert!(scan(&keys, &history(vec![(800, unflagged)])).is_empty());
        }

        #[test]
        fn legacy_context_less_payout_stays_excluded() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let src = source(&keys);
            let blocks = history(vec![
                (10, ordinary_row(&src, SOURCE_HASH, SOURCE_INDEX)),
                // Synthetic owned alias: a real hybrid V1 payout omits its
                // recovery index, so reuse the source index to make it owned.
                (800, legacy_row(&src, PAYING_BLOCK, SOURCE_INDEX, PAYOUT)),
            ]);
            let owned = scan(&keys, &blocks);
            let legacy = owned.iter().find(|u| u.lottery).unwrap();
            assert!(legacy.is_legacy_lottery() && legacy.lottery_context.is_none());
            // Not canonical: the source keeps the target.
            let canonical = canonical_rpc_history(&blocks);
            assert_eq!(canonical.iter().map(|b| b.outputs.len()).sum::<usize>(), 1);
            let builder = TransactionBuilder::new(keys, owned.clone(), 1_000);
            assert_eq!(builder.balance(), 5_000_000_000_000 + PAYOUT);
            let (selected, _) = builder.select_inputs(1).unwrap();
            assert!(selected.iter().all(|u| !u.lottery));
            assert!(builder
                .build_signed_transaction(
                    &WalletKeys::from_mnemonic(RECIPIENT_MNEMONIC)
                        .unwrap()
                        .public_address(),
                    1,
                    1,
                    vec![legacy.clone()],
                    PAYOUT,
                    vec![],
                )
                .unwrap_err()
                .to_string()
                .contains("Legacy lottery payouts"));
        }

        #[test]
        fn nested_payout_of_a_payout_is_discovered_and_recovered() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let (_, first, mut blocks) = fixture(&keys);
            let nested = derive_payout(
                &first.output,
                Outpoint {
                    hash: PAYING_BLOCK,
                    index: 1,
                },
                first.context.clone(),
                1_700,
                1,
                PAYOUT / 2,
            );
            assert_eq!(nested.context.base_index, SOURCE_INDEX);
            blocks.extend(history(vec![(1_700, payout_row(&nested, [0x33; 32], 2))]));
            let owned = scan(&keys, &blocks);
            assert_eq!(owned.len(), 3);
            let images: std::collections::HashSet<_> = owned
                .iter()
                .map(|u| {
                    let key = u.recover_spend_key(&keys).unwrap();
                    assert_eq!(RistrettoPublic::from(&key).to_bytes(), u.target_key);
                    image(&key)
                })
                .collect();
            assert_eq!(images.len(), 3, "every lineage member has its own image");
        }
    }

    /// The shared V2 payout wallet vector (#1667 part 2), committed once in
    /// `transaction/clsag/tests/fixtures/lottery-v2-wallet.json` and run by
    /// every payout consumer. This wallet keeps its own (stricter,
    /// lowercase-only) hex syntax for `lotteryContext.tweak`; the semantic
    /// rules and the base target are the shared `lottery_v2` helpers. Its
    /// recovery is `lottery_v2::recover_with_context` itself.
    mod shared_wallet_vector {
        use super::super::*;
        use crate::rpc_pool::LotteryContext;
        use serde_json::Value;

        const SHARED: &str =
            include_str!("../../transaction/clsag/tests/fixtures/lottery-v2-wallet.json");

        fn shared() -> Value {
            serde_json::from_str(SHARED).unwrap()
        }

        fn h32(s: &str) -> [u8; 32] {
            hex::decode(s).unwrap().try_into().unwrap()
        }

        /// The wallet's parse returns `None` for every rejection class; the
        /// shared vector's verdict (or its strict-hex override) says which
        /// rows must parse.
        #[test]
        fn contexts_match_the_shared_verdicts() {
            for case in shared()["contexts"].as_array().unwrap() {
                let expect = case
                    .get("expectStrictHex")
                    .unwrap_or(&case["expect"])
                    .as_str()
                    .unwrap();
                let wire: LotteryContext = serde_json::from_value(case["wire"].clone()).unwrap();
                let parsed = wire.derivation();
                assert_eq!(parsed.is_some(), expect == "ok", "{}", case["name"]);
                if let Some(context) = parsed {
                    assert_eq!(context.base_index, wire.base_index);
                    assert_eq!(hex::encode(context.tweak), wire.tweak.to_lowercase());
                }
            }
        }

        #[test]
        fn base_targets_match_the_shared_vector() {
            for case in shared()["baseTargets"].as_array().unwrap() {
                let context = lottery_v2::Context {
                    base_index: case["baseIndex"].as_u64().unwrap() as u32,
                    tweak: h32(case["tweak"].as_str().unwrap()),
                };
                let target = h32(case["targetKey"].as_str().unwrap());
                let expect = case["expect"].as_str().unwrap();
                assert_eq!(
                    lottery_base_target(&target, &context).map(hex::encode),
                    (expect.len() == 64).then(|| expect.to_string()),
                    "{}",
                    case["name"]
                );
            }
        }
    }
}
