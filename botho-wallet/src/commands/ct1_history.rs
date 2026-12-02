//! Offline, checkpoint-pinned history for the opt-in CT1 rehearsal format.
use super::decrypt_with_prompt;
use crate::{keys::WalletKeys, storage::EncryptedWallet, transaction::scan_accounts};
use anyhow::{ensure, Context, Result};
use bth_ct1_archive::VerifiedArchive;
use clap::Args;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct ArchiveArgs {
    /// Directory containing funding.bin and height-numbered .block files
    pub archive: PathBuf,
    /// Trusted starting funding root, obtained independently of the archive
    #[arg(long, value_parser = checkpoint)]
    pub funding_root: [u8; 32],
    /// Trusted block ID at which to report balances
    #[arg(long, value_parser = checkpoint)]
    pub tip: [u8; 32],
    /// Additional issued subaddress outside the wallet's customer range
    /// (repeatable)
    #[arg(long)]
    pub subaddress: Vec<u64>,
}

fn checkpoint(s: &str) -> Result<[u8; 32], String> {
    let mut digest = [0u8; 32];
    hex::decode_to_slice(s, &mut digest).map_err(|_| "expected a 64-character hex checkpoint")?;
    Ok(digest)
}

fn bounded_file(path: &Path) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular archive file"
    );
    let mut bytes = Vec::new();
    file.take(VerifiedArchive::MAX_BLOCK_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= VerifiedArchive::MAX_BLOCK_BYTES,
        "archive file exceeds the CT1 block size limit"
    );
    Ok(bytes)
}

fn verified_archive(args: &ArchiveArgs) -> Result<VerifiedArchive> {
    let funding = bounded_file(&args.archive.join("funding.bin"))?;
    let mut archive =
        VerifiedArchive::open(&funding, args.funding_root).map_err(anyhow::Error::msg)?;
    while archive.tip() != args.tip {
        let height = archive.next_height();
        let bytes = bounded_file(&args.archive.join(format!("{height}.block")))?;
        archive
            .append(&bytes)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("verify CT1 block {height}"))?;
    }
    Ok(archive)
}

pub fn run(wallet_path: &Path, args: ArchiveArgs) -> Result<()> {
    ensure!(
        EncryptedWallet::load(wallet_path)?.address_network()?
            == bth_address_codec::Network::Testnet,
        "CT1 rehearsal archives require a testnet wallet"
    );
    let archive = verified_archive(&args)?;
    let (wallet, mnemonic, _) = decrypt_with_prompt(wallet_path, || {
        Ok(rpassword::prompt_password("Enter wallet password: ")?)
    })?;
    ensure!(
        wallet.address_network()? == bth_address_codec::Network::Testnet,
        "wallet network changed"
    );
    let keys = WalletKeys::from_mnemonic(&mnemonic)?;
    let accounts = scan_accounts(&keys);
    let indices = crate::storage::ct1_subaddresses(wallet_path, &args.subaddress)?;
    let history = archive
        .wallet_history(&accounts, keys.kem_keypair(), &indices)
        .map_err(anyhow::Error::msg)?;
    println!("{}", serde_json::to_string_pretty(&history)?);
    Ok(())
}
