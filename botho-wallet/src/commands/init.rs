//! Wallet initialization command

use anyhow::{anyhow, Result};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

use crate::{
    keys::{validate_mnemonic, WalletKeys},
    storage::EncryptedWallet,
};

use super::{print_error, print_success, print_warning, prompt_confirm, prompt_password};

/// Run the init command
pub async fn run(wallet_path: &Path, recover: bool) -> Result<()> {
    run_on_network(wallet_path, recover, bth_address_codec::Network::Mainnet).await
}

/// Create or recover a wallet for a particular chain.
pub async fn run_on_network(
    wallet_path: &Path,
    recover: bool,
    network: bth_address_codec::Network,
) -> Result<()> {
    // Check if wallet already exists
    let overwrite = EncryptedWallet::exists(wallet_path);
    if overwrite {
        print_error("Wallet already exists at this location");
        println!("Path: {}", wallet_path.display());

        if !prompt_confirm("Overwrite existing wallet?")? {
            println!("Aborted.");
            return Ok(());
        }

        print_warning("Existing wallet will be overwritten!");
    }

    // Get or generate mnemonic
    let mnemonic = if recover {
        prompt_mnemonic()?
    } else {
        generate_mnemonic()?
    };

    // Get password
    println!();
    let password = prompt_new_password()?;

    // Create wallet keys
    let keys = WalletKeys::from_mnemonic(&mnemonic)?;

    // Encrypt and save
    let mut wallet = EncryptedWallet::encrypt(&mnemonic, &password)?;
    wallet.network = network.chain_id().to_owned();
    let (label, address) = super::address::display_address(&wallet, &keys)?;
    if overwrite {
        wallet.save(wallet_path)?;
    } else {
        wallet.save_new(wallet_path)?;
    }

    // Show success
    println!();
    print_success("Wallet created successfully!");
    println!();
    println!("{label}:");
    println!("  {address}");
    println!();
    println!("Wallet saved to: {}", wallet_path.display());

    if !recover {
        println!();
        print_warning("IMPORTANT: Write down your recovery phrase and store it safely!");
        print_warning("Anyone with this phrase can access your funds.");
        print_warning("If you lose it, you cannot recover your wallet.");
    }

    Ok(())
}

/// Generate a new mnemonic and display it
fn generate_mnemonic() -> Result<String> {
    let keys = WalletKeys::generate()?;
    let words = keys.mnemonic_words();

    println!();
    println!("Your recovery phrase (24 words):");
    println!();

    // Display in 4 columns
    for (i, word) in words.iter().enumerate() {
        print!("{:>2}. {:<12}", i + 1, word);
        if (i + 1) % 4 == 0 {
            println!();
        }
    }
    println!();

    // Verify the user has written it down
    println!();
    if !prompt_confirm("Have you written down your recovery phrase?")? {
        return Err(anyhow!(
            "Please write down your recovery phrase before continuing"
        ));
    }

    // Verify by asking for a random word
    let verify_index = rand::random::<u32>() as usize % 24;
    println!();
    print!("Verify: Enter word #{}: ", verify_index + 1);
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    if input.trim() != words[verify_index] {
        return Err(anyhow!("Verification failed. Please try again."));
    }

    Ok(keys.mnemonic_phrase().to_string())
}

/// Prompt user to enter their recovery phrase.
fn prompt_mnemonic() -> Result<String> {
    println!("Enter your 12- or 24-word recovery phrase. You can paste all the words on one line.");
    read_mnemonic(io::stdin().lock(), io::stdout().lock())
}

fn read_mnemonic(mut input: impl BufRead, mut output: impl Write) -> Result<String> {
    let mut words = Vec::new();
    let mut line = String::new();
    while words.len() < 24 {
        match words.len() {
            0 => write!(output, "> ")?,
            12 => write!(
                output,
                "Press Enter to finish with 12 words, or enter word #13: "
            )?,
            n => write!(output, "Enter word #{}: ", n + 1)?,
        }
        output.flush()?;
        line.clear();
        let count = input.read_line(&mut line)?;
        if words.len() == 12 && line.trim().is_empty() {
            break;
        }
        if count == 0 {
            return Err(anyhow!("Expected 12 or 24 words, got {}", words.len()));
        }
        words.extend(line.split_whitespace().map(str::to_lowercase));
    }
    let phrase = words.join(" ");
    validate_mnemonic(&phrase)?;
    Ok(phrase)
}

/// Prompt for a new password with confirmation
fn prompt_new_password() -> Result<String> {
    loop {
        let password = prompt_password("Enter wallet password: ")?;

        if password.len() < 8 {
            print_error("Password must be at least 8 characters");
            continue;
        }

        let confirm = prompt_password("Confirm password: ")?;

        if password != confirm {
            print_error("Passwords do not match");
            continue;
        }

        return Ok(password);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_and_incremental_recovery_preserve_the_intended_word_count() {
        use bip39::{Language, Mnemonic};
        let short = Mnemonic::from_entropy(&[0; 16], Language::English).unwrap();
        for input in [
            short.phrase().to_string(),
            format!("{}\n\n", short.phrase()),
        ] {
            assert_eq!(
                read_mnemonic(input.as_bytes(), io::sink()).unwrap(),
                short.phrase()
            );
        }
        let long = Mnemonic::from_entropy(&[0; 32], Language::English).unwrap();
        assert_eq!(
            read_mnemonic(long.phrase().replace(' ', "\n").as_bytes(), io::sink()).unwrap(),
            long.phrase()
        );
        assert!(read_mnemonic(&b"abandon\n"[..], io::sink()).is_err());
    }
}
