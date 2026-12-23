// Copyright (c) 2024 Botho Foundation

use super::format_bth;
use anyhow::{Context, Result};
use bth_account_keys::PublicAddress;
use bth_cluster_tax::{FeeConfig, TransactionType};
use std::{collections::HashSet, path::Path};

use bth_transaction_types::ClusterTagVector;

use crate::{
    address::Address,
    config::{ledger_db_path_from_config, Config},
    ledger::Ledger,
    rpc::FEE_HEADROOM_BLOCKS,
    transaction::{MemoPayload, Transaction, TxOutput, Utxo, MIN_TX_FEE},
    wallet::Wallet,
};

use super::pending;
pub use pending::{clear_pending_txs, load_pending_txs};

/// Send BTH to an address
///
/// If `private` is true, uses ring signatures to hide which UTXO is being
/// spent. If `memo` is provided, it will be encrypted and attached to the
/// recipient's output.
///
/// Note: quantum-private transactions are retired (ADR 0006). Sending to a
/// `botho://1q/...` address fails during address parsing with a clear error.
pub fn run(
    config_path: &Path,
    address_str: &str,
    amount_str: &str,
    private: bool,
    memo: Option<&str>,
) -> Result<()> {
    let config = Config::load(config_path).context("No wallet found. Run 'botho init' first.")?;

    let wallet_config = config
        .wallet
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("No wallet configured. Run 'botho init' first."))?;

    let wallet = Wallet::from_config(wallet_config)?;

    // Get the network type
    let network = config.network_type();

    // Parse recipient address and validate it's for the correct network.
    // Retired quantum addresses (botho://1q/...) are rejected here with a
    // clear "quantum addresses retired (ADR 0006)" error.
    let parsed_address = Address::parse_for_network(address_str, network)?;

    // Get the classical address for standard operations
    let recipient = parsed_address.public_address();

    // Parse amount (in credits, convert to picocredits)
    let amount = parse_amount(amount_str)?;

    // Open ledger
    let ledger_path = ledger_db_path_from_config(config_path);
    let ledger = Ledger::open_for_network(&ledger_path, config.network_type())
        .map_err(|e| anyhow::anyhow!("Failed to open ledger: {}", e))?;

    let _ = private; // Deprecated: all transactions are now private

    // Create the transaction (always private with CLSAG ring signatures)
    // Note: All transactions are now private by default for sender anonymity
    println!();
    println!("Creating private transaction with CLSAG ring signatures...");

    let pending_path = config_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(pending::FILE_NAME);

    let reserved = pending::reserved_inputs(&load_pending_txs(&pending_path)?);
    let PreparedSend {
        tx,
        fee,
        change,
        fee_config,
    } = prepare(&ledger, &wallet, &recipient, amount, memo, &reserved)?;

    pending::save_pending_tx(&pending_path, &tx)?;
    let tx_hash = tx.hash();
    let num_inputs = tx.inputs.len();
    let tx_type_str = "Private";

    // Display transaction details
    println!();
    println!("=== {} Transaction Created ===", tx_type_str);
    println!("From: your wallet");
    println!("To: {}", address_str);
    println!("Amount: {}", format_bth(amount));
    println!();
    println!("Fee breakdown:");
    println!("  Type: {} (ring signatures)", tx_type_str);
    println!("  Base rate: {} per byte", fee_config.fee_per_byte);
    if let Some(memo_text) = memo {
        println!(
            "  Memo: \"{}\" (+{} per memo)",
            if memo_text.len() > 30 {
                format!("{}...", &memo_text[..30])
            } else {
                memo_text.to_string()
            },
            fee_config.fee_per_memo
        );
    }
    println!("  Total fee: {}", format_bth(fee));
    println!();
    if change > 0 {
        println!("Change: {}", format_bth(change));
    }
    println!("Privacy: Ring signatures hide which UTXO was spent");
    println!();
    println!("Transaction hash: {}", hex::encode(tx_hash));
    println!("Inputs: {}", num_inputs);
    println!("Outputs: {}", tx.outputs.len());

    println!();
    println!("Transaction saved to pending queue.");
    println!("Start the node with 'botho run' to broadcast it.");
    println!();

    Ok(())
}

/// A signed CLI send, ready for the pending queue.
pub(crate) struct PreparedSend {
    pub(crate) tx: Transaction,
    pub(crate) fee: u64,
    pub(crate) change: u64,
    pub(crate) fee_config: FeeConfig,
}

/// Select inputs, price the fee and sign a private send of `amount` to
/// `recipient`, with change back to the wallet.
///
/// Inputs come from view-key discovery (#1662), not an address lookup: every
/// output is a one-time stealth key, so `get_utxos_for_address` never found
/// any. `Ledger::unspent_wallet_outputs` (#1286 P7) finds ordinary stealth
/// outputs and V2 lottery payouts alike and excludes legacy aliased rows; the
/// signer recovers each input's key through its persisted derivation context
/// (`WalletRead::recover_input`). This keeps `botho send` in agreement with
/// `botho balance` and the wallet RPC.
pub(crate) fn prepare(
    ledger: &Ledger,
    wallet: &Wallet,
    recipient: &PublicAddress,
    amount: u64,
    memo: Option<&str>,
    reserved: &HashSet<[u8; 32]>,
) -> Result<PreparedSend> {
    // Get chain state
    let state = ledger
        .get_chain_state()
        .map_err(|e| anyhow::anyhow!("Failed to get chain state: {}", e))?;

    // Get our unspent outputs (stealth discovery; aliases already excluded)
    let utxos: Vec<Utxo> = ledger
        .unspent_wallet_outputs(wallet)
        .map_err(|e| anyhow::anyhow!("Failed to scan wallet UTXOs: {}", e))?
        .into_iter()
        .filter(|owned| !reserved.contains(&owned.key_image))
        .map(|owned| owned.utxo)
        .collect();

    // Calculate fee using the cluster-tax fee curve
    // All transactions are private (CLSAG ring signatures)
    let fee_config = FeeConfig::default();
    let tx_type = TransactionType::Hidden;

    // Estimate fee using effective cluster wealth: the wallet's UTXO tags
    // weighted against the ledger's global per-cluster wealth. Use the max
    // across UTXOs since any of them may fund this transaction (conservative,
    // matches mempool enforcement which uses decayed output tags).
    let cluster_wealth = utxos
        .iter()
        .map(|utxo| {
            let weighted: u128 = utxo
                .output
                .cluster_tags
                .entries
                .iter()
                .map(|entry| {
                    // get_cluster_wealth is now u128 (16-byte accumulator, #626).
                    let global = ledger.get_cluster_wealth(entry.cluster_id.0).unwrap_or(0);
                    entry.weight as u128 * global
                })
                .sum();
            // estimate_typical_fee takes full-u128 wealth end-to-end (#626 PR3):
            // no clamp — the exact per-UTXO effective wealth flows into the fee
            // estimate and the demurrage factor below.
            weighted / bth_transaction_types::TAG_WEIGHT_SCALE as u128
        })
        .max()
        .unwrap_or(0);
    let num_memos = if memo.is_some() { 1 } else { 0 };
    let fee = fee_config.estimate_typical_fee(tx_type, cluster_wealth, num_memos);

    // Estimate cluster demurrage (holding charge on wealthy-cluster coins,
    // enforced by the mempool) at `tip + 1 + FEE_HEADROOM_BLOCKS` (#1926).
    // Conservative: use the oldest wallet UTXO's age at the headroom height,
    // since UTXO selection happens below. Factor-1 wallets pay zero.
    let inclusion_height = state.height.saturating_add(1);
    let headroom_height = inclusion_height.saturating_add(FEE_HEADROOM_BLOCKS);
    let demurrage = {
        let policy = crate::monetary::mainnet_policy();
        let max_elapsed = utxos
            .iter()
            .map(|u| headroom_height.saturating_sub(u.created_at))
            .max()
            .unwrap_or(0);
        let blocks_per_year = (365 * 24 * 60 * 60) / policy.target_block_time_secs.max(1);
        bth_cluster_tax::demurrage_charge(
            amount,
            fee_config.cluster_factor(cluster_wealth),
            max_elapsed,
            policy.demurrage_rate_bps(headroom_height),
            blocks_per_year,
        )
    };

    // Seed at the structural minimum. Mempool admission
    // (`Transaction::is_valid_structure`) rejects any fee below
    // `MIN_TX_FEE` regardless of the consensus floor, and `botho run`
    // drops a rejected pending tx with only a warning. The faucet and
    // `botho-wallet` seed the same way.
    let mut fee = fee.saturating_add(demurrage).max(MIN_TX_FEE);
    let total_balance: u128 = utxos.iter().map(|u| u128::from(u.output.amount)).sum();

    // The typical-size estimate assumes a small transaction; a send that
    // gathers many inputs (e.g. a wallet holding several lottery payouts) is
    // larger, and a block rejects it below the deterministic consensus fee
    // floor. `MIN_TX_FEE` normally dominates that floor, but demurrage or a
    // high cluster factor can exceed it. Sign at the seed, then re-sign at the
    // floor across `[tip + 1, tip + 1 + FEE_HEADROOM_BLOCKS]` plus jitter
    // headroom until the signed transaction meets it (#1926).
    const MAX_FEE_PASSES: usize = 8;
    for _ in 0..MAX_FEE_PASSES {
        let (tx, change) = sign(
            ledger,
            wallet,
            &utxos,
            total_balance,
            recipient,
            amount,
            fee,
            memo,
            state.height,
        )?;
        let floor_next = ledger
            .consensus_fee_floor(&tx, inclusion_height)
            .map_err(|e| anyhow::anyhow!("Failed to compute the consensus fee floor: {}", e))?;
        let floor_headroom = ledger
            .consensus_fee_floor(&tx, headroom_height)
            .map_err(|e| anyhow::anyhow!("Failed to compute the consensus fee floor: {}", e))?
            .max(floor_next);
        // Accept only when the fee covers BOTH `floor_next + floor_next / 64`
        // AND the `tip + 1 + FEE_HEADROOM_BLOCKS` consensus floor on EVERY
        // pass, including pass 0 (#1926): under exact demurrage (#1875) the
        // floor rises every block, and `floor / 64` alone under-covers `K`
        // blocks whenever `elapsed < 64 * K`.
        if fee_settles_at_headroom(fee, floor_next, floor_headroom) {
            return Ok(PreparedSend {
                tx,
                fee,
                change,
                fee_config,
            });
        }
        // Re-sign with ring-jitter margin on top of the `tip + 1 + K` floor so
        // the next pass still settles if its freshly drawn ring prices higher.
        fee = resign_fee_at_headroom(floor_next, floor_headroom).max(fee.saturating_add(1));
    }
    Err(anyhow::anyhow!(
        "Could not settle a fee meeting the consensus floor after {} passes",
        MAX_FEE_PASSES
    ))
}

/// Headroom added when re-signing at an observed consensus floor: 1/64 of
/// the floor (about 1.6%). Covers ring-dependent demurrage jitter between
/// signing passes without materially overpaying.
fn fee_headroom(floor: u64) -> u64 {
    floor / 64
}

/// Whether a signed `fee` settles against a height-invariant `floor`.
#[cfg(test)]
fn fee_settles(fee: u64, floor: u64) -> bool {
    fee >= floor.saturating_add(fee_headroom(floor))
}

/// Least fee a signed transaction must carry to settle across `[tip + 1,
/// tip + 1 + FEE_HEADROOM_BLOCKS]` (#1926): covers `floor_next +
/// floor_next/64`, `floor_headroom`, and `MIN_TX_FEE`.
pub(crate) fn settle_target_at_headroom(floor_next: u64, floor_headroom: u64) -> u64 {
    let headroom = floor_headroom.max(floor_next);
    floor_next
        .saturating_add(fee_headroom(floor_next))
        .max(headroom)
        .max(MIN_TX_FEE)
}

/// Whether `fee` settles against `(floor_next, floor_headroom)` on ANY pass
/// (including pass 0).
pub(crate) fn fee_settles_at_headroom(fee: u64, floor_next: u64, floor_headroom: u64) -> bool {
    fee >= settle_target_at_headroom(floor_next, floor_headroom)
}

/// Re-sign target after a pass fails to settle: covers `2 * (floor_next / 64)`
/// above `floor_next` AND `floor_headroom / 64` ring-jitter margin above
/// `floor_headroom` (#1926).
pub(crate) fn resign_fee_at_headroom(floor_next: u64, floor_headroom: u64) -> u64 {
    let headroom = floor_headroom.max(floor_next);
    floor_next
        .saturating_add(fee_headroom(floor_next).saturating_mul(2))
        .max(headroom.saturating_add(fee_headroom(headroom)))
        .max(MIN_TX_FEE)
}

/// Select inputs covering `amount + fee` (in discovery order), build the
/// recipient and change outputs, and sign. Returns the transaction and its
/// change.
#[allow(clippy::too_many_arguments)]
fn sign(
    ledger: &Ledger,
    wallet: &Wallet,
    utxos: &[Utxo],
    total_balance: u128,
    recipient: &PublicAddress,
    amount: u64,
    fee: u64,
    memo: Option<&str>,
    height: u64,
) -> Result<(Transaction, u64)> {
    let required = amount
        .checked_add(fee)
        .context("Amount plus fee exceeds the picocredit range")?;

    if total_balance < u128::from(required) {
        return Err(anyhow::anyhow!(
            "Insufficient balance: have {}, need {} (including {} fee)",
            format_bth(total_balance),
            format_bth(required),
            format_bth(fee)
        ));
    }

    // Select UTXOs to spend (simple: use enough to cover amount + fee)
    let mut selected_utxos = Vec::new();
    let mut selected_amount = 0u64;

    for utxo in utxos {
        if selected_amount >= required {
            break;
        }
        selected_utxos.push(utxo.clone());
        selected_amount = selected_amount
            .checked_add(utxo.output.amount)
            .context("Selected inputs exceed the transfer amount range")?;
    }

    // Build outputs.
    //
    // Under protocol 6.0.0 every value-transfer output is a hybrid
    // post-quantum stealth output: the sender encapsulates a shared secret
    // against the destination's published ML-KEM-768 key and attaches the
    // 1,088-byte ciphertext (issue #958 sub-issue 4, whitepaper §4.2). The
    // recipient output is index 0; the change output (a self-send whose
    // ciphertext is encapsulated to our OWN published address) is index 1.
    let mut outputs = Vec::new();

    // Output to recipient (with optional memo)
    let memo_payload = memo.map(MemoPayload::destination);
    outputs.push(
        TxOutput::new_hybrid_to_address(
            amount,
            recipient,
            0,
            memo_payload,
            ClusterTagVector::empty(),
        )
        .context("recipient address does not publish a valid ML-KEM-768 key")?,
    );

    // Change output (if any) - no memo on change, encapsulated to our address
    let change = selected_amount - amount - fee;
    if change > 0 {
        outputs.push(
            TxOutput::new_hybrid_to_address(
                change,
                &wallet.default_address(),
                1,
                None,
                ClusterTagVector::empty(),
            )
            .context("wallet address does not publish a valid ML-KEM-768 key")?,
        );
    }

    let tx = wallet.create_private_transaction(&selected_utxos, outputs, fee, height, ledger)?;
    Ok((tx, change))
}

/// Parse an amount string (in credits) to picocredits
fn parse_amount(s: &str) -> Result<u64> {
    let amount = bth_transaction_types::parse_bth_amount(s).map_err(anyhow::Error::msg)?;
    anyhow::ensure!(amount > 0, "Amount must be positive");
    // The node CLI's existing per-payment limit is denominated in BTH.
    let limit = 18_000 * bth_transaction_types::constants::BTH_TO_PICOCREDITS;
    anyhow::ensure!(
        amount <= limit,
        "Amount too large. Maximum is 18000 credits"
    );
    Ok(amount)
}

// NOTE (issue #903 / ADR 0006): the quantum-private send path (run_quantum,
// pending-QP-tx file handling) was removed with the QP transaction class;
// see docs/decisions/0006-pq-architecture-ratification.md and git history.
// An old pending_pq_txs.bin left in a wallet dir is simply ignored.

#[cfg(test)]
mod fee_settle_tests {
    use super::{
        fee_headroom, fee_settles, fee_settles_at_headroom, resign_fee_at_headroom,
        settle_target_at_headroom,
    };

    #[test]
    fn first_pass_at_floor_does_not_settle() {
        // A fee that only meets the floor carries zero headroom: re-sign.
        let floor = 6_400_000u64;
        assert!(!fee_settles(floor, floor));
        assert!(!fee_settles(floor + fee_headroom(floor) - 1, floor));
        assert!(fee_settles(floor + fee_headroom(floor), floor));
    }

    #[test]
    fn pass_zero_must_cover_inclusion_delay_headroom_floor() {
        // #1926 (#1913 probe at tip = 8_000_000): `floor_next + floor_next/64`
        // covers only ~15.6 blocks of demurrage growth, falling short of
        // `floor_headroom` at `tip + 1 + 16`. Pass 0 must NOT settle below
        // `floor_headroom`.
        let floor_next = 2_711_041_671_664u64;
        let floor_headroom = 2_754_375_004_998u64;
        let old_settle = floor_next + fee_headroom(floor_next);
        assert!(old_settle < floor_headroom);
        assert!(!fee_settles_at_headroom(
            old_settle,
            floor_next,
            floor_headroom
        ));
        assert_eq!(
            settle_target_at_headroom(floor_next, floor_headroom),
            floor_headroom
        );
        assert!(fee_settles_at_headroom(
            floor_headroom,
            floor_next,
            floor_headroom
        ));

        // Re-sign target carries 1/64 ring-jitter margin above `floor_headroom`.
        let retry = resign_fee_at_headroom(floor_next, floor_headroom);
        let jitter = fee_headroom(floor_headroom) / 2;
        assert!(fee_settles_at_headroom(
            retry,
            floor_next + jitter,
            floor_headroom + jitter
        ));
    }

    #[test]
    fn retry_fee_settles_despite_one_headroom_of_ring_jitter() {
        let floor = 6_400_000u64;
        let retry = floor + 2 * fee_headroom(floor);
        // The next pass's floor may drift up (fresh decoys); double headroom
        // absorbs a drift of just under one headroom.
        let jittered = floor + fee_headroom(floor) / 2;
        assert!(fee_settles(retry, jittered));
    }

    #[test]
    fn saturates_at_u64_max() {
        assert!(fee_settles(u64::MAX, u64::MAX));
        assert!(!fee_settles(u64::MAX - 1, u64::MAX));
        assert!(fee_settles_at_headroom(u64::MAX, u64::MAX, u64::MAX));
        assert!(!fee_settles_at_headroom(u64::MAX - 1, u64::MAX, u64::MAX));
    }
}
