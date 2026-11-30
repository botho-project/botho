//! Send transaction command

use anyhow::{anyhow, ensure, Context, Result};
use std::path::Path;

use crate::{
    discovery::NodeDiscovery,
    fee_estimation::{format_fee_estimate, FeeEstimator, PendingChangeTags, StoredTags},
    keys::WalletKeys,
    rpc_pool::RpcPool,
    storage::EncryptedWallet,
    transaction::{
        apply_pending_change_tags, format_amount, format_balance, parse_amount, to_tx_hex,
        wallet_balance_snapshot_in_range, OwnedUtxo, TransactionBuilder, DUST_THRESHOLD,
        MIN_TX_FEE, PICOCREDITS_PER_CAD,
    },
};

use super::{
    decrypt_wallet_with_rate_limiting, print_error, print_success, print_warning, prompt_confirm,
};

/// Optional sender-selected ceiling on the signed network fee.
#[derive(clap::Args)]
pub struct FeeLimit {
    /// Maximum fee for this payment in BTH, inclusive
    #[arg(long, value_name = "BTH", value_parser = parse_amount)]
    max_fee: Option<u64>,
}

impl FeeLimit {
    pub(super) fn check(&self, actual_fee: u64) -> Result<()> {
        if let Some(max_fee) = self.max_fee {
            anyhow::ensure!(
                actual_fee <= max_fee,
                "Payment fee {} exceeds --max-fee {}",
                format_amount(actual_fee),
                format_amount(max_fee)
            );
        }
        Ok(())
    }
}

/// Run the send command
pub async fn run(
    wallet_path: &Path,
    address: &str,
    amount: impl ToString,
    skip_confirm: bool,
    quantum_private: bool,
    fee_limit: FeeLimit,
) -> Result<()> {
    // Handle deprecated quantum-private flag (per ADR-0001)
    if quantum_private {
        print_error("The --quantum-private flag has been removed per ADR-0001.");
        println!();
        println!("Post-quantum ring signatures were deprecated due to prohibitive size.");
        println!("Standard transactions use CLSAG rings with quantum-safe recipient privacy.");
        println!();
        println!("Please run your command without --quantum-private.");
        return Ok(());
    }

    // Standard transaction flow with CLSAG ring signatures
    let picocredits = parse_amount(&amount.to_string())?;
    run_classical(wallet_path, address, picocredits, skip_confirm, fee_limit).await
}

/// Run a classical (non-PQ) transaction
async fn run_classical(
    wallet_path: &Path,
    address: &str,
    amount_picocredits: u64,
    skip_confirm: bool,
    fee_limit: FeeLimit,
) -> Result<()> {
    // Check wallet exists
    if !EncryptedWallet::exists(wallet_path) {
        print_error("No wallet found. Run 'botho-wallet init' first.");
        return Ok(());
    }

    if amount_picocredits == 0 {
        return Err(anyhow!("Amount must be greater than 0"));
    }

    // Warn if amount is below dust threshold
    if amount_picocredits < DUST_THRESHOLD {
        print_error(&format!(
            "Amount {} is below the dust threshold of {}",
            format_amount(amount_picocredits),
            format_amount(DUST_THRESHOLD)
        ));
        println!("Outputs this small would be unspendable (cost more in fees than they're worth).");
        return Ok(());
    }

    // Warn if amount is close to dust threshold (within 10x)
    if amount_picocredits < DUST_THRESHOLD * 10 {
        print_warning(&format!(
            "Note: {} is a small output (close to dust threshold of {}).",
            format_amount(amount_picocredits),
            format_amount(DUST_THRESHOLD)
        ));
        println!("         Small outputs may cost more in fees to spend later.");
    }

    // Load and decrypt wallet with rate limiting protection
    let (mut wallet, mnemonic, password) = decrypt_wallet_with_rate_limiting(wallet_path)?;

    let keys = WalletKeys::from_mnemonic(&mnemonic)?;

    // Parse recipient address
    let network = wallet.address_network()?;
    let recipient = parse_address(address, network)?;

    // Connect to network
    println!();
    println!("Connecting to network...");

    let discovery = wallet
        .get_discovery_state(&password)?
        .unwrap_or_else(NodeDiscovery::new);

    let mut rpc = RpcPool::for_network(discovery, network);
    rpc.connect().await?;

    println!("Connected to {} nodes", rpc.connected_count());

    #[cfg(not(feature = "pq"))]
    {
        // Protocol 6 introduced mandatory hybrid outputs. Legacy builds may
        // spend only when the node explicitly reports a classical-era protocol.
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Protocol {
            protocol_version: Option<String>,
        }
        let chain: Protocol = rpc.call("getChainInfo", serde_json::json!({})).await?;
        let major = chain
            .protocol_version
            .as_deref()
            .and_then(|version| version.split('.').next())
            .and_then(|value| value.parse::<u32>().ok());
        anyhow::ensure!(
            matches!(major, Some(1..=5)),
            "Sending on this chain requires the pq wallet build"
        );
    }

    // Sync wallet
    println!("Syncing wallet...");
    let (mut utxos, height) = wallet_balance_snapshot_in_range(
        &mut rpc,
        &keys,
        crate::storage::customer_subaddresses(wallet_path)?,
    )
    .await?;

    // Apply pending change tags to discovered UTXOs (issue #249)
    // This ensures accurate fee estimation for change outputs from previous txs.
    let mut pending_tags = wallet
        .get_pending_change_tags(&password)?
        .unwrap_or_else(PendingChangeTags::new);
    pending_tags.cleanup_stale(height, 1000);
    apply_pending_change_tags(&mut utxos, &mut pending_tags);

    // Calculate progressive fee using cluster-tax model
    // Use default base rate of 1 picocredit/byte (dynamic rate would come
    // from network)
    let fee_estimator = FeeEstimator::new();

    // Select UTXOs that would be used for this transaction (preview selection)
    let selected_utxos = select_utxos_for_preview(&utxos, amount_picocredits);

    // Prepare inputs for fee estimation (amount, tags)
    let default_tags = StoredTags::default();
    let inputs_for_estimation: Vec<(u64, &StoredTags)> = selected_utxos
        .iter()
        .map(|u| (u.amount, u.cluster_tags.as_ref().unwrap_or(&default_tags)))
        .collect();

    // Determine output count (recipient + change if applicable)
    let output_count = 2; // Assume we'll have change for estimation

    let fee_estimate = fee_estimator.estimate_fee(&inputs_for_estimation, output_count);
    // Enforce the consensus fee floor. At zero cluster wealth the structural
    // MIN_TX_FEE (100_000_000 picocredits) dominates the progressive estimate;
    // the node rejects any transaction below it (bth_transaction_clsag).
    let fee = fee_estimate.total_fee.max(MIN_TX_FEE);

    // Build transaction
    let builder = TransactionBuilder::new(keys.clone(), utxos, height);
    let balance = builder.total_balance();

    // Check sufficient funds for the local estimate first (cheap, no RPC).
    let estimated_total = amount_picocredits
        .checked_add(fee)
        .ok_or_else(|| anyhow!("Amount plus fee exceeds the picocredit range"))?;
    if balance < u128::from(estimated_total) {
        print_error(&format!(
            "Insufficient funds. Balance: {}, needed: {}",
            format_balance(balance),
            format_amount(estimated_total)
        ));
        return Ok(());
    }

    // Sign and price against the node's consensus fee floor (#2001). The
    // local estimate above cannot see the demurrage / class-exit charge
    // (#1685) or the input import floor (#1687), which depend on the ring
    // and on node-side cluster wealth. The node prices a copy with the input
    // signatures and key images removed. The wallet keeps the signed transaction
    // locally until the user confirms the settled fee.
    println!();
    println!("Signing transaction...");
    let transfer_result = builder
        .build_priced_transfer(&mut rpc, &recipient, amount_picocredits, fee)
        .await?;
    let actual_fee = transfer_result.transaction.fee;
    fee_limit.check(actual_fee)?;
    let spent: u64 = transfer_result
        .selected_inputs
        .iter()
        .map(|u| u.amount)
        .sum();
    let total = amount_picocredits
        .checked_add(actual_fee)
        .ok_or_else(|| anyhow!("Amount plus fee exceeds the picocredit range"))?;
    let change = spent - total;

    // Show transaction details
    println!();
    println!("Transaction details:");
    println!("  Recipient: {}", address);
    println!("  Amount:    {}", format_amount(amount_picocredits));
    println!("  Fee:       {}", format_amount(actual_fee));
    if actual_fee > fee {
        println!(
            "             (node fee floor; local estimate was {})",
            format_amount(fee)
        );
    }
    println!("  Total:     {}", format_amount(total));
    println!();

    // Show progressive fee breakdown
    println!("Fee breakdown (Cluster-Tax model, local estimate):");
    println!(
        "{}",
        format_fee_estimate(&fee_estimate, PICOCREDITS_PER_CAD)
    );
    println!();

    if change > 0 {
        println!("  Change:        {}", format_amount(change));
    }
    println!(
        "  Balance after: {}",
        format_balance(balance - u128::from(total))
    );

    // Confirm
    if !skip_confirm {
        println!();
        if !prompt_confirm("Send this transaction?")? {
            println!("Aborted.");
            return Ok(());
        }
    }

    // The user can leave the confirmation prompt open across several blocks.
    // Recheck the fee with an unsigned pricing copy immediately before submission.
    let wire = to_tx_hex(&transfer_result.transaction)?;
    let quote = rpc.quote_draft_fee(&wire).await?;
    ensure!(
        actual_fee >= quote.settle_fee,
        "The approved fee of {} is below the current wallet fee of {}. Run send again to review a fresh quote.",
        format_amount(actual_fee),
        format_amount(quote.settle_fee),
    );

    let tx_hash = hex::encode(transfer_result.transaction.hash());
    let lookup = format!("botho-wallet status {tx_hash}");
    println!("Submitting transaction...");
    println!("Transaction hash: {tx_hash}");
    let reported_hash = rpc
        .submit_transaction(&wire)
        .await
        .with_context(|| format!("Submission could not be verified. Check with `{lookup}`."))?;
    ensure!(
        tx_hash.eq_ignore_ascii_case(&reported_hash),
        "The node returned a different transaction hash. Check the signed payment with `{lookup}`."
    );
    print_success("Transaction submitted. Awaiting confirmation.");
    println!("Check confirmation with `{lookup}`.");

    // Store pending change tags for cluster tag propagation (issue #249)
    // If there's a change output, compute blended tags from inputs and store them
    // so they can be applied when the change UTXO is discovered during sync.
    if let Some(change_key) = transfer_result.change_output_public_key {
        // Compute blended tags from the selected inputs
        let default_tags = StoredTags::default();
        let inputs_for_blending: Vec<(u64, &StoredTags)> = transfer_result
            .selected_inputs
            .iter()
            .map(|u| (u.amount, u.cluster_tags.as_ref().unwrap_or(&default_tags)))
            .collect();

        let blended_tags = fee_estimator.calculate_blended_tags(&inputs_for_blending);

        // Add the new pending change tag entry (reusing pending_tags from earlier)
        pending_tags.add(change_key, blended_tags, height);

        // Save updated pending tags
        wallet.set_pending_change_tags(&pending_tags, &password)?;
    }

    // Update sync height
    wallet.set_sync_height(height);
    wallet.set_discovery_state(rpc.discovery(), &password)?;
    wallet.save(wallet_path)?;

    Ok(())
}

/// Decode the recipient's full keys and verify the chain before contacting any
/// node.
#[cfg(feature = "pq")]
pub(super) fn parse_address(
    address: &str,
    expected: bth_address_codec::Network,
) -> Result<bth_account_keys::PublicAddress> {
    let (recipient, network) = bth_address_codec::decode_address(address)
        .map_err(|e| anyhow!("Invalid receiving address: {e}"))?;
    anyhow::ensure!(
        network == expected,
        "Recipient address belongs to {}, wallet is on {}",
        network.chain_id(),
        expected.chain_id()
    );
    Ok(recipient)
}

// Legacy classical builds accept a pair of full public keys.
#[cfg(not(feature = "pq"))]
fn parse_address(
    address: &str,
    _network: bth_address_codec::Network,
) -> Result<bth_account_keys::PublicAddress> {
    // Try parsing as view:<hex>\nspend:<hex> format
    if address.contains("view:") && address.contains("spend:") {
        let mut view_bytes = None;
        let mut spend_bytes = None;

        for line in address.lines() {
            let line = line.trim();
            if let Some(hex) = line.strip_prefix("view:") {
                view_bytes = Some(hex::decode(hex.trim())?);
            } else if let Some(hex) = line.strip_prefix("spend:") {
                spend_bytes = Some(hex::decode(hex.trim())?);
            }
        }

        match (view_bytes, spend_bytes) {
            (Some(v), Some(s)) if v.len() == 32 && s.len() == 32 => {
                let view_key = bth_crypto_keys::RistrettoPublic::try_from(&v[..])
                    .map_err(|_| anyhow!("Invalid view public key"))?;
                let spend_key = bth_crypto_keys::RistrettoPublic::try_from(&s[..])
                    .map_err(|_| anyhow!("Invalid spend public key"))?;

                return Ok(bth_account_keys::PublicAddress::new(&spend_key, &view_key));
            }
            _ => return Err(anyhow!("Invalid address key lengths")),
        }
    }

    Err(anyhow!(
        "Invalid classical address. Expected 'view:<hex>\\nspend:<hex>'"
    ))
}

/// Select UTXOs for fee estimation preview (largest-first selection).
///
/// This is a preview of which UTXOs would be selected for the given amount,
/// used for fee estimation before the actual transaction is built.
fn select_utxos_for_preview(utxos: &[OwnedUtxo], target_amount: u64) -> Vec<OwnedUtxo> {
    if utxos.is_empty() {
        return vec![];
    }

    // Sort by amount descending (largest first)
    let mut sorted: Vec<_> = utxos.to_vec();
    sorted.sort_by(|a, b| b.amount.cmp(&a.amount));

    let mut selected = Vec::new();
    let mut total = 0u64;

    // Select until we have enough to cover the target amount
    // (we add a buffer for fees, using 2x the amount as a rough estimate)
    let target_with_buffer = target_amount.saturating_mul(2);

    for utxo in sorted {
        if total >= target_with_buffer {
            break;
        }
        total = total.saturating_add(utxo.amount);
        selected.push(utxo);
    }

    selected
}

#[cfg(all(test, feature = "pq"))]
mod address_tests {
    use super::*;
    use bth_address_codec::Network;

    #[test]
    fn displayed_wallet_address_retains_recipient_keys_and_chain() {
        let keys = WalletKeys::generate().unwrap();
        let mut wallet = EncryptedWallet::encrypt(keys.mnemonic_phrase(), "test-password").unwrap();
        for (chain, other) in [
            (Network::Testnet, Network::Mainnet),
            (Network::Mainnet, Network::Testnet),
        ] {
            wallet.network = chain.chain_id().to_owned();
            let (_, text) = super::super::address::display_address(&wallet, &keys).unwrap();
            let decoded = parse_address(&text, chain).unwrap();
            assert_eq!(decoded, keys.public_address());
            assert!(!decoded.kem_public_key().is_empty());
            assert!(!decoded.dsa_public_key().is_empty());
            assert!(parse_address(&text, other).is_err());
            assert!(parse_address(&keys.address_string(), chain).is_err());
            assert!(parse_address(
                &format!(
                    "view:{}\nspend:{}",
                    hex::encode(keys.view_public_key_bytes()),
                    hex::encode(keys.spend_public_key_bytes())
                ),
                chain
            )
            .is_err());
        }
    }
}

#[cfg(test)]
mod fee_limit_tests {
    use super::FeeLimit;
    use crate::{Cli, Commands};
    use clap::Parser;

    fn from_cli(args: &[&str]) -> Result<FeeLimit, clap::Error> {
        let cli = Cli::try_parse_from(
            ["botho-wallet", "send", "recipient", "1", "--yes"]
                .into_iter()
                .chain(args.iter().copied()),
        )?;
        let Commands::Send { fee_limit, .. } = cli.command else {
            unreachable!()
        };
        Ok(fee_limit)
    }

    #[test]
    fn exact_fee_limit_applies_at_picocredit_precision() {
        let limit = from_cli(&["--max-fee", "0.568719476736"]).unwrap();
        assert!(limit.check(568_719_476_736).is_ok());
        assert!(limit.check(568_719_476_737).is_err());
        assert!(from_cli(&["--max-fee", "0"]).unwrap().check(1).is_err());
        assert!(from_cli(&[]).unwrap().check(u64::MAX).is_ok());
        assert!(from_cli(&["--max-fee", "0.0000000000001"]).is_err());
        assert!(from_cli(&["--max-fee", "18446744.073709551616"]).is_err());
    }
}
