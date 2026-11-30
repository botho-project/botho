//! Wallet export/backup command

use anyhow::Result;
use std::{fs, path::Path};

use crate::{keys::WalletKeys, storage::EncryptedWallet};

use super::{
    decrypt_wallet_with_rate_limiting, print_error, print_success, print_warning, prompt_confirm,
};

/// Run the export command
pub async fn run(wallet_path: &Path, output: Option<String>) -> Result<()> {
    // Check wallet exists
    if !EncryptedWallet::exists(wallet_path) {
        print_error("No wallet found. Run 'botho-wallet init' first.");
        return Ok(());
    }

    // Load and decrypt wallet with rate limiting protection
    let (wallet, mnemonic, _password) = decrypt_wallet_with_rate_limiting(wallet_path)?;

    let keys = WalletKeys::from_mnemonic(&mnemonic)?;
    let words = keys.mnemonic_words();
    let (label, address) = super::address::display_address(&wallet, &keys)?;

    // Determine output mode
    if let Some(output_path) = output {
        // Export to file
        let output_path = Path::new(&output_path);

        if output_path.exists() && !prompt_confirm("Output file exists. Overwrite?")? {
            println!("Aborted.");
            return Ok(());
        }

        // Create backup content
        let backup = format!(
            "# Botho Wallet Backup\n\
             # Created: {}\n\
             # {label}: {address}\n\
             #\n\
             # KEEP THIS FILE SAFE AND SECRET!\n\
             # Anyone with this phrase can access your funds.\n\
             #\n\
             \n\
             {}\n",
            bth_util_utc::UtcTimestamp::now().export_label(),
            mnemonic.as_str()
        );

        // Write with restricted permissions
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(output_path)?;
            use std::io::Write;
            file.write_all(backup.as_bytes())?;
        }

        #[cfg(not(unix))]
        {
            fs::write(output_path, backup)?;
        }

        println!();
        print_success(&format!("Backup saved to: {}", output_path.display()));
        print_warning("Keep this file safe and secret!");
    } else {
        // Display on screen
        println!();
        print_warning("IMPORTANT: Keep your recovery phrase secret!");
        print_warning("Anyone with these words can access your funds.");
        println!();

        if !prompt_confirm("Show recovery phrase on screen?")? {
            println!("Aborted.");
            return Ok(());
        }

        println!();
        println!("Your recovery phrase ({} words):", words.len());
        println!();

        // Display in 4 columns
        for (i, word) in words.iter().enumerate() {
            print!("{:>2}. {:<12}", i + 1, word);
            if (i + 1) % 4 == 0 {
                println!();
            }
        }
        println!();
        println!();
        println!("{label}: {address}");
    }

    Ok(())
}

/// Recover the same address family the operator used to issue deposit
/// addresses.
#[cfg(feature = "pq")]
fn scanner_view_account(
    keys: &WalletKeys,
    historical_pq: bool,
) -> bth_account_keys::ViewAccountKey {
    let current = keys.account_key();
    if historical_pq {
        bth_account_keys::ViewAccountKey::from(keys.legacy_pq_classical()).with_pq_public_keys(
            current.kem_public_key().to_vec(),
            current.dsa_public_key().to_vec(),
        )
    } else {
        current.into()
    }
}

/// Export the receive-only material used by the exchange scanner.
#[cfg(feature = "pq")]
pub fn scanner(wallet_path: &Path, output: &Path, historical_pq: bool) -> Result<()> {
    use bth_address_codec::Network;
    use std::io::Write;
    use zeroize::Zeroizing;

    let range = crate::storage::customer_subaddresses(wallet_path)?;
    let (wallet, phrase, _password) = decrypt_wallet_with_rate_limiting(wallet_path)?;
    let network = wallet.address_network()?;
    let keys = WalletKeys::from_mnemonic(&phrase)?;
    let mnemonic = bip39::Mnemonic::from_phrase(&phrase, bip39::Language::English)?;
    let seed = bip39::Seed::new(&mnemonic, "");
    let kem_seed = bth_crypto_pq::derive_scan_kem_seed(seed.as_bytes().try_into()?);
    let account = scanner_view_account(&keys, historical_pq);
    let address = bth_address_codec::encode_address(&account.default_subaddress(), network)?;
    let view = Zeroizing::new(hex::encode(account.view_private_key().to_bytes()));
    let kem = Zeroizing::new(hex::encode(kem_seed.as_slice()));
    let spend = hex::encode(account.spend_public_key().to_bytes());
    let port = match network {
        Network::Mainnet => 7101,
        Network::Testnet => 17101,
    };

    crate::storage::write_private_new(output, |file| {
        writeln!(file, "view_private_key = \"{}\"", view.as_str())?;
        writeln!(file, "spend_public_key = \"{spend}\"")?;
        writeln!(file, "network = \"{}\"", network.chain_id())?;
        writeln!(file, "rpc_endpoints = [\"http://127.0.0.1:{port}/rpc\"]")?;
        if historical_pq {
            writeln!(file, "state_file = \"scanner_state_historical_pq.json\"")?;
        }
        if range != (0..=bth_account_keys::DEFAULT_CUSTOMER_SUBADDRESS_MAX) {
            writeln!(file, "subaddress_min = {}", range.start())?;
            writeln!(file, "subaddress_max = {}", range.end())?;
        }
        writeln!(file, "\n[hybrid]")?;
        writeln!(file, "account_address = \"{address}\"")?;
        writeln!(file, "kem_seed = \"{}\"", kem.as_str())?;
        Ok(())
    })?;
    println!(
        "Private scanner configuration saved to {}",
        output.display()
    );
    Ok(())
}

#[cfg(all(test, feature = "pq"))]
mod tests {
    use super::*;
    use bth_account_keys::QuantumSafeAccountKey;

    #[test]
    fn watch_only_export_derives_both_families_at_customer_indices() {
        let wallet = WalletKeys::generate().unwrap();
        let historical =
            QuantumSafeAccountKey::legacy_classical_from_mnemonic(wallet.mnemonic_phrase());
        let current_view = scanner_view_account(&wallet, false);
        let historical_view = scanner_view_account(&wallet, true);
        for index in [0, 7] {
            let current = current_view.subaddress(index);
            let old = historical_view.subaddress(index);
            let original = historical.subaddress(index);
            assert_eq!(current, wallet.account_key().subaddress(index));
            assert_eq!(old.view_public_key(), original.view_public_key());
            assert_eq!(old.spend_public_key(), original.spend_public_key());
            assert_ne!(old.view_public_key(), current.view_public_key());
            assert_ne!(old.spend_public_key(), current.spend_public_key());
            assert_eq!(
                old.kem_public_key(),
                wallet.public_address().kem_public_key()
            );
            assert_eq!(
                old.dsa_public_key(),
                wallet.public_address().dsa_public_key()
            );
        }
    }
}
