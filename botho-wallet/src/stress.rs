//! Offline automation adapter. Networking, identity checks and input
//! reservations belong to the controller; this module has no RPC or broadcast
//! operation. Requests and responses contain wallet-linked data and must stay
//! protected.
use crate::{
    decoy_selection::MIN_DECOY_AGE_BLOCKS,
    fee_estimation::{FeeEstimator, SpendInputEstimate, SpendRingMember, StoredTags},
    keys::WalletKeys,
    ring_builder::{canonical_rpc_history, select_rpc_decoys_from_history},
    rpc_pool::BlockOutputs,
    transaction::{
        inherited_cluster_tags, OwnedUtxo, TransactionBuilder, WalletScanner, DUST_THRESHOLD,
        MIN_TX_FEE,
    },
};
use anyhow::{anyhow, ensure, Context, Result};
use bth_address_codec::{decode_address, Network};
use bth_crypto_ring_signature::KeyImage;
use bth_transaction_clsag::{Transaction, MIN_RING_SIZE};
use bth_util_from_random::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use zeroize::Zeroizing;

// A full three-day testnet history can exceed 32 MiB. Keep the offline
// adapter bounded while allowing the controller's independently capped run.
pub const MAX_REQUEST: u64 = 128 * 1024 * 1024;
pub const MAX_TX: usize = 256 * 1024;
/// Program bound on one signed fee: 1 BTH (#2001).
///
/// Since protocol 10.0.0 a class exit is priced from block 1 (#1685), as is
/// the import floor read from the inputs (#1687). Both are charged on the
/// whole value a spend moves (change included), so the floor scales with the
/// coins spent: a few tenths of a percent of a large prefund input, times the
/// fee tier. This is only a fat-finger bound; the controller's plan limit
/// `max_single_signed_fee_picocredits` (ceiling in
/// `scripts/stress/bounds.py`) is the operative budget.
pub const MAX_FEE: u64 = 1_000_000_000_000;

fn default_fee_multiplier() -> u64 {
    1
}

fn deserialize_fee_multiplier<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<u64, D::Error> {
    let multiplier = u64::deserialize(deserializer)?;
    if matches!(multiplier, 1 | 2 | 4) {
        Ok(multiplier)
    } else {
        Err(serde::de::Error::custom(
            "fee_multiplier must be 1, 2, or 4",
        ))
    }
}

/// `(baseline, fee)`: the baseline is the local size/cluster `estimate`, the
/// controller-supplied node quote `min_fee` (the `resignFee` RPC
/// `estimateFee` returned for a draft of this spend, #2001) and
/// [`MIN_TX_FEE`], whichever is largest; the fee is the baseline times the
/// tier multiplier.
fn bounded_fee(estimate: u64, min_fee: u64, multiplier: u64) -> Result<(u64, u64)> {
    ensure!(
        matches!(multiplier, 1 | 2 | 4),
        "fee_multiplier must be 1, 2, or 4"
    );
    let baseline = estimate.max(min_fee).max(MIN_TX_FEE);
    let fee = baseline
        .checked_mul(multiplier)
        .context("fee multiplication overflow")?;
    ensure!(fee <= MAX_FEE, "estimated fee exceeds program bound");
    Ok((baseline, fee))
}

fn read_bounded_input(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut input = Vec::new();
    reader.take(limit + 1).read_to_end(&mut input)?;
    ensure!(input.len() as u64 <= limit, "request exceeds byte limit");
    Ok(input)
}

/// Read one offline request without consuming an unbounded input stream.
pub fn read_request(reader: impl Read) -> Result<Request> {
    Ok(serde_json::from_slice(&read_bounded_input(
        reader,
        MAX_REQUEST,
    )?)?)
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Generate {
        wallet: String,
    },
    Scan {
        wallet: String,
        blocks: Vec<BlockOutputs>,
    },
    RestoreCheck {
        wallet: String,
        blocks: Vec<BlockOutputs>,
        expected_address: String,
    },
    Prepare {
        wallet: String,
        blocks: Vec<BlockOutputs>,
        height: u64,
        selected: Vec<String>,
        spent: Vec<Spent>,
        reserved: Vec<String>,
        recipient: String,
        allowed_recipients: Vec<String>,
        amount: u64,
        base_rate: u64,
        #[serde(
            default = "default_fee_multiplier",
            deserialize_with = "deserialize_fee_multiplier"
        )]
        fee_multiplier: u64,
        /// The node's quoted fee for a draft of this spend (RPC `estimateFee`
        /// `resignFee`, #2001); the baseline is at least this. The controller
        /// signs, quotes the draft, and re-signs with it until the fee
        /// settles. Absent (0) on the first pass.
        #[serde(default)]
        min_fee: u64,
        artifact: String,
    },
    Inspect {
        artifact: String,
    },
    /// Prefund only (#1937): one transaction paying up to
    /// [`MAX_GRANT_OUTPUTS`] allowlisted grants plus change. Campaign
    /// transfers keep using `Prepare`, which this does not touch.
    PrepareGrants {
        wallet: String,
        blocks: Vec<BlockOutputs>,
        height: u64,
        selected: Vec<String>,
        spent: Vec<Spent>,
        reserved: Vec<String>,
        outputs: Vec<GrantOutput>,
        allowed_recipients: Vec<String>,
        base_rate: u64,
        /// As for `Prepare` (#2001).
        #[serde(default)]
        min_fee: u64,
        artifact: String,
    },
    /// `Inspect` for a `PrepareGrants` artifact: up to `MAX_OUTPUTS` outputs.
    InspectGrants {
        artifact: String,
    },
}

/// Most grant outputs in one prefund transaction: consensus `MAX_OUTPUTS`
/// (16) less one change output (#1937).
pub const MAX_GRANT_OUTPUTS: usize = bth_transaction_types::MAX_OUTPUTS as usize - 1;

/// One grant output of a `PrepareGrants` request, in output-index order.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantOutput {
    pub recipient: String,
    pub amount: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spent {
    pub key_image: String,
    pub spent: bool,
    pub pending: bool,
    pub spent_height: Option<u64>,
}

#[derive(Serialize)]
pub struct Scanned {
    pub id: String,
    pub key_image: String,
    pub utxo: OwnedUtxo,
}

pub fn read_keys(path: &Path) -> Result<WalletKeys> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.permissions().mode() & 0o077 == 0
            && meta.uid() == unsafe { libc::geteuid() },
        "wallet must be an owner-only regular file"
    );
    let mut phrase = Zeroizing::new(String::new());
    file.take(4096).read_to_string(&mut phrase)?;
    WalletKeys::from_mnemonic(phrase.trim()).map_err(|_| anyhow!("invalid protected wallet phrase"))
}

/// Publish a new protected file, never replace an existing artifact. A crash
/// leaves an explicitly incomplete .partial file, never a seemingly ready file.
pub fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing artifact directory")?;
    let meta = fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir()
            && meta.permissions().mode() & 0o077 == 0
            && meta.uid() == unsafe { libc::geteuid() },
        "artifact directory must be owner-only"
    );
    let partial = path.with_extension("partial");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::hard_link(&partial, path)?;
    File::open(parent)?.sync_all()?;
    fs::remove_file(partial)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    // Count the outputs handed to real ownership crypto, not elapsed time.
    static OWNERSHIP_OUTPUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn validate_history(blocks: &[BlockOutputs]) -> Result<()> {
    let mut heights = HashSet::new();
    let mut ids = HashSet::new();
    for block in blocks {
        ensure!(heights.insert(block.height), "duplicate block height");
        for output in &block.outputs {
            ensure!(
                ids.insert((&output.tx_hash, output.output_index)),
                "duplicate output id"
            );
            for key in [&output.tx_hash, &output.target_key, &output.public_key] {
                ensure!(hex::decode(key)?.len() == 32, "invalid output key length");
            }
            ensure!(
                hex::decode(&output.amount_commitment)?.len() == 8,
                "invalid amount"
            );
            if let Some(kem) = &output.kem_ciphertext {
                ensure!(hex::decode(kem)?.len() == 1088, "invalid KEM ciphertext");
            }
            // A present lottery context must be a well-formed V2 payout row.
            // An absent one on a lottery row is a legacy receipt (#1450).
            if output.lottery_context.is_some() {
                ensure!(output.is_v2_lottery(), "invalid lottery context");
            }
        }
    }
    Ok(())
}

pub fn scan(keys: &WalletKeys, blocks: &[BlockOutputs]) -> Result<Vec<Scanned>> {
    validate_history(blocks)?;
    scan_validated(keys, blocks)
}

/// Ownership crypto is separated from structural checks so Prepare can validate
/// the entire request before limiting crypto work to caller-selected outputs.
fn scan_validated(keys: &WalletKeys, blocks: &[BlockOutputs]) -> Result<Vec<Scanned>> {
    #[cfg(test)]
    OWNERSHIP_OUTPUTS.with(|count| {
        count.set(count.get() + blocks.iter().map(|b| b.outputs.len()).sum::<usize>());
    });
    WalletScanner::new(keys)
        .scan_outputs(blocks)
        .into_iter()
        .map(|utxo| {
            let private = utxo
                .recover_spend_key(keys)
                .context("owned output key recovery failed")?;
            Ok(Scanned {
                id: format!("{}:{}", hex::encode(utxo.tx_hash), utxo.output_index),
                key_image: hex::encode(KeyImage::from(&private).as_bytes()),
                utxo,
            })
        })
        .collect()
}

fn selected_ownership(
    keys: &WalletKeys,
    blocks: &[BlockOutputs],
    selected: &[String],
) -> Result<(Vec<Scanned>, HashSet<String>)> {
    validate_history(blocks)?;
    // RPC hex is case-insensitive; WalletScanner emits lowercase output IDs.
    let output_id = |output: &crate::rpc_pool::TxOutput| {
        format!(
            "{}:{}",
            output.tx_hash.to_ascii_lowercase(),
            output.output_index
        )
    };
    let mut ids = HashSet::new();
    for output in blocks.iter().flat_map(|block| &block.outputs) {
        ensure!(ids.insert(output_id(output)), "duplicate output id");
    }
    // Resolve first-target identity BEFORE slicing. An older original outside
    // the selected set must still disqualify a later owned alias.
    let canonical = canonical_rpc_history(blocks)
        .iter()
        .flat_map(|block| &block.outputs)
        .map(output_id)
        .filter(|id| selected.contains(id))
        .collect();
    let selected_blocks: Vec<_> = blocks
        .iter()
        .filter_map(|block| {
            let outputs: Vec<_> = block
                .outputs
                .iter()
                .filter(|output| selected.contains(&output_id(output)))
                .cloned()
                .collect();
            (!outputs.is_empty()).then_some(BlockOutputs {
                height: block.height,
                outputs,
            })
        })
        .collect();
    Ok((scan_validated(keys, &selected_blocks)?, canonical))
}

pub fn inspect(bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= MAX_TX, "transaction byte budget exceeded");
    let tx: Transaction = bincode::deserialize(bytes)?;
    ensure!(
        bincode::serialize(&tx)? == bytes,
        "noncanonical transaction encoding"
    );
    tx.verify_ring_signatures().map_err(|e| anyhow!(e))?;
    ensure!(!tx.is_settlement(), "settlement is outside this program");
    ensure!(
        (MIN_TX_FEE..=MAX_FEE).contains(&tx.fee),
        "fee outside program bounds"
    );
    ensure!(
        (1..=4).contains(&tx.inputs.len()),
        "unsupported input shape"
    );
    ensure!(
        (1..=2).contains(&tx.outputs.len()),
        "unsupported output shape"
    );
    ensure!(
        tx.outputs
            .iter()
            .all(|o| o.amount >= DUST_THRESHOLD && o.kem_ciphertext.is_some()),
        "unexpected output type"
    );
    Ok(
        json!({"hash":hex::encode(tx.hash()), "bytes":bytes.len(), "fee":tx.fee,
        "height":tx.created_at_height, "input_count":tx.inputs.len(),
        "key_images":tx.key_images().iter().map(hex::encode).collect::<Vec<_>>(),
        "outputs":tx.outputs.iter().enumerate().map(|(i,o)| json!({"index":i,
            "amount":o.amount,"target_key":hex::encode(o.target_key),
            "public_key":hex::encode(o.public_key)})).collect::<Vec<_>>() }),
    )
}

/// [`inspect`] for a prefund grant artifact (#1937): the same checks, but up
/// to `MAX_OUTPUTS` outputs. Kept separate so the campaign `inspect` still
/// refuses anything but a one- or two-output transfer.
pub fn inspect_grants(bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= MAX_TX, "transaction byte budget exceeded");
    let tx: Transaction = bincode::deserialize(bytes)?;
    ensure!(
        bincode::serialize(&tx)? == bytes,
        "noncanonical transaction encoding"
    );
    tx.verify_ring_signatures().map_err(|e| anyhow!(e))?;
    ensure!(!tx.is_settlement(), "settlement is outside this program");
    ensure!(
        (MIN_TX_FEE..=MAX_FEE).contains(&tx.fee),
        "fee outside program bounds"
    );
    ensure!(
        (1..=4).contains(&tx.inputs.len()),
        "unsupported input shape"
    );
    ensure!(
        (1..=MAX_GRANT_OUTPUTS + 1).contains(&tx.outputs.len()),
        "unsupported output shape"
    );
    ensure!(
        tx.outputs
            .iter()
            .all(|o| o.amount >= DUST_THRESHOLD && o.kem_ciphertext.is_some()),
        "unexpected output type"
    );
    Ok(
        json!({"hash":hex::encode(tx.hash()), "bytes":bytes.len(), "fee":tx.fee,
        "height":tx.created_at_height, "input_count":tx.inputs.len(),
        "key_images":tx.key_images().iter().map(hex::encode).collect::<Vec<_>>(),
        "outputs":tx.outputs.iter().enumerate().map(|(i,o)| json!({"index":i,
            "amount":o.amount,"target_key":hex::encode(o.target_key),
            "public_key":hex::encode(o.public_key)})).collect::<Vec<_>>() }),
    )
}

struct HistoryUtxo {
    amount: u64,
    created_at: u64,
    tags: StoredTags,
}

/// Canonical UTXO metadata, cumulative per-cluster wealth, and recorded
/// ADR-0007 bridge-import clusters reconstructed from `blocks` (#1935).
///
/// Mirrors `Ledger::rebuild_cluster_wealth_index` over the supplied canonical
/// output history so offline fee estimation resolves the same ring-member ages,
/// `amount_matched_ring_floor_factor`, bridge-import floor, and output-tag
/// wealth as the node when given complete cluster history.
struct HistoryPricing {
    utxos_by_target: std::collections::HashMap<[u8; 32], HistoryUtxo>,
    cluster_wealth: std::collections::HashMap<u64, u128>,
    import_clusters: HashSet<u64>,
}

impl HistoryPricing {
    fn from_blocks(blocks: &[BlockOutputs]) -> Result<Self> {
        let mut utxos_by_target = std::collections::HashMap::new();
        let mut cluster_wealth: std::collections::HashMap<u64, u128> =
            std::collections::HashMap::new();
        let mut import_clusters = HashSet::new();

        for block in canonical_rpc_history(blocks) {
            let epoch_import_id = bth_cluster_tax::import_cluster_id_for_height(block.height).0;
            for output in &block.outputs {
                let target_bytes = hex::decode(&output.target_key)?;
                ensure!(target_bytes.len() == 32, "invalid output key length");
                let mut target_key = [0u8; 32];
                target_key.copy_from_slice(&target_bytes);

                let amount_bytes = hex::decode(&output.amount_commitment)?;
                ensure!(amount_bytes.len() == 8, "invalid amount");
                let amount = u64::from_le_bytes(
                    amount_bytes
                        .try_into()
                        .map_err(|_| anyhow!("invalid amount"))?,
                );

                let mut tags = Vec::with_capacity(output.cluster_tags.len());
                for &[cluster_id, weight] in &output.cluster_tags {
                    let weight =
                        u32::try_from(weight).context("cluster tag weight exceeds u32 range")?;
                    if cluster_id == epoch_import_id {
                        import_clusters.insert(epoch_import_id);
                    }
                    tags.push((cluster_id, weight));
                }

                for (cluster_id, contribution) in
                    bth_cluster_tax::fee_floor_inputs::output_wealth_contributions(amount, &tags)
                {
                    let entry = cluster_wealth.entry(cluster_id).or_insert(0);
                    *entry = entry.saturating_add(contribution);
                }

                utxos_by_target.insert(
                    target_key,
                    HistoryUtxo {
                        amount,
                        created_at: block.height,
                        tags: StoredTags { tags },
                    },
                );
            }
        }

        Ok(Self {
            utxos_by_target,
            cluster_wealth,
            import_clusters,
        })
    }

    fn wealth_of(&self, cluster_id: u64) -> u128 {
        self.cluster_wealth.get(&cluster_id).copied().unwrap_or(0)
    }

    fn is_import(&self, cluster_id: u64) -> bool {
        self.import_clusters.contains(&cluster_id)
    }
}

/// Estimate `(baseline_fee, fee)` using the shared Protocol 10 consensus fee
/// floor with `FEE_HEADROOM_BLOCKS` inclusion-delay headroom (#1935, #1926).
#[allow(clippy::too_many_arguments)]
fn payment_fee(
    pricing: &HistoryPricing,
    inputs: &[OwnedUtxo],
    decoy_rings: &[Vec<bth_transaction_clsag::RingMember>],
    payment_amounts: &[u64],
    total_input: u64,
    height: u64,
    base_rate: u64,
    min_fee: u64,
    multiplier: u64,
) -> Result<(u64, u64)> {
    let (_, seed_fee) = bounded_fee(0, min_fee, multiplier)?;
    ensure!(base_rate <= MAX_FEE, "estimated fee exceeds program bound");
    ensure!(
        inputs.len() == decoy_rings.len(),
        "decoy ring count differs from selected input count"
    );

    let mut spend_inputs = Vec::with_capacity(inputs.len());
    for (input, decoys) in inputs.iter().zip(decoy_rings) {
        let mut ring = Vec::with_capacity(decoys.len() + 1);
        let real_meta = pricing
            .utxos_by_target
            .get(&input.target_key)
            .context("selected input missing from canonical history")?;
        ring.push(SpendRingMember::new(
            real_meta.amount,
            real_meta.created_at,
            &real_meta.tags,
        ));
        for decoy in decoys.iter().take(MIN_RING_SIZE - 1) {
            let meta = pricing
                .utxos_by_target
                .get(&decoy.target_key)
                .context("decoy ring member missing from canonical history")?;
            ring.push(SpendRingMember::new(
                meta.amount,
                meta.created_at,
                &meta.tags,
            ));
        }
        spend_inputs.push(SpendInputEstimate::with_ring(input.amount, ring));
    }

    let inherited = inherited_cluster_tags(inputs);
    let output_tags = StoredTags {
        tags: inherited
            .entries
            .into_iter()
            .map(|e| (e.cluster_id.0, e.weight))
            .collect(),
    };
    let principal = payment_amounts
        .iter()
        .try_fold(0u64, |sum, &amt| sum.checked_add(amt))
        .context("payment sum overflow")?;

    let estimator = FeeEstimator::with_base_rate(base_rate);
    let wealth_fn = |cid: u64| pricing.wealth_of(cid);
    let import_fn = |cid: u64| pricing.is_import(cid);
    let estimate_with_change = |change: Option<u64>| -> u64 {
        let mut outputs: Vec<(u64, &StoredTags)> = payment_amounts
            .iter()
            .map(|&amt| (amt, &output_tags))
            .collect();
        if let Some(change_amt) = change {
            outputs.push((change_amt, &output_tags));
        }
        estimator
            .estimate_fee_at_height_with_imports(
                &spend_inputs,
                &outputs,
                0,
                height,
                &wealth_fn,
                &import_fn,
            )
            .total_fee
    };
    let change_for = |trial_fee: u64| -> Option<u64> {
        total_input
            .checked_sub(principal)
            .and_then(|rem| rem.checked_sub(trial_fee))
            .filter(|&rem| rem >= DUST_THRESHOLD)
    };

    let est_0 = estimate_with_change(change_for(seed_fee));
    let (mut baseline, mut fee) = bounded_fee(est_0, min_fee, multiplier)?;

    if change_for(fee).is_some() {
        for _ in 0..8 {
            let Some(rem) = change_for(fee) else {
                break;
            };
            let est = estimate_with_change(Some(rem));
            let (next_baseline, next_fee) = bounded_fee(est, min_fee, multiplier)?;
            baseline = next_baseline;
            if next_fee == fee {
                break;
            }
            fee = next_fee;
        }
        // `capitalized_reset_charge` is `floor(a * x) - floor(b * x)`, which can
        // step up by 1 picocredit when `change` decreases across a fractional
        // boundary; step onto the upper side of any 2-cycle so the signed draft
        // never lands 1 picocredit below `quote.settle_fee`.
        for _ in 0..2 {
            let Some(rem) = change_for(fee) else {
                break;
            };
            let est = estimate_with_change(Some(rem));
            let (b_check, f_check) = bounded_fee(est, min_fee, multiplier)?;
            if fee >= f_check {
                break;
            }
            baseline = b_check;
            fee = f_check;
        }
    }

    if change_for(fee).is_none() {
        let est_nc = estimate_with_change(None);
        let (b_nc, f_nc) = bounded_fee(est_nc, min_fee, multiplier)?;
        if change_for(f_nc).is_none() {
            baseline = b_nc;
            fee = f_nc;
        }
    }

    Ok((baseline, fee))
}

fn payment_decoys(
    blocks: &[BlockOutputs],
    height: u64,
    inputs: &[OwnedUtxo],
) -> Result<Vec<Vec<bth_transaction_clsag::RingMember>>> {
    let excluded: Vec<_> = inputs.iter().map(|u| u.target_key).collect();
    inputs
        .iter()
        .map(|input| {
            select_rpc_decoys_from_history(
                blocks,
                height,
                height - input.created_at,
                &excluded,
                MIN_RING_SIZE - 1,
                &mut OsRng,
            )
        })
        .collect()
}

/// `PrepareGrants` (#1937). Input checks are `Prepare`'s, in the same order;
/// the fee is `Prepare`'s rule at multiplier 1 for `outputs + 1` outputs.
#[allow(clippy::too_many_arguments)]
fn prepare_grants(
    wallet: String,
    blocks: Vec<BlockOutputs>,
    height: u64,
    selected: Vec<String>,
    spent: Vec<Spent>,
    reserved: Vec<String>,
    grants: Vec<GrantOutput>,
    allowed_recipients: Vec<String>,
    base_rate: u64,
    min_fee: u64,
    artifact: String,
) -> Result<Value> {
    ensure!(
        (1..=MAX_GRANT_OUTPUTS).contains(&grants.len()),
        "select one to fifteen grant outputs"
    );
    ensure!(
        (1..=4).contains(&selected.len()),
        "select one to four inputs"
    );
    ensure!(
        selected.iter().collect::<HashSet<_>>().len() == selected.len(),
        "duplicate input"
    );
    let mut payments = Vec::with_capacity(grants.len());
    for grant in &grants {
        ensure!(grant.amount >= DUST_THRESHOLD, "amount is below dust");
        ensure!(
            allowed_recipients.contains(&grant.recipient),
            "recipient is outside allowlist"
        );
        let (recipient_key, network) = decode_address(&grant.recipient)?;
        ensure!(
            network == Network::Testnet,
            "only testnet recipients are permitted"
        );
        payments.push((recipient_key, grant.amount));
    }
    let principal = grants
        .iter()
        .try_fold(0u64, |sum, g| sum.checked_add(g.amount))
        .context("grant sum overflow")?;
    ensure!(
        blocks.iter().all(|b| b.height <= height),
        "scan exceeds pinned height"
    );
    ensure!(base_rate > 0, "missing network fee rate");
    let keys = read_keys(Path::new(&wallet))?;
    let (owned, canonical) = selected_ownership(&keys, &blocks, &selected)?;
    let mut input_keys = HashSet::new();
    let mut inputs = Vec::new();
    let mut input_metadata = Vec::new();
    for id in &selected {
        let output = owned
            .iter()
            .find(|o| &o.id == id)
            .context("selected input is not owned")?;
        ensure!(!reserved.contains(id), "input already reserved");
        ensure!(canonical.contains(id), "input is not canonical");
        ensure!(
            input_keys.insert(output.utxo.target_key),
            "duplicate input target"
        );
        let matches: Vec<_> = spent
            .iter()
            .filter(|s| s.key_image == output.key_image)
            .collect();
        ensure!(
            matches.len() == 1
                && !matches[0].spent
                && !matches[0].pending
                && matches[0].spent_height.is_none(),
            "missing, spent or pending key image"
        );
        ensure!(
            height.saturating_sub(output.utxo.created_at) >= MIN_DECOY_AGE_BLOCKS,
            "immature input"
        );
        ensure!(
            !output.utxo.is_legacy_lottery(),
            "Legacy lottery payouts cannot be spent independently yet"
        );
        inputs.push(output.utxo.clone());
        input_metadata
            .push(json!({"id":id,"key_image":output.key_image,"amount":output.utxo.amount}));
    }
    let total = inputs
        .iter()
        .try_fold(0u64, |sum, u| sum.checked_add(u.amount))
        .context("input sum overflow")?;
    let (_, min_required_fee) = bounded_fee(0, min_fee, 1)?;
    ensure!(base_rate <= MAX_FEE, "estimated fee exceeds program bound");
    ensure!(
        principal
            .checked_add(min_required_fee)
            .is_some_and(|need| need <= total),
        "insufficient funds"
    );
    let rings = payment_decoys(&blocks, height, &inputs)?;
    let pricing = HistoryPricing::from_blocks(&blocks)?;
    let grant_amounts: Vec<u64> = grants.iter().map(|g| g.amount).collect();
    let (baseline_fee, fee) = payment_fee(
        &pricing,
        &inputs,
        &rings,
        &grant_amounts,
        total,
        height,
        base_rate,
        min_fee,
        1,
    )?;
    ensure!(
        principal.checked_add(fee).is_some_and(|need| need <= total),
        "insufficient funds"
    );
    let builder = TransactionBuilder::new(keys, Vec::new(), height);
    let result = builder.build_signed_payments(&payments, fee, inputs, total, rings)?;
    let tx = result.transaction;
    let bytes = bincode::serialize(&tx)?;
    let mut info = inspect_grants(&bytes)?;
    let output_sum = tx
        .outputs
        .iter()
        .try_fold(0u64, |sum, o| sum.checked_add(o.amount))
        .context("output sum overflow")?;
    ensure!(
        output_sum.checked_add(result.actual_fee) == Some(total),
        "input/output accounting mismatch"
    );
    ensure!(
        (grants.len()..=grants.len() + 1).contains(&tx.outputs.len())
            && grants
                .iter()
                .zip(&tx.outputs)
                .all(|(g, o)| g.amount == o.amount),
        "grant amounts differ"
    );
    publish(Path::new(&artifact), &bytes)?;
    info["baseline_fee"] = json!(baseline_fee);
    info["fee_multiplier"] = json!(1);
    info["grants"] = json!(grants.len());
    info["selected"] = json!(input_metadata);
    info["artifact"] = json!(artifact);
    Ok(info)
}

pub fn execute(request: Request) -> Result<Value> {
    match request {
        Request::PrepareGrants {
            wallet,
            blocks,
            height,
            selected,
            spent,
            reserved,
            outputs,
            allowed_recipients,
            base_rate,
            min_fee,
            artifact,
        } => prepare_grants(
            wallet,
            blocks,
            height,
            selected,
            spent,
            reserved,
            outputs,
            allowed_recipients,
            base_rate,
            min_fee,
            artifact,
        ),
        Request::InspectGrants { artifact } => {
            let mut bytes = Vec::new();
            File::open(artifact)?
                .take(MAX_TX as u64 + 1)
                .read_to_end(&mut bytes)?;
            inspect_grants(&bytes)
        }
        Request::Generate { wallet } => {
            let keys = WalletKeys::generate()?;
            publish(Path::new(&wallet), keys.mnemonic_phrase().as_bytes())?;
            Ok(json!({"address":keys.public_address_string(Network::Testnet)?}))
        }
        Request::Scan { wallet, blocks } => {
            let keys = read_keys(Path::new(&wallet))?;
            Ok(
                json!({"address":keys.public_address_string(Network::Testnet)?, "owned":scan(&keys,&blocks)?}),
            )
        }
        Request::RestoreCheck {
            wallet,
            blocks,
            expected_address,
        } => {
            let keys = read_keys(Path::new(&wallet))?;
            let address = keys.public_address_string(Network::Testnet)?;
            ensure!(
                address == expected_address,
                "restored wallet address differs"
            );
            Ok(json!({"address":address,"owned":scan(&keys,&blocks)?}))
        }
        Request::Inspect { artifact } => {
            let mut bytes = Vec::new();
            File::open(artifact)?
                .take(MAX_TX as u64 + 1)
                .read_to_end(&mut bytes)?;
            inspect(&bytes)
        }
        Request::Prepare {
            wallet,
            blocks,
            height,
            selected,
            spent,
            reserved,
            recipient,
            allowed_recipients,
            amount,
            base_rate,
            fee_multiplier,
            min_fee,
            artifact,
        } => {
            ensure!(amount >= DUST_THRESHOLD, "amount is below dust");
            ensure!(
                (1..=4).contains(&selected.len()),
                "select one to four inputs"
            );
            ensure!(
                selected.iter().collect::<HashSet<_>>().len() == selected.len(),
                "duplicate input"
            );
            ensure!(
                allowed_recipients.contains(&recipient),
                "recipient is outside allowlist"
            );
            let (recipient_key, network) = decode_address(&recipient)?;
            ensure!(
                network == Network::Testnet,
                "only testnet recipients are permitted"
            );
            ensure!(
                blocks.iter().all(|b| b.height <= height),
                "scan exceeds pinned height"
            );
            ensure!(base_rate > 0, "missing network fee rate");
            let keys = read_keys(Path::new(&wallet))?;
            let (owned, canonical) = selected_ownership(&keys, &blocks, &selected)?;
            let mut input_keys = HashSet::new();
            let mut inputs = Vec::new();
            let mut input_metadata = Vec::new();
            for id in &selected {
                let output = owned
                    .iter()
                    .find(|o| &o.id == id)
                    .context("selected input is not owned")?;
                ensure!(!reserved.contains(id), "input already reserved");
                ensure!(canonical.contains(id), "input is not canonical");
                ensure!(
                    input_keys.insert(output.utxo.target_key),
                    "duplicate input target"
                );
                let matches: Vec<_> = spent
                    .iter()
                    .filter(|s| s.key_image == output.key_image)
                    .collect();
                ensure!(
                    matches.len() == 1
                        && !matches[0].spent
                        && !matches[0].pending
                        && matches[0].spent_height.is_none(),
                    "missing, spent or pending key image"
                );
                ensure!(
                    height.saturating_sub(output.utxo.created_at) >= MIN_DECOY_AGE_BLOCKS,
                    "immature input"
                );
                // V2 payouts are independently spendable under `x_base + T`;
                // legacy receipts are also non-canonical, so this is a second
                // guard, not the only one.
                ensure!(
                    !output.utxo.is_legacy_lottery(),
                    "Legacy lottery payouts cannot be spent independently yet"
                );
                inputs.push(output.utxo.clone());
                input_metadata.push(
                    json!({"id":id,"key_image":output.key_image,"amount":output.utxo.amount}),
                );
            }
            let total = inputs
                .iter()
                .try_fold(0u64, |sum, u| sum.checked_add(u.amount))
                .context("input sum overflow")?;
            let (_, min_required_fee) = bounded_fee(0, min_fee, fee_multiplier)?;
            ensure!(base_rate <= MAX_FEE, "estimated fee exceeds program bound");
            ensure!(
                amount
                    .checked_add(min_required_fee)
                    .is_some_and(|need| need <= total),
                "insufficient funds"
            );
            let rings = payment_decoys(&blocks, height, &inputs)?;
            let pricing = HistoryPricing::from_blocks(&blocks)?;
            let (baseline_fee, fee) = payment_fee(
                &pricing,
                &inputs,
                &rings,
                &[amount],
                total,
                height,
                base_rate,
                min_fee,
                fee_multiplier,
            )?;
            ensure!(
                amount.checked_add(fee).is_some_and(|need| need <= total),
                "insufficient funds"
            );
            let builder = TransactionBuilder::new(keys, Vec::new(), height);
            let result = builder.build_signed_transaction(
                &recipient_key,
                amount,
                fee,
                inputs,
                total,
                rings,
            )?;
            let bytes = bincode::serialize(&result.transaction)?;
            let mut info = inspect(&bytes)?;
            let output_sum = result
                .transaction
                .outputs
                .iter()
                .try_fold(0u64, |sum, o| sum.checked_add(o.amount))
                .context("output sum overflow")?;
            ensure!(
                output_sum.checked_add(result.actual_fee) == Some(total),
                "input/output accounting mismatch"
            );
            ensure!(
                result.transaction.outputs[0].amount == amount,
                "recipient amount differs"
            );
            publish(Path::new(&artifact), &bytes)?;
            info["baseline_fee"] = json!(baseline_fee);
            info["fee_multiplier"] = json!(fee_multiplier);
            info["selected"] = json!(input_metadata);
            info["artifact"] = json!(artifact);
            Ok(info)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fee_tiers_apply_after_floor_and_reject_overflow_or_budget_excess() {
        assert_eq!(bounded_fee(1, 0, 4).unwrap(), (MIN_TX_FEE, 4 * MIN_TX_FEE));
        assert_eq!(
            bounded_fee(2 * MIN_TX_FEE, 0, 2).unwrap(),
            (2 * MIN_TX_FEE, 4 * MIN_TX_FEE)
        );
        assert_eq!(bounded_fee(MAX_FEE / 4, 0, 4).unwrap().1, MAX_FEE);
        assert!(bounded_fee(MAX_FEE / 4 + 1, 0, 4).is_err());
        assert!(bounded_fee(u64::MAX, 0, 4)
            .unwrap_err()
            .to_string()
            .contains("overflow"));
        assert!(bounded_fee(MIN_TX_FEE, 0, 3).is_err());
        // #2001: the node quote raises the baseline; tiers multiply it.
        assert_eq!(
            bounded_fee(1, 2_062_500_076, 2).unwrap(),
            (2_062_500_076, 4_125_000_152)
        );
        assert!(bounded_fee(1, MAX_FEE / 4 + 1, 4).is_err());
    }

    fn prepare_fixture(dir: &Path) -> Value {
        prepare_shape_fixture(dir, 1)
    }

    fn prepare_shape_fixture(dir: &Path, input_count: usize) -> Value {
        prepare_amount_fixture(dir, input_count, 20_000_000_000)
    }

    /// [`prepare_shape_fixture`] with every history output (inputs and
    /// decoys) worth `amount`.
    fn prepare_amount_fixture(dir: &Path, input_count: usize, amount: u64) -> Value {
        use bth_transaction_clsag::TxOutput;
        use bth_transaction_types::ClusterTagVector;

        let keys = WalletKeys::from_mnemonic("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art").unwrap();
        let sink = WalletKeys::from_mnemonic("legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title").unwrap();
        let wallet = dir.join("wallet.mnemonic");
        publish(&wallet, keys.mnemonic_phrase().as_bytes()).unwrap();
        let mut outputs = Vec::new();
        // Selected real inputs plus exactly enough age-matched canonical decoys.
        for index in 0..input_count + MIN_RING_SIZE - 1 {
            let owner = if index < input_count { &keys } else { &sink };
            let out = TxOutput::new_hybrid_to_address(
                amount,
                &owner.public_address(),
                index as u32,
                None,
                ClusterTagVector::empty(),
            )
            .unwrap();
            outputs.push(json!({
                "txHash": hex::encode([9u8; 32]), "outputIndex": index,
                "targetKey": hex::encode(out.target_key),
                "publicKey": hex::encode(out.public_key),
                "amountCommitment": hex::encode(out.amount.to_le_bytes()),
                "clusterTags": [], "kemCiphertext": out.kem_ciphertext.map(hex::encode),
            }));
        }
        let blocks = json!([{"height":100,"outputs":outputs}]);
        let owned = scan(
            &keys,
            &serde_json::from_value::<Vec<BlockOutputs>>(blocks.clone()).unwrap(),
        )
        .unwrap();
        assert_eq!(owned.len(), input_count);
        let recipient = sink.public_address_string(Network::Testnet).unwrap();
        json!({"operation":"prepare", "wallet":wallet, "blocks":blocks,
            "height":120, "selected":owned.iter().map(|o| &o.id).collect::<Vec<_>>(),
            "spent":owned.iter().map(|o| json!({"keyImage":o.key_image,"spent":false,"pending":false,"spentHeight":null})).collect::<Vec<_>>(),
            "reserved":[], "recipient":recipient, "allowed_recipients":[recipient],
            "amount":10_000_000_000u64,"base_rate":1,"artifact":dir.join("signed.bin")})
    }

    /// A `prepare_grants` request over `prepare_shape_fixture`'s history:
    /// `grants` outputs of 1e9 each, cycling over three allowlisted wallets.
    fn grants_fixture(dir: &Path, input_count: usize, grants: usize) -> Value {
        let mut value = prepare_shape_fixture(dir, input_count);
        let mut allowed = vec![value["recipient"].clone()];
        for _ in 0..2 {
            let keys = WalletKeys::generate().unwrap();
            allowed.push(json!(keys.public_address_string(Network::Testnet).unwrap()));
        }
        let object = value.as_object_mut().unwrap();
        for field in ["recipient", "amount"] {
            object.remove(field);
        }
        object.insert("operation".into(), json!("prepare_grants"));
        object.insert(
            "outputs".into(),
            json!((0..grants)
                .map(|i| json!({"recipient": allowed[i % 3], "amount": 1_000_000_000u64}))
                .collect::<Vec<_>>()),
        );
        object.insert("allowed_recipients".into(), json!(allowed));
        object.insert("artifact".into(), json!(dir.join("grants.bin")));
        value
    }

    #[test]
    fn one_grant_and_one_payment_have_the_same_transaction_shape() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut payment = prepare_shape_fixture(dir.path(), 2);
        payment["min_fee"] = json!(3 * MIN_TX_FEE);
        let mut grant = payment.clone();
        let request = grant.as_object_mut().unwrap();
        let recipient = request.remove("recipient").unwrap();
        let amount = request.remove("amount").unwrap();
        request.insert(
            "outputs".into(),
            json!([{"recipient": recipient, "amount": amount}]),
        );
        request.insert("operation".into(), json!("prepare_grants"));
        request.insert("artifact".into(), json!(dir.path().join("grant.bin")));

        let ordinary = execute(serde_json::from_value(payment).unwrap()).unwrap();
        let batch = execute(serde_json::from_value(grant).unwrap()).unwrap();
        for field in [
            "baseline_fee",
            "fee",
            "fee_multiplier",
            "height",
            "input_count",
            "selected",
        ] {
            assert_eq!(ordinary[field], batch[field], "{field}");
        }
        let read_tx = |name: &str| -> Transaction {
            bincode::deserialize(&fs::read(dir.path().join(name)).unwrap()).unwrap()
        };
        let ordinary = read_tx("signed.bin");
        let batch = read_tx("grant.bin");
        for tx in [&ordinary, &batch] {
            assert_eq!(tx.inputs.len(), 2);
            assert_eq!(tx.outputs.len(), 2);
            tx.verify_ring_signatures().unwrap();
        }
        for (a, b) in ordinary.outputs.iter().zip(&batch.outputs) {
            assert_eq!(a.amount, b.amount);
            assert_eq!(a.cluster_tags, b.cluster_tags);
        }
        // This fixture supplies exactly one full set of eligible members for
        // each input. Ring order and hybrid output keys are randomized.
        for (a, b) in ordinary.inputs.clsag().iter().zip(batch.inputs.clsag()) {
            let members = |input: &bth_transaction_clsag::ClsagRingInput| {
                let mut keys: Vec<_> = input
                    .ring
                    .iter()
                    .map(|m| (m.target_key, m.public_key, m.commitment))
                    .collect();
                keys.sort_unstable();
                keys
            };
            assert_eq!(a.ring.len(), MIN_RING_SIZE);
            assert_eq!(members(a), members(b));
        }
    }

    #[test]
    fn prepare_grants_signs_fifteen_grants_plus_change() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let request = grants_fixture(dir.path(), 1, MAX_GRANT_OUTPUTS);
        let prepared = execute(serde_json::from_value(request.clone()).unwrap()).unwrap();
        let outputs = prepared["outputs"].as_array().unwrap();
        assert_eq!(outputs.len(), MAX_GRANT_OUTPUTS + 1);
        assert_eq!(
            outputs.len() as u64,
            bth_transaction_types::MAX_OUTPUTS,
            "15 grants plus change is exactly the consensus output cap"
        );
        for (index, output) in outputs.iter().enumerate() {
            assert_eq!(output["index"], index);
            if index < MAX_GRANT_OUTPUTS {
                assert_eq!(output["amount"], 1_000_000_000u64);
            }
        }
        assert_eq!(prepared["grants"], MAX_GRANT_OUTPUTS);
        assert_eq!(prepared["fee_multiplier"], 1);
        let fee = prepared["fee"].as_u64().unwrap();
        assert!((MIN_TX_FEE..=MAX_FEE).contains(&fee));
        let sum: u64 = outputs.iter().map(|o| o["amount"].as_u64().unwrap()).sum();
        assert_eq!(sum + fee, 20_000_000_000);
        // The grant inspection agrees; the campaign inspection refuses the
        // shape, so a batch artifact can never pass as a campaign transfer.
        let bytes = fs::read(dir.path().join("grants.bin")).unwrap();
        let inspected = execute(
            serde_json::from_value(
                json!({"operation":"inspect_grants","artifact":dir.path().join("grants.bin")}),
            )
            .unwrap(),
        )
        .unwrap();
        for key in ["hash", "fee", "bytes", "outputs", "key_images"] {
            assert_eq!(inspected[key], prepared[key], "{key}");
        }
        assert!(inspect(&bytes)
            .unwrap_err()
            .to_string()
            .contains("unsupported output shape"));
        let tx: Transaction = bincode::deserialize(&bytes).unwrap();
        assert!(tx.verify_ring_signatures().is_ok());
        // The outputs scan back to their owners: grants to the allowlisted
        // recipients, change to the funding wallet.
        let keys = read_keys(Path::new(request["wallet"].as_str().unwrap())).unwrap();
        let tx_hash = hex::encode(tx.hash());
        let block = json!([{"height":121,"outputs":tx.outputs.iter().enumerate().map(|(i,o)| json!({
            "txHash": tx_hash, "outputIndex": i, "targetKey": hex::encode(o.target_key),
            "publicKey": hex::encode(o.public_key),
            "amountCommitment": hex::encode(o.amount.to_le_bytes()),
            "clusterTags": [], "kemCiphertext": o.kem_ciphertext.as_ref().map(hex::encode),
        })).collect::<Vec<_>>()}]);
        let owned = scan(
            &keys,
            &serde_json::from_value::<Vec<BlockOutputs>>(block).unwrap(),
        )
        .unwrap();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[0].utxo.output_index, MAX_GRANT_OUTPUTS as u32);
    }

    #[test]
    fn prepare_grants_absorbs_dust_change_and_spends_several_inputs() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut request = grants_fixture(dir.path(), 2, 2);
        // 2 x 20e9 in; grants take everything but the fee and sub-dust.
        let fee = MIN_TX_FEE;
        let first = 20_000_000_000u64;
        let second = 20_000_000_000u64 - fee - (DUST_THRESHOLD - 1);
        request["outputs"][0]["amount"] = json!(first);
        request["outputs"][1]["amount"] = json!(second);
        let prepared = execute(serde_json::from_value(request).unwrap()).unwrap();
        assert_eq!(prepared["outputs"].as_array().unwrap().len(), 2);
        assert_eq!(prepared["fee"], fee + DUST_THRESHOLD - 1);
        assert_eq!(prepared["input_count"], 2);
        assert_eq!(prepared["selected"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn prepare_grants_refusals_never_publish() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let request = grants_fixture(dir.path(), 1, 3);
        let mut empty = request.clone();
        empty["outputs"] = json!([]);
        assert!(prepare_error(empty).contains("one to fifteen grant outputs"));
        let mut sixteen = request.clone();
        let grant = request["outputs"][0].clone();
        sixteen["outputs"] = json!(vec![grant; MAX_GRANT_OUTPUTS + 1]);
        assert!(prepare_error(sixteen).contains("one to fifteen grant outputs"));
        let mut outside = request.clone();
        outside["allowed_recipients"] = json!([request["outputs"][0]["recipient"]]);
        assert!(prepare_error(outside).contains("outside allowlist"));
        let mut dust = request.clone();
        dust["outputs"][2]["amount"] = json!(DUST_THRESHOLD - 1);
        assert!(prepare_error(dust).contains("below dust"));
        let mut insufficient = request.clone();
        insufficient["outputs"][0]["amount"] = json!(19_000_000_000u64);
        assert!(prepare_error(insufficient).contains("insufficient funds"));
        let mut overflow = request.clone();
        overflow["outputs"][0]["amount"] = json!(u64::MAX);
        assert!(prepare_error(overflow).contains("overflow"));
        let mut reserved = request.clone();
        reserved["reserved"] = reserved["selected"].clone();
        assert!(prepare_error(reserved).contains("already reserved"));
        let mut spent = request.clone();
        spent["spent"][0]["spent"] = json!(true);
        assert!(prepare_error(spent).contains("missing, spent or pending"));
        let mut immature = request.clone();
        immature["height"] = json!(101);
        assert!(prepare_error(immature).contains("immature input"));
        assert!(!dir.path().join("grants.bin").exists());
        assert!(!dir.path().join("grants.partial").exists());
        // The campaign request shape is not accepted for a batch, and a batch
        // field is not accepted by the campaign `prepare` (deny_unknown_fields).
        let mut campaign_fields = request.clone();
        campaign_fields["amount"] = json!(1_000_000_000u64);
        assert!(serde_json::from_value::<Request>(campaign_fields).is_err());
        let mut campaign = request.clone();
        campaign["operation"] = json!("prepare");
        campaign["recipient"] = request["outputs"][0]["recipient"].clone();
        campaign["amount"] = json!(1_000_000_000u64);
        assert!(serde_json::from_value::<Request>(campaign).is_err());
    }

    /// The fee cap holds for the largest batch at the dynamic base's ceiling
    /// and the largest cluster factor (#1937): estimated size x rate x
    /// (cluster factor + capped quadratic output penalty - 1).
    #[test]
    fn largest_batch_fee_estimate_stays_under_signed_fee_caps() {
        let estimator = FeeEstimator::with_base_rate(100);
        let size = estimator.estimate_tx_size(4, MAX_GRANT_OUTPUTS + 1) as u64;
        let worst = size * 100 * (6 + 99);
        assert!(worst <= MAX_FEE, "{worst}");
        // x-series max_single_signed_fee_picocredits.
        assert!(worst <= 1_000_000_000, "{worst}");
        let tags = crate::fee_estimation::StoredTags::default();
        let inputs = [(20_000_000_000u64, &tags); 4];
        let estimate = estimator
            .estimate_fee(&inputs, MAX_GRANT_OUTPUTS + 1)
            .total_fee;
        assert!(estimate <= worst, "{estimate}");
    }

    #[test]
    fn prepare_ownership_work_is_bounded_by_selected_inputs() {
        for inputs in [1, 2, 4] {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let request = prepare_shape_fixture(dir.path(), inputs);
            for history_copies in [0, 64] {
                let mut value = request.clone();
                // Additional well-formed, unselected aliases increase history
                // size without requiring costly fixture key generation.
                let extra = value["blocks"][0]["outputs"][inputs].clone();
                for index in 0..history_copies {
                    let mut output = extra.clone();
                    output["txHash"] = json!(hex::encode([index as u8 + 32; 32]));
                    value["blocks"][0]["outputs"]
                        .as_array_mut()
                        .unwrap()
                        .push(output);
                }
                value["artifact"] = json!(dir.path().join(format!("shape-{history_copies}.bin")));
                OWNERSHIP_OUTPUTS.with(|count| count.set(0));
                execute(serde_json::from_value(value).unwrap()).unwrap();
                assert_eq!(
                    OWNERSHIP_OUTPUTS.with(|count| count.get()),
                    inputs,
                    "ownership work grew with unselected history: {history_copies} copies"
                );
            }
        }
    }

    fn prepare_error(value: Value) -> String {
        execute(serde_json::from_value(value).unwrap())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn scan_and_restore_still_discover_all_owned_outputs() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let value = prepare_shape_fixture(dir.path(), 4);
        let keys = read_keys(Path::new(value["wallet"].as_str().unwrap())).unwrap();
        let address = keys.public_address_string(Network::Testnet).unwrap();
        let outputs = value["blocks"][0]["outputs"].as_array().unwrap().len();
        let mut responses = Vec::new();
        for operation in ["scan", "restore_check"] {
            let mut request =
                json!({"operation":operation,"wallet":value["wallet"],"blocks":value["blocks"]});
            if operation == "restore_check" {
                request["expected_address"] = json!(address);
            }
            OWNERSHIP_OUTPUTS.with(|count| count.set(0));
            let response = execute(serde_json::from_value(request).unwrap()).unwrap();
            assert_eq!(OWNERSHIP_OUTPUTS.with(|count| count.get()), outputs);
            assert_eq!(response["owned"].as_array().unwrap().len(), 4);
            responses.push(response);
        }
        assert_eq!(responses[0], responses[1]);
    }

    #[test]
    fn prepare_rejects_invalid_unselected_history_before_ownership_crypto() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let request = prepare_fixture(dir.path());
        for (field, invalid, expected) in [
            ("txHash", "aa", "invalid output key length"),
            ("targetKey", "aa", "invalid output key length"),
            ("publicKey", "aa", "invalid output key length"),
            ("amountCommitment", "aa", "invalid amount"),
            ("kemCiphertext", "aa", "invalid KEM ciphertext"),
            ("targetKey", "zz", "Invalid character"),
        ] {
            let mut value = request.clone();
            value["blocks"][0]["outputs"][1][field] = json!(invalid);
            OWNERSHIP_OUTPUTS.with(|count| count.set(0));
            let error = prepare_error(value);
            assert!(error.contains(expected), "{field}: {error}");
            assert_eq!(OWNERSHIP_OUTPUTS.with(|count| count.get()), 0);
        }
        let mut duplicate_id = request.clone();
        let output = duplicate_id["blocks"][0]["outputs"][1].clone();
        duplicate_id["blocks"][0]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(output);
        assert!(prepare_error(duplicate_id).contains("duplicate output id"));
        let mut duplicate_height = request.clone();
        duplicate_height["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"height":100,"outputs":[]}));
        assert!(prepare_error(duplicate_height).contains("duplicate block height"));
        assert!(!dir.path().join("signed.bin").exists());
    }

    #[test]
    fn prepare_rejects_older_target_alias_outside_selected_history() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut value = prepare_fixture(dir.path());
        let mut original = value["blocks"][0]["outputs"][0].clone();
        original["txHash"] = json!(hex::encode([0xabu8; 32]).to_uppercase());
        // An unrelated public key makes the original not owned. Canonicality
        // is target-only, independent of ownership and supplied block order.
        original["publicKey"] = value["blocks"][0]["outputs"][1]["publicKey"].clone();
        value["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"height":1,"outputs":[original]}));
        assert!(prepare_error(value).contains("input is not canonical"));
        assert!(!dir.path().join("signed.bin").exists());
    }

    #[test]
    fn prepare_keeps_selected_ownership_and_spend_guards() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let request = prepare_fixture(dir.path());
        let mut unowned = request.clone();
        unowned["selected"] = json!([format!("{}:1", hex::encode([9u8; 32]))]);
        assert!(prepare_error(unowned).contains("not owned"));
        let mut reserved = request.clone();
        reserved["reserved"] = reserved["selected"].clone();
        assert!(prepare_error(reserved).contains("already reserved"));
        for field in ["spent", "pending"] {
            let mut value = request.clone();
            value["spent"][0][field] = json!(true);
            assert!(prepare_error(value).contains("missing, spent or pending"));
        }
        let mut immature = request.clone();
        immature["height"] = json!(101);
        assert!(prepare_error(immature).contains("immature input"));
        let mut lottery = request.clone();
        lottery["blocks"][0]["outputs"][0]["lottery"] = json!(true);
        assert!(prepare_error(lottery).contains("not canonical"));
        let mut duplicate = request.clone();
        duplicate["selected"]
            .as_array_mut()
            .unwrap()
            .push(request["selected"][0].clone());
        assert!(prepare_error(duplicate).contains("duplicate input"));
        assert!(!dir.path().join("signed.bin").exists());
    }

    /// Append a real V2 payout of the fixture's first owned output to the
    /// request history, select it, and return (request, source key image).
    fn v2_payout_request(dir: &Path) -> (Value, String) {
        use crate::lottery_fixtures::{derive_payout, payout_row};
        use bth_transaction_clsag::{
            lottery_v2::{Context, Outpoint},
            TxOutput,
        };
        let mut value = prepare_fixture(dir);
        let row = &value["blocks"][0]["outputs"][0];
        let key = |field: &str| -> [u8; 32] {
            hex::decode(row[field].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap()
        };
        let source = TxOutput {
            amount: 20_000_000_000,
            target_key: key("targetKey"),
            public_key: key("publicKey"),
            e_memo: None,
            cluster_tags: Default::default(),
            kem_ciphertext: row["kemCiphertext"]
                .as_str()
                .map(|k| hex::decode(k).unwrap()),
        };
        let payout = derive_payout(
            &source,
            Outpoint {
                hash: [9; 32],
                index: 0,
            },
            Context {
                base_index: 0,
                tweak: [0; 32],
            },
            100,
            0,
            30_000_000_000,
        );
        let source_image = value["spent"][0]["keyImage"].as_str().unwrap().to_owned();
        value["blocks"][0]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(payout_row(&payout, [0x22; 32], 1));
        let blocks: Vec<BlockOutputs> = serde_json::from_value(value["blocks"].clone()).unwrap();
        let keys = read_keys(Path::new(value["wallet"].as_str().unwrap())).unwrap();
        let owned = scan(&keys, &blocks).unwrap();
        let found = owned.iter().find(|o| o.utxo.lottery).expect("payout owned");
        assert_ne!(found.key_image, source_image);
        value["selected"] = json!([found.id]);
        value["spent"] =
            json!([{"keyImage":found.key_image,"spent":false,"pending":false,"spentHeight":null}]);
        (value, source_image)
    }

    #[test]
    fn prepare_spends_v2_payout_under_its_own_key_image() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (value, source_image) = v2_payout_request(dir.path());
        let payout_image = value["spent"][0]["keyImage"].clone();
        let payout_target = value["blocks"][0]["outputs"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["targetKey"]
            .as_str()
            .unwrap()
            .to_owned();
        let prepared = execute(serde_json::from_value(value).unwrap()).unwrap();
        assert_eq!(prepared["key_images"], json!([payout_image]));
        assert_ne!(prepared["key_images"][0], json!(source_image));
        assert_eq!(prepared["selected"][0]["amount"], 30_000_000_000u64);
        let tx: Transaction =
            bincode::deserialize(&fs::read(dir.path().join("signed.bin")).unwrap()).unwrap();
        assert!(tx.verify_ring_signatures().is_ok());
        // The payout is the real member exactly once; payouts are never decoys.
        let ring = &tx.inputs.clsag()[0].ring;
        assert_eq!(
            ring.iter()
                .filter(|m| hex::encode(m.target_key) == payout_target)
                .count(),
            1
        );
        assert_eq!(tx.inputs.clsag()[0].ring.len(), MIN_RING_SIZE);
    }

    #[test]
    fn prepare_rejects_forged_and_malformed_v2_contexts() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (request, _) = v2_payout_request(dir.path());
        let payout = request["blocks"][0]["outputs"].as_array().unwrap().len() - 1;
        // A well-formed but forged tweak moves the base target off our keys.
        let mut forged = request.clone();
        forged["blocks"][0]["outputs"][payout]["lotteryContext"]["tweak"] = json!(hex::encode(
            bth_crypto_ring_signature::Scalar::from(5u64).to_bytes()
        ));
        assert!(prepare_error(forged).contains("not owned"));
        // A malformed context anywhere in history fails the whole request
        // before any ownership crypto.
        for (field, invalid) in [("version", json!(1)), ("tweak", json!("00".repeat(32)))] {
            let mut malformed = request.clone();
            malformed["blocks"][0]["outputs"][payout]["lotteryContext"][field] = invalid;
            OWNERSHIP_OUTPUTS.with(|count| count.set(0));
            assert!(prepare_error(malformed).contains("invalid lottery context"));
            assert_eq!(OWNERSHIP_OUTPUTS.with(|count| count.get()), 0);
        }
        // Dropping the context makes it a legacy receipt: never canonical.
        let mut legacy = request.clone();
        legacy["blocks"][0]["outputs"][payout]
            .as_object_mut()
            .unwrap()
            .remove("lotteryContext");
        let error = prepare_error(legacy);
        assert!(
            error.contains("not owned") || error.contains("not canonical"),
            "{error}"
        );
        assert!(!dir.path().join("signed.bin").exists());
    }

    #[test]
    fn prepare_normalizes_rpc_hex_ids_and_rejects_case_duplicate_ids() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut value = prepare_fixture(dir.path());
        let tx_hash = hex::encode([0xabu8; 32]);
        value["blocks"][0]["outputs"][0]["txHash"] = json!(tx_hash.to_uppercase());
        value["selected"] = json!([format!("{tx_hash}:0")]);
        let mut duplicate = value.clone();
        let mut output = duplicate["blocks"][0]["outputs"][0].clone();
        output["txHash"] = json!(tx_hash);
        duplicate["blocks"][0]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(output);
        assert!(prepare_error(duplicate).contains("duplicate output id"));
        let prepared = execute(serde_json::from_value(value).unwrap()).unwrap();
        assert_eq!(prepared["selected"][0]["id"], format!("{tx_hash}:0"));
    }

    // Seeds a real ledger through `Ledger::seed_fixture_snapshot_unvalidated`,
    // which botho only compiles with its `test-fixtures` feature (#1652). Run
    // with `--features test-fixtures` (CI: stress-adapter.yml); without it the
    // test is reported as ignored rather than silently dropped.
    #[cfg(feature = "pq")]
    #[test]
    #[cfg_attr(
        not(feature = "test-fixtures"),
        ignore = "needs `--features test-fixtures` (botho ledger fixture seeding)"
    )]
    fn prepare_selected_shapes_pass_ledger_and_exclude_other_reals_from_every_ring() {
        #[cfg(feature = "test-fixtures")]
        prepare_selected_shapes_pass_ledger_body();
    }

    #[cfg(all(feature = "pq", feature = "test-fixtures"))]
    fn prepare_selected_shapes_pass_ledger_body() {
        use botho::{
            ledger::{ChainState, Ledger, UtxoSnapshot},
            transaction::{TxOutput, Utxo, UtxoId},
        };
        use bth_transaction_types::ClusterTagVector;
        for inputs in [1, 2, 4] {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let value = prepare_shape_fixture(dir.path(), inputs);
            let blocks: Vec<BlockOutputs> =
                serde_json::from_value(value["blocks"].clone()).unwrap();
            let utxos: Vec<_> = blocks
                .iter()
                .flat_map(|block| {
                    block.outputs.iter().map(|o| Utxo {
                        id: UtxoId::new(
                            hex::decode(&o.tx_hash).unwrap().try_into().unwrap(),
                            o.output_index,
                        ),
                        output: TxOutput {
                            amount: u64::from_le_bytes(
                                hex::decode(&o.amount_commitment)
                                    .unwrap()
                                    .try_into()
                                    .unwrap(),
                            ),
                            target_key: hex::decode(&o.target_key).unwrap().try_into().unwrap(),
                            public_key: hex::decode(&o.public_key).unwrap().try_into().unwrap(),
                            e_memo: None,
                            cluster_tags: ClusterTagVector::empty(),
                            kem_ciphertext: o
                                .kem_ciphertext
                                .as_ref()
                                .map(|k| hex::decode(k).unwrap()),
                        },
                        created_at: block.height,
                    })
                })
                .collect();
            let reals: HashSet<_> = utxos[..inputs]
                .iter()
                .map(|u| u.output.target_key)
                .collect();
            let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
            let snapshot = UtxoSnapshot::new(
                120,
                [0; 32],
                ChainState {
                    height: 120,
                    ..Default::default()
                },
                utxos,
                vec![],
                vec![],
            )
            .unwrap();
            ledger.seed_fixture_snapshot_unvalidated(&snapshot).unwrap();
            let prepared = execute(serde_json::from_value(value).unwrap()).unwrap();
            let bytes = fs::read(dir.path().join("signed.bin")).unwrap();
            let tx: Transaction = bincode::deserialize(&bytes).unwrap();
            ledger.verify_transaction(&tx).unwrap();
            assert_eq!(tx.inputs.len(), inputs);
            let mut seen = HashSet::new();
            for input in tx.inputs.clsag() {
                let members: Vec<_> = input
                    .ring
                    .iter()
                    .filter(|m| reals.contains(&m.target_key))
                    .collect();
                assert_eq!(
                    members.len(),
                    1,
                    "another selected real leaked into a decoy ring"
                );
                assert!(seen.insert(members[0].target_key));
                assert_eq!(input.ring.len(), MIN_RING_SIZE);
            }
            assert_eq!(seen, reals);
            assert_eq!(
                tx.outputs.iter().map(|o| o.amount).sum::<u64>() + tx.fee,
                inputs as u64 * 20_000_000_000
            );
            assert_eq!(prepared["input_count"], inputs);
        }
    }

    // The V2 payout spend from `v2_payout_request` against a real ledger
    // seeded with the request history (payout row included). Ring and
    // signature verification is what this proves; the V2 producer/validator
    // path is P3's (#1640) and is covered end to end in `tests/stress_node.rs`.
    #[cfg(feature = "pq")]
    #[test]
    #[cfg_attr(
        not(feature = "test-fixtures"),
        ignore = "needs `--features test-fixtures` (botho ledger fixture seeding)"
    )]
    fn prepare_v2_payout_spend_passes_ledger_verification() {
        #[cfg(feature = "test-fixtures")]
        {
            use botho::{
                ledger::{ChainState, Ledger, UtxoSnapshot},
                transaction::{TxOutput, Utxo, UtxoId},
            };
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let (value, _) = v2_payout_request(dir.path());
            let blocks: Vec<BlockOutputs> =
                serde_json::from_value(value["blocks"].clone()).unwrap();
            let utxos = blocks
                .iter()
                .flat_map(|block| {
                    block.outputs.iter().map(|o| {
                        let key =
                            |h: &str| -> [u8; 32] { hex::decode(h).unwrap().try_into().unwrap() };
                        Utxo {
                            id: UtxoId::new(key(&o.tx_hash), o.output_index),
                            output: TxOutput {
                                amount: u64::from_le_bytes(
                                    hex::decode(&o.amount_commitment)
                                        .unwrap()
                                        .try_into()
                                        .unwrap(),
                                ),
                                target_key: key(&o.target_key),
                                public_key: key(&o.public_key),
                                e_memo: None,
                                cluster_tags: Default::default(),
                                kem_ciphertext: o
                                    .kem_ciphertext
                                    .as_ref()
                                    .map(|k| hex::decode(k).unwrap()),
                            },
                            created_at: block.height,
                        }
                    })
                })
                .collect();
            let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
            let snapshot = UtxoSnapshot::new(
                120,
                [0; 32],
                ChainState {
                    height: 120,
                    ..Default::default()
                },
                utxos,
                vec![],
                vec![],
            )
            .unwrap();
            ledger.seed_fixture_snapshot_unvalidated(&snapshot).unwrap();
            execute(serde_json::from_value(value).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("signed.bin")).unwrap()).unwrap();
            ledger.verify_transaction(&tx).unwrap();
        }
    }

    /// #1937: a full 16-output grant batch (15 grants plus change) passes the
    /// node's relay admission (`Mempool::add_tx`: structure incl. the
    /// `MAX_OUTPUTS` cap, tag shape, ring members, fee), the ledger's
    /// key-image and CLSAG checks, and the consensus fee floor.
    #[cfg(feature = "pq")]
    #[test]
    #[cfg_attr(
        not(feature = "test-fixtures"),
        ignore = "needs `--features test-fixtures` (botho ledger fixture seeding)"
    )]
    fn prepare_grants_sixteen_outputs_pass_node_validation() {
        #[cfg(feature = "test-fixtures")]
        {
            use botho::{
                ledger::{ChainState, Ledger, UtxoSnapshot},
                transaction::{TxOutput, Utxo, UtxoId},
            };
            for inputs in [1, 2] {
                let dir = tempfile::tempdir().unwrap();
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
                let value = grants_fixture(dir.path(), inputs, MAX_GRANT_OUTPUTS);
                let blocks: Vec<BlockOutputs> =
                    serde_json::from_value(value["blocks"].clone()).unwrap();
                let key = |h: &str| -> [u8; 32] { hex::decode(h).unwrap().try_into().unwrap() };
                let utxos = blocks
                    .iter()
                    .flat_map(|block| {
                        block.outputs.iter().map(|o| Utxo {
                            id: UtxoId::new(key(&o.tx_hash), o.output_index),
                            output: TxOutput {
                                amount: u64::from_le_bytes(
                                    hex::decode(&o.amount_commitment)
                                        .unwrap()
                                        .try_into()
                                        .unwrap(),
                                ),
                                target_key: key(&o.target_key),
                                public_key: key(&o.public_key),
                                e_memo: None,
                                cluster_tags: Default::default(),
                                kem_ciphertext: o
                                    .kem_ciphertext
                                    .as_ref()
                                    .map(|k| hex::decode(k).unwrap()),
                            },
                            created_at: block.height,
                        })
                    })
                    .collect();
                let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
                let snapshot = UtxoSnapshot::new(
                    120,
                    [0; 32],
                    ChainState {
                        height: 120,
                        ..Default::default()
                    },
                    utxos,
                    vec![],
                    vec![],
                )
                .unwrap();
                ledger.seed_fixture_snapshot_unvalidated(&snapshot).unwrap();
                let prepared = execute(serde_json::from_value(value).unwrap()).unwrap();
                let bytes = fs::read(dir.path().join("grants.bin")).unwrap();
                let tx: Transaction = bincode::deserialize(&bytes).unwrap();
                assert_eq!(tx.outputs.len() as u64, bth_transaction_types::MAX_OUTPUTS);
                assert_eq!(tx.inputs.len(), inputs);
                tx.is_valid_structure().unwrap();
                botho::mempool::Mempool::new()
                    .add_tx(tx.clone(), &ledger)
                    .unwrap();
                ledger.verify_transaction(&tx).unwrap();
                let floor = ledger.consensus_fee_floor(&tx, 121).unwrap();
                assert!(tx.fee >= floor, "fee {} below floor {floor}", tx.fee);
                assert_eq!(prepared["fee"], tx.fee);
                assert_eq!(
                    tx.outputs.iter().map(|o| o.amount).sum::<u64>() + tx.fee,
                    inputs as u64 * 20_000_000_000
                );
            }
        }
    }

    #[test]
    fn prepare_fee_tiers_are_signed_and_dust_is_reported_exactly() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let request = prepare_fixture(dir.path());
        // Missing multiplier retains the legacy tier; explicit tiers affect
        // the serialized transaction, not just response metadata.
        for multiplier in [1u64, 2, 4] {
            let mut value = request.clone();
            if multiplier != 1 {
                value["fee_multiplier"] = json!(multiplier);
            }
            let artifact = dir.path().join(format!("tier-{multiplier}.bin"));
            value["artifact"] = json!(artifact);
            let prepared = execute(serde_json::from_value(value).unwrap()).unwrap();
            assert_eq!(prepared["baseline_fee"], MIN_TX_FEE);
            assert_eq!(prepared["fee_multiplier"], multiplier);
            assert_eq!(prepared["fee"], MIN_TX_FEE * multiplier);
            let inspected = inspect(&fs::read(&artifact).unwrap()).unwrap();
            assert_eq!(inspected["fee"], prepared["fee"]);
            assert_eq!(inspected["hash"], prepared["hash"]);
            let output_sum: u64 = inspected["outputs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["amount"].as_u64().unwrap())
                .sum();
            assert_eq!(
                output_sum + inspected["fee"].as_u64().unwrap(),
                20_000_000_000
            );
        }
        let mut increased_base = request.clone();
        increased_base["base_rate"] = json!(100_000);
        increased_base["fee_multiplier"] = json!(2);
        increased_base["artifact"] = json!(dir.path().join("increased-base.bin"));
        let prepared = execute(serde_json::from_value(increased_base).unwrap()).unwrap();
        let baseline = prepared["baseline_fee"].as_u64().unwrap();
        assert!(baseline > MIN_TX_FEE);
        assert_eq!(prepared["fee"], baseline * 2);

        let mut insufficient = request.clone();
        insufficient["amount"] = json!(20_000_000_000u64 - MIN_TX_FEE);
        insufficient["fee_multiplier"] = json!(2);
        assert!(execute(serde_json::from_value(insufficient).unwrap())
            .unwrap_err()
            .to_string()
            .contains("insufficient funds"));
        assert!(!dir.path().join("signed.bin").exists());

        let mut dust = request.clone();
        dust["fee_multiplier"] = json!(2);
        dust["amount"] = json!(20_000_000_000u64 - 2 * MIN_TX_FEE - (DUST_THRESHOLD - 1));
        dust["artifact"] = json!(dir.path().join("dust.bin"));
        let prepared = execute(serde_json::from_value(dust).unwrap()).unwrap();
        assert_eq!(prepared["baseline_fee"], MIN_TX_FEE);
        assert_eq!(prepared["fee_multiplier"], 2);
        assert_eq!(prepared["fee"], 2 * MIN_TX_FEE + DUST_THRESHOLD - 1);
        assert_eq!(prepared["outputs"].as_array().unwrap().len(), 1);

        // A fee at the bound plus absorbed dust change exceeds it. The input
        // must exceed MAX_FEE; the node quote (`min_fee`, #2001) sets the
        // baseline to exactly the bound.
        let big = tempfile::tempdir().unwrap();
        fs::set_permissions(big.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut over_cap_dust = prepare_amount_fixture(big.path(), 1, 2 * MAX_FEE);
        over_cap_dust["min_fee"] = json!(MAX_FEE);
        over_cap_dust["amount"] = json!(MAX_FEE - 1);
        let error = execute(serde_json::from_value(over_cap_dust).unwrap()).unwrap_err();
        assert!(
            error.to_string().contains("fee outside program bounds"),
            "{error:#}"
        );
        assert!(!big.path().join("signed.bin").exists());
        assert!(!big.path().join("signed.partial").exists());

        let mut excessive = request;
        excessive["base_rate"] = json!(u64::MAX);
        excessive["fee_multiplier"] = json!(4);
        assert!(execute(serde_json::from_value(excessive).unwrap())
            .unwrap_err()
            .to_string()
            .contains("program bound"));
        assert!(!dir.path().join("signed.bin").exists());
        assert!(!dir.path().join("signed.partial").exists());
    }

    #[test]
    fn prepare_fee_multiplier_rejects_invalid_json_types_and_values() {
        let mut request = json!({"operation":"prepare","wallet":"unused","blocks":[],
            "height":0,"selected":[],"spent":[],"reserved":[],"recipient":"unused",
            "allowed_recipients":[],"amount":1,"base_rate":1,"artifact":"unused"});
        for multiplier in [json!(1), json!(2), json!(4)] {
            request["fee_multiplier"] = multiplier;
            assert!(serde_json::from_value::<Request>(request.clone()).is_ok());
        }
        for invalid in [
            json!(0),
            json!(3),
            json!(5),
            json!(-1),
            json!(1.0),
            json!(true),
            json!(null),
            json!("2"),
            json!(u64::MAX),
        ] {
            request["fee_multiplier"] = invalid.clone();
            assert!(
                serde_json::from_value::<Request>(request.clone()).is_err(),
                "accepted {invalid}"
            );
        }
    }

    #[test]
    fn request_reader_enforces_inclusive_boundary_and_bounded_read() {
        use std::io::Cursor;
        assert_eq!(read_bounded_input(&b"1234567"[..], 8).unwrap().len(), 7);
        assert_eq!(read_bounded_input(&b"12345678"[..], 8).unwrap().len(), 8);
        let mut oversized = Cursor::new(b"123456789more unread bytes");
        assert!(read_bounded_input(&mut oversized, 8)
            .unwrap_err()
            .to_string()
            .contains("request exceeds byte limit"));
        assert_eq!(oversized.position(), 9);
    }

    #[test]
    fn request_reader_accepts_history_sized_payload_above_old_limit() {
        let json = br#"{"operation":"scan","wallet":"unused","blocks":[]}"#;
        let mut input = vec![b' '; 33 * 1024 * 1024];
        input[..json.len()].copy_from_slice(json);
        assert!(matches!(
            read_request(input.as_slice()).unwrap(),
            Request::Scan { .. }
        ));
    }

    #[test]
    fn request_reader_preserves_json_validation_and_io_errors() {
        assert!(read_request(&b"not json"[..]).is_err());
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("reader failed"))
            }
        }
        assert!(read_request(Broken)
            .err()
            .unwrap()
            .to_string()
            .contains("reader failed"));
    }
    #[test]
    fn protected_publication_never_overwrites_or_accepts_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("signed.bin");
        publish(&path, b"first").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(publish(&path, b"second").is_err());
        assert_eq!(fs::read(path).unwrap(), b"first");
        let unfinished = dir.path().join("unfinished.bin");
        fs::write(unfinished.with_extension("partial"), b"truncated").unwrap();
        assert!(publish(&unfinished, b"replacement").is_err());
        assert!(!unfinished.exists());
    }
    #[test]
    fn key_permissions_and_symlinks_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("wallet.mnemonic");
        let keys = WalletKeys::generate().unwrap();
        publish(&path, keys.mnemonic_phrase().as_bytes()).unwrap();
        assert!(read_keys(&path).is_ok());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_keys(&link).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_keys(&path).is_err());
    }

    /// Recompute the node's exact `Ledger::consensus_fee_floor(tx,
    /// block_height)` over `tx` and `blocks` using `bth_cluster_tax`
    /// (`resolve_fee_floor`, `ring_elapsed_quantile`, and
    /// `consensus_fee_model`).
    fn node_consensus_floor_for_tx(
        tx: &Transaction,
        blocks: &[BlockOutputs],
        block_height: u64,
    ) -> u64 {
        use bth_cluster_tax::{
            consensus_fee::CONSENSUS_RING_AGE_QUANTILE_BPS, consensus_fee_model, resolve_fee_floor,
            ring_elapsed_quantile, ClaimedClass, ConsensusFeeInputs, ConsensusFeeParams,
            FeeModelMode, FloorOutput, SpendRing, TagPair,
        };

        let pricing = HistoryPricing::from_blocks(blocks).unwrap();
        let out_tag_vecs: Vec<Vec<TagPair>> = tx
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
        let floor_outputs: Vec<FloorOutput<'_>> = tx
            .outputs
            .iter()
            .zip(&out_tag_vecs)
            .map(|(o, tags)| FloorOutput {
                amount: o.amount,
                tags,
            })
            .collect();

        let mut ring_age_members = Vec::new();
        let mut ring_tag_vecs: Vec<Vec<(u64, Vec<TagPair>)>> = Vec::new();
        for input in tx.inputs.clsag() {
            let mut members = Vec::with_capacity(input.ring.len());
            for member in &input.ring {
                let meta = pricing
                    .utxos_by_target
                    .get(&member.target_key)
                    .expect("ring member resolves in canonical history");
                ring_age_members.push((meta.amount, meta.created_at));
                members.push((meta.amount, meta.tags.tags.clone()));
            }
            ring_tag_vecs.push(members);
        }
        let ring_views: Vec<Vec<(u64, &[TagPair])>> = ring_tag_vecs
            .iter()
            .map(|members| {
                members
                    .iter()
                    .map(|(amt, tags)| (*amt, tags.as_slice()))
                    .collect()
            })
            .collect();
        let spend_rings: Vec<SpendRing<'_>> = tx
            .inputs
            .clsag()
            .iter()
            .zip(&ring_views)
            .map(|(inp, members)| SpendRing {
                pseudo_amount: inp.pseudo_output_amount,
                members,
            })
            .collect();

        let resolved = resolve_fee_floor(
            &floor_outputs,
            &spend_rings,
            &|cid| pricing.wealth_of(cid),
            &|cid| pricing.is_import(cid),
        );
        let elapsed = ring_elapsed_quantile(
            &ring_age_members,
            block_height,
            CONSENSUS_RING_AGE_QUANTILE_BPS,
        );
        let output_sum = tx
            .outputs
            .iter()
            .fold(0u64, |acc, o| acc.saturating_add(o.amount));

        consensus_fee_model(
            &ConsensusFeeInputs {
                size: tx.estimate_size(),
                n_out: tx.outputs.len(),
                n_memo: tx.outputs.iter().filter(|o| o.has_memo()).count(),
                claimed: ClaimedClass::Wealth(resolved.claimed_wealth),
                floor: resolved.floor,
                elapsed,
                height: block_height,
                output_sum,
            },
            &ConsensusFeeParams::mainnet(FeeModelMode::ConsensusOnly),
        )
    }

    /// Build a `prepare` fixture with customizable creation height, tip height,
    /// real/decoy cluster tags, decoy amounts, and optional extra anchor block
    /// establishing global cluster wealth (#1935).
    #[allow(clippy::too_many_arguments)]
    fn tagged_prepare_fixture(
        dir: &Path,
        created_at: u64,
        tip_height: u64,
        input_amount: u64,
        spend_amount: u64,
        real_tags: Vec<[u64; 2]>,
        decoy_specs: Vec<(u64, Vec<[u64; 2]>)>,
        anchor_block: Option<(u64, u64, Vec<[u64; 2]>)>,
    ) -> Value {
        use bth_transaction_clsag::TxOutput;
        use bth_transaction_types::{ClusterId, ClusterTagEntry, ClusterTagVector};

        assert_eq!(decoy_specs.len(), MIN_RING_SIZE - 1);
        let keys = WalletKeys::from_mnemonic("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art").unwrap();
        let sink = WalletKeys::from_mnemonic("legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title").unwrap();
        let wallet = dir.join("wallet.mnemonic");
        if !wallet.exists() {
            publish(&wallet, keys.mnemonic_phrase().as_bytes()).unwrap();
        }

        let to_vector = |pairs: &[[u64; 2]]| ClusterTagVector {
            entries: pairs
                .iter()
                .map(|&[id, weight]| ClusterTagEntry {
                    cluster_id: ClusterId(id),
                    weight: weight as u32,
                })
                .collect(),
            decay_state: None,
        };

        let mut blocks_json = Vec::new();
        if let Some((anchor_h, anchor_amt, anchor_tags)) = anchor_block {
            let out = TxOutput::new_hybrid_to_address(
                anchor_amt,
                &sink.public_address(),
                0,
                None,
                to_vector(&anchor_tags),
            )
            .unwrap();
            blocks_json.push(json!({
                "height": anchor_h,
                "outputs": [{
                    "txHash": hex::encode([0x55u8; 32]),
                    "outputIndex": 0,
                    "targetKey": hex::encode(out.target_key),
                    "publicKey": hex::encode(out.public_key),
                    "amountCommitment": hex::encode(out.amount.to_le_bytes()),
                    "clusterTags": anchor_tags,
                    "kemCiphertext": out.kem_ciphertext.map(hex::encode),
                }],
            }));
        }

        let mut outputs = Vec::with_capacity(MIN_RING_SIZE);
        let real_out = TxOutput::new_hybrid_to_address(
            input_amount,
            &keys.public_address(),
            0,
            None,
            to_vector(&real_tags),
        )
        .unwrap();
        outputs.push(json!({
            "txHash": hex::encode([9u8; 32]),
            "outputIndex": 0,
            "targetKey": hex::encode(real_out.target_key),
            "publicKey": hex::encode(real_out.public_key),
            "amountCommitment": hex::encode(real_out.amount.to_le_bytes()),
            "clusterTags": real_tags,
            "kemCiphertext": real_out.kem_ciphertext.map(hex::encode),
        }));

        for (idx, (decoy_amt, decoy_tags)) in decoy_specs.into_iter().enumerate() {
            let out = TxOutput::new_hybrid_to_address(
                decoy_amt,
                &sink.public_address(),
                (idx + 1) as u32,
                None,
                to_vector(&decoy_tags),
            )
            .unwrap();
            outputs.push(json!({
                "txHash": hex::encode([9u8; 32]),
                "outputIndex": idx + 1,
                "targetKey": hex::encode(out.target_key),
                "publicKey": hex::encode(out.public_key),
                "amountCommitment": hex::encode(out.amount.to_le_bytes()),
                "clusterTags": decoy_tags,
                "kemCiphertext": out.kem_ciphertext.map(hex::encode),
            }));
        }
        blocks_json.push(json!({ "height": created_at, "outputs": outputs }));

        let blocks = Value::Array(blocks_json);
        let parsed_blocks: Vec<BlockOutputs> = serde_json::from_value(blocks.clone()).unwrap();
        let owned = scan(&keys, &parsed_blocks).unwrap();
        assert_eq!(owned.len(), 1);
        let recipient = sink.public_address_string(Network::Testnet).unwrap();
        json!({
            "operation": "prepare",
            "wallet": wallet,
            "blocks": blocks,
            "height": tip_height,
            "selected": [owned[0].id],
            "spent": [{"keyImage": owned[0].key_image, "spent": false, "pending": false, "spentHeight": null}],
            "reserved": [],
            "recipient": recipient,
            "allowed_recipients": [recipient],
            "amount": spend_amount,
            "base_rate": 1,
            "artifact": dir.join("signed.bin"),
        })
    }

    /// #1935 differential test: `stress::execute` (`Prepare` and
    /// `PrepareGrants`) matches
    /// `FeeEstimator::estimate_fee_at_height_with_imports` and satisfies
    /// `Ledger::consensus_fee_floor` across:
    /// - epoch-0 (`height < 6,307,200`) exit-reset charge on wealthy coin hops,
    /// - epoch-0 `amount_matched_ring_floor_factor` (#1686) with non-matching
    ///   high-value background decoys proving dilution immunity,
    /// - epoch-0 ADR-0007 bridge-import floor (#1687),
    /// - the epoch-0 -> epoch-1 halving cliff (`tip = 6,307,190`, where `tip +
    ///   1 + FEE_HEADROOM_BLOCKS` crosses `6,307,200`), and
    /// - post-holiday (`height >= 6,307,200`) 200 bps holding demurrage.
    #[test]
    fn stress_signer_fee_differential_across_epochs_ring_floors_and_imports() {
        use crate::fee_estimation::FEE_HEADROOM_BLOCKS;
        use bth_cluster_tax::{import_cluster_id_for_height, settle_fee, TAG_WEIGHT_SCALE};

        const BTH: u64 = 1_000_000_000_000;
        let wealthy_cluster = 42u64;
        let full_weight = TAG_WEIGHT_SCALE as u64;
        let anchor_10m = Some((1u64, 10_000_000 * BTH, vec![[wealthy_cluster, full_weight]]));

        // 1. Epoch-0 wealthy hop (`height = 1,000 < 6,307,200`): holding
        // demurrage is 0, but wallet 5% decay triggers a nonzero exit charge.
        {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let decoys = vec![(10 * BTH, vec![[wealthy_cluster, full_weight]]); MIN_RING_SIZE - 1];
            let mut req = tagged_prepare_fixture(
                dir.path(),
                100,
                1_000,
                10 * BTH,
                4 * BTH,
                vec![[wealthy_cluster, full_weight]],
                decoys,
                anchor_10m.clone(),
            );
            req["artifact"] = json!(dir.path().join("epoch0-hop.bin"));
            let blocks: Vec<BlockOutputs> = serde_json::from_value(req["blocks"].clone()).unwrap();
            let prepared = execute(serde_json::from_value(req).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("epoch0-hop.bin")).unwrap())
                    .unwrap();
            let floor_next = node_consensus_floor_for_tx(&tx, &blocks, 1_001);
            let floor_headroom =
                node_consensus_floor_for_tx(&tx, &blocks, 1_001 + FEE_HEADROOM_BLOCKS);
            assert!(
                floor_next > MIN_TX_FEE,
                "epoch-0 exit-reset floor {floor_next} must exceed MIN_TX_FEE"
            );
            assert_eq!(
                tx.fee,
                settle_fee(floor_next).max(floor_headroom.max(MIN_TX_FEE))
            );
            assert_eq!(prepared["baseline_fee"], json!(tx.fee));
        }

        // 2. Epoch-0 `amount_matched_ring_floor_factor` (#1686): real input is
        // anonymous (1x), one amount-matched 2 BTH decoy sits in the 10M BTH
        // cluster, and 18 huge 500,000 BTH background decoys attempt to dilute
        // the ring centroid. Protocol 10 ignores non-matching decoys and takes
        // the max across amount-matched candidates.
        {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let mut decoys = vec![(500_000 * BTH, vec![]); MIN_RING_SIZE - 2];
            decoys.push((2 * BTH, vec![[wealthy_cluster, full_weight]]));
            let mut req = tagged_prepare_fixture(
                dir.path(),
                100,
                1_000,
                2 * BTH,
                BTH,
                vec![],
                decoys,
                anchor_10m.clone(),
            );
            req["artifact"] = json!(dir.path().join("epoch0-ring-floor.bin"));
            let blocks: Vec<BlockOutputs> = serde_json::from_value(req["blocks"].clone()).unwrap();
            let prepared = execute(serde_json::from_value(req).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("epoch0-ring-floor.bin")).unwrap())
                    .unwrap();
            let floor_next = node_consensus_floor_for_tx(&tx, &blocks, 1_001);
            assert!(
                floor_next > 100 * MIN_TX_FEE,
                "amount-matched wealthy decoy must enforce full exit floor without dilution: {floor_next}"
            );
            assert!(tx.fee >= floor_next);
            assert_eq!(prepared["fee"], json!(tx.fee));

            // Old demurrage/floor-blind estimator would return MIN_TX_FEE.
            let empty_tags = StoredTags::default();
            let blind_fee = FeeEstimator::with_base_rate(1)
                .estimate_fee(&[(2 * BTH, &empty_tags)], 2)
                .total_fee
                .max(MIN_TX_FEE);
            assert_eq!(blind_fee, MIN_TX_FEE);
            assert!(blind_fee < floor_next);
        }

        // 3. Epoch-0 ADR-0007 bridge-import floor (#1687): an input created at
        // height 17,280 tagged to `import_cluster_id_for_height(17_280)` triggers
        // `BRIDGE_IMPORT_FACTOR_FLOOR` (1.5x) even with modest raw wealth.
        {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let import_height = 17_280u64;
            let import_id = import_cluster_id_for_height(import_height).0;
            let decoys = vec![(100 * BTH, vec![]); MIN_RING_SIZE - 1];
            let mut req = tagged_prepare_fixture(
                dir.path(),
                import_height,
                20_000,
                100 * BTH,
                40 * BTH,
                vec![[import_id, full_weight]],
                decoys,
                None,
            );
            req["artifact"] = json!(dir.path().join("epoch0-import.bin"));
            let blocks: Vec<BlockOutputs> = serde_json::from_value(req["blocks"].clone()).unwrap();
            let prepared = execute(serde_json::from_value(req).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("epoch0-import.bin")).unwrap())
                    .unwrap();
            let floor_next = node_consensus_floor_for_tx(&tx, &blocks, 20_001);
            assert!(
                floor_next > MIN_TX_FEE,
                "ADR-0007 bridge-import floor must raise fee above MIN_TX_FEE: {floor_next}"
            );
            assert!(tx.fee >= floor_next);
            assert_eq!(prepared["fee"], json!(tx.fee));
        }

        // 4. Halving-cliff headroom (`tip = 6,307,190`): `tip + 1 = 6,307,191`
        // is still in the epoch-0 demurrage holiday, while `tip + 1 +
        // FEE_HEADROOM_BLOCKS = 6,307,207` crosses `6,307,200` into 200 bps
        // holding demurrage over ~1 year of elapsed coin age.
        {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let decoys = vec![(10 * BTH, vec![[wealthy_cluster, full_weight]]); MIN_RING_SIZE - 1];
            let mut req = tagged_prepare_fixture(
                dir.path(),
                100,
                6_307_190,
                10 * BTH,
                4 * BTH,
                vec![[wealthy_cluster, full_weight]],
                decoys,
                anchor_10m,
            );
            req["artifact"] = json!(dir.path().join("halving-cliff.bin"));
            let blocks: Vec<BlockOutputs> = serde_json::from_value(req["blocks"].clone()).unwrap();
            execute(serde_json::from_value(req).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("halving-cliff.bin")).unwrap())
                    .unwrap();
            let floor_next = node_consensus_floor_for_tx(&tx, &blocks, 6_307_191);
            let floor_headroom =
                node_consensus_floor_for_tx(&tx, &blocks, 6_307_191 + FEE_HEADROOM_BLOCKS);
            assert!(
                floor_headroom > floor_next * 10,
                "holding demurrage activation across headroom window must dominate: {floor_headroom} vs {floor_next}"
            );
            assert!(
                tx.fee >= floor_headroom,
                "signed fee {} below headroom floor {}",
                tx.fee,
                floor_headroom
            );
        }
    }

    /// #1935 acceptance: sign real transfers (`Prepare` with tiers 1 & 2 and
    /// `PrepareGrants`) at a post-holiday height (`height = 8,000,000 >=
    /// 6,307,200`, nonzero 200 bps holding demurrage), verify CLSAG ring
    /// signatures and transaction structure, prove the signed fee covers the
    /// node's consensus fee floor across `[height + 1, height + 1 +
    /// FEE_HEADROOM_BLOCKS]`, and prove the old demurrage-blind estimate would
    /// be rejected below the consensus floor.
    #[test]
    fn prepare_post_holiday_signed_transfer_passes_clsag_and_consensus_fee_floor() {
        use crate::fee_estimation::FEE_HEADROOM_BLOCKS;
        use bth_cluster_tax::{mainnet_monetary_policy, settle_fee, TAG_WEIGHT_SCALE};

        const BTH: u64 = 1_000_000_000_000;
        let tip_height = 8_000_000u64;
        let created_at = 6_000_000u64;
        let policy = mainnet_monetary_policy();
        assert_eq!(policy.demurrage_rate_bps(tip_height + 1), 200);

        let cluster = 77u64;
        let full_weight = TAG_WEIGHT_SCALE as u64;
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

        let decoys = vec![(50 * BTH, vec![[cluster, full_weight]]); MIN_RING_SIZE - 1];
        let base_req = tagged_prepare_fixture(
            dir.path(),
            created_at,
            tip_height,
            50 * BTH,
            20 * BTH,
            vec![[cluster, full_weight]],
            decoys,
            Some((1_000, 10_000_000 * BTH, vec![[cluster, full_weight]])),
        );
        let blocks: Vec<BlockOutputs> = serde_json::from_value(base_req["blocks"].clone()).unwrap();

        // Old demurrage-blind estimator (`FeeEstimator::estimate_fee`) ignores
        // height, ring age, and global cluster wealth.
        let full_stored = StoredTags {
            tags: vec![(cluster, TAG_WEIGHT_SCALE)],
        };
        let old_blind_fee = FeeEstimator::with_base_rate(1)
            .estimate_fee(&[(50 * BTH, &full_stored)], 2)
            .total_fee
            .max(MIN_TX_FEE);
        assert_eq!(old_blind_fee, MIN_TX_FEE);

        let mut tier1_baseline = 0u64;
        for multiplier in [1u64, 2] {
            let mut req = base_req.clone();
            req["fee_multiplier"] = json!(multiplier);
            let artifact = dir
                .path()
                .join(format!("post-holiday-tier{multiplier}.bin"));
            req["artifact"] = json!(artifact);
            let prepared = execute(serde_json::from_value(req).unwrap()).unwrap();
            let bytes = fs::read(&artifact).unwrap();
            let inspected = inspect(&bytes).unwrap();
            assert_eq!(inspected["fee"], prepared["fee"]);

            let tx: Transaction = bincode::deserialize(&bytes).unwrap();
            tx.is_valid_structure().unwrap();
            tx.verify_ring_signatures().unwrap();

            let floor_next = node_consensus_floor_for_tx(&tx, &blocks, tip_height + 1);
            let floor_headroom =
                node_consensus_floor_for_tx(&tx, &blocks, tip_height + 1 + FEE_HEADROOM_BLOCKS);
            assert!(floor_headroom > floor_next);
            assert!(
                old_blind_fee < floor_next,
                "old demurrage-blind fee {old_blind_fee} must be strictly below post-holiday consensus floor {floor_next}"
            );
            assert!(
                tx.fee >= floor_headroom,
                "tier {multiplier} fee {} below headroom floor {}",
                tx.fee,
                floor_headroom
            );
            if multiplier == 1 {
                tier1_baseline = prepared["baseline_fee"].as_u64().unwrap();
                assert_eq!(
                    tx.fee,
                    settle_fee(floor_next).max(floor_headroom.max(MIN_TX_FEE))
                );
            } else {
                assert!(tx.fee >= tier1_baseline);
                assert_eq!(
                    prepared["fee"].as_u64().unwrap(),
                    prepared["baseline_fee"].as_u64().unwrap() * multiplier
                );
            }
        }

        // Also verify `PrepareGrants` at the same post-holiday height prices
        // multi-output holding demurrage and passes full CLSAG + structure checks.
        let mut grants_req = base_req;
        let recipient = grants_req["recipient"].clone();
        let obj = grants_req.as_object_mut().unwrap();
        obj.remove("recipient");
        obj.remove("amount");
        obj.insert("operation".into(), json!("prepare_grants"));
        obj.insert(
            "outputs".into(),
            json!([
                {"recipient": recipient, "amount": 5 * BTH},
                {"recipient": recipient, "amount": 6 * BTH},
                {"recipient": recipient, "amount": 7 * BTH}
            ]),
        );
        let grants_artifact = dir.path().join("post-holiday-grants.bin");
        obj.insert("artifact".into(), json!(grants_artifact));
        let prepared_grants = execute(serde_json::from_value(grants_req).unwrap()).unwrap();
        let grants_bytes = fs::read(&grants_artifact).unwrap();
        inspect_grants(&grants_bytes).unwrap();
        let grants_tx: Transaction = bincode::deserialize(&grants_bytes).unwrap();
        grants_tx.is_valid_structure().unwrap();
        grants_tx.verify_ring_signatures().unwrap();
        let grants_floor_headroom =
            node_consensus_floor_for_tx(&grants_tx, &blocks, tip_height + 1 + FEE_HEADROOM_BLOCKS);
        assert!(grants_tx.fee >= grants_floor_headroom);
        assert!(old_blind_fee < grants_floor_headroom);
        assert_eq!(prepared_grants["fee"], json!(grants_tx.fee));
    }

    /// Cross-check against a real `botho::ledger::Ledger` and
    /// `botho::rpc::quote_draft_fee` at `height = 8,000,000` (`>= 6,307,200`).
    #[cfg(feature = "pq")]
    #[test]
    #[cfg_attr(
        not(feature = "test-fixtures"),
        ignore = "needs `--features test-fixtures` (botho ledger fixture seeding)"
    )]
    fn prepare_post_holiday_transfer_passes_real_ledger_fee_floor() {
        #[cfg(feature = "test-fixtures")]
        {
            use crate::fee_estimation::{next_fee_pass, DraftFeeQuote, FEE_HEADROOM_BLOCKS};
            use botho::{
                ledger::{ChainState, Ledger, UtxoSnapshot},
                transaction::{TxOutput, Utxo, UtxoId},
            };
            use bth_cluster_tax::TAG_WEIGHT_SCALE;
            use bth_transaction_types::{ClusterId, ClusterTagEntry, ClusterTagVector};

            const BTH: u64 = 1_000_000_000_000;
            let tip_height = 8_000_000u64;
            let cluster = 91u64;
            let full_weight = TAG_WEIGHT_SCALE as u64;
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

            let decoys = vec![(50 * BTH, vec![[cluster, full_weight]]); MIN_RING_SIZE - 1];
            let req = tagged_prepare_fixture(
                dir.path(),
                6_000_000,
                tip_height,
                50 * BTH,
                20 * BTH,
                vec![[cluster, full_weight]],
                decoys,
                Some((1_000, 10_000_000 * BTH, vec![[cluster, full_weight]])),
            );
            let blocks: Vec<BlockOutputs> = serde_json::from_value(req["blocks"].clone()).unwrap();
            let key = |h: &str| -> [u8; 32] { hex::decode(h).unwrap().try_into().unwrap() };
            let utxos: Vec<Utxo> = blocks
                .iter()
                .flat_map(|block| {
                    block.outputs.iter().map(move |o| Utxo {
                        id: UtxoId::new(key(&o.tx_hash), o.output_index),
                        output: TxOutput {
                            amount: u64::from_le_bytes(
                                hex::decode(&o.amount_commitment)
                                    .unwrap()
                                    .try_into()
                                    .unwrap(),
                            ),
                            target_key: key(&o.target_key),
                            public_key: key(&o.public_key),
                            e_memo: None,
                            cluster_tags: ClusterTagVector {
                                entries: o
                                    .cluster_tags
                                    .iter()
                                    .map(|&[id, w]| ClusterTagEntry {
                                        cluster_id: ClusterId(id),
                                        weight: w as u32,
                                    })
                                    .collect(),
                                decay_state: None,
                            },
                            kem_ciphertext: o
                                .kem_ciphertext
                                .as_ref()
                                .map(|k| hex::decode(k).unwrap()),
                        },
                        created_at: block.height,
                    })
                })
                .collect();

            let ledger = Ledger::open(&dir.path().join("ledger")).unwrap();
            let snapshot = UtxoSnapshot::new(
                tip_height,
                [0; 32],
                ChainState {
                    height: tip_height,
                    ..Default::default()
                },
                utxos,
                vec![],
                vec![],
            )
            .unwrap();
            ledger.seed_fixture_snapshot_unvalidated(&snapshot).unwrap();
            ledger.rebuild_cluster_wealth_index().unwrap();

            execute(serde_json::from_value(req).unwrap()).unwrap();
            let tx: Transaction =
                bincode::deserialize(&fs::read(dir.path().join("signed.bin")).unwrap()).unwrap();
            ledger.verify_transaction(&tx).unwrap();

            let ledger_floor_next = ledger.consensus_fee_floor(&tx, tip_height + 1).unwrap();
            let ledger_floor_headroom = ledger
                .consensus_fee_floor(&tx, tip_height + 1 + FEE_HEADROOM_BLOCKS)
                .unwrap();
            assert_eq!(
                ledger_floor_next,
                node_consensus_floor_for_tx(&tx, &blocks, tip_height + 1)
            );
            assert_eq!(
                ledger_floor_headroom,
                node_consensus_floor_for_tx(&tx, &blocks, tip_height + 1 + FEE_HEADROOM_BLOCKS)
            );
            assert!(tx.fee >= ledger_floor_headroom);
            assert!(MIN_TX_FEE < ledger_floor_next);

            let node_quote = botho::rpc::quote_draft_fee(&ledger, &tx, 1).unwrap();
            let wallet_quote = DraftFeeQuote {
                minimum_fee: node_quote.minimum_fee,
                consensus_fee_floor: node_quote.consensus_floor,
                relay_fee_floor: node_quote.relay_floor,
                settle_fee: node_quote.settle_fee,
                resign_fee: node_quote.resign_fee,
            };
            assert_eq!(
                next_fee_pass(tx.fee, &wallet_quote),
                None,
                "pass-0 offline estimate must settle against the real node's post-holiday quote"
            );
        }
    }
}
