//! Address display command

use anyhow::Result;
use std::path::Path;

use crate::{keys::WalletKeys, storage::EncryptedWallet};

use super::{decrypt_wallet_with_rate_limiting, print_error};

/// Label and value for the CLI and plaintext backup.
pub(super) fn display_address(
    wallet: &EncryptedWallet,
    keys: &WalletKeys,
) -> Result<(&'static str, String)> {
    #[cfg(feature = "pq")]
    {
        Ok((
            "Address",
            keys.public_address_string(wallet.address_network()?)?,
        ))
    }
    #[cfg(not(feature = "pq"))]
    {
        let _ = wallet;
        Ok(("Classical key fingerprint", keys.address_string()))
    }
}

/// Run the address command
pub async fn run(wallet_path: &Path, show_pq: bool) -> Result<()> {
    // Check wallet exists
    if !EncryptedWallet::exists(wallet_path) {
        print_error("No wallet found. Run 'botho-wallet init' first.");
        return Ok(());
    }

    // Load and decrypt wallet with rate limiting protection
    let (wallet, mnemonic, _password) = decrypt_wallet_with_rate_limiting(wallet_path)?;

    let keys = WalletKeys::from_mnemonic(&mnemonic)?;

    let (label, address) = display_address(&wallet, &keys)?;
    println!();
    println!("{label}:");
    println!();
    println!("  {address}");
    println!();
    println!("Classical public keys:");
    println!("  View:  {}", hex::encode(keys.view_public_key_bytes()));
    println!("  Spend: {}", hex::encode(keys.spend_public_key_bytes()));

    // Display quantum-safe address if requested and feature is enabled
    #[cfg(feature = "pq")]
    if show_pq {
        println!();
        println!("Quantum-safe public keys (ML-KEM-768 + ML-DSA-65):");
        println!();
        let pq_addr = keys.pq_public_address();
        println!(
            "  ML-KEM-768 public key ({} bytes):",
            pq_addr.kem_public_key().len()
        );
        println!("    {}", hex::encode(pq_addr.kem_public_key()));
        println!(
            "  ML-DSA-65 public key ({} bytes):",
            pq_addr.dsa_public_key().len()
        );
        println!("    {}", hex::encode(pq_addr.dsa_public_key()));
    }

    #[cfg(not(feature = "pq"))]
    if show_pq {
        println!();
        println!("Quantum-safe addresses are not enabled in this build.");
        println!("Rebuild with --features pq to enable.");
    }

    Ok(())
}
