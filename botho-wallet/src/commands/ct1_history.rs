//! Offline, checkpoint-pinned history for the opt-in CT1 rehearsal format.
use super::decrypt_with_prompt;
use crate::{keys::WalletKeys, storage::EncryptedWallet, transaction::scan_accounts};
use anyhow::{anyhow, ensure, Context, Result};
use bth_account_keys::{ViewAccountKey, CHANGE_SUBADDRESS_INDEX, DEFAULT_SUBADDRESS_INDEX};
use bth_crypto_ring_signature::KeyImage;
use bth_ct1_archive::{ArchiveOutput, VerifiedArchive};
use bth_ct_opening_reference::{recover_spend, ViewScanner};
use clap::Args;
use serde::Serialize;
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
    /// Additional issued subaddress to scan (repeatable). Default and change
    /// are always included.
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

#[derive(Serialize)]
struct Receipt {
    height: u64,
    txid: String,
    output_index: u32,
    subaddress: String,
    amount_picocredits: String,
    spent: bool,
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
    let views = accounts.map(ViewAccountKey::from);
    let mut indices = args.subaddress;
    indices.extend([DEFAULT_SUBADDRESS_INDEX, CHANGE_SUBADDRESS_INDEX]);
    indices.sort_unstable();
    indices.dedup();
    let scanners = views
        .each_ref()
        .map(|v| ViewScanner::new(v, keys.kem_keypair(), &indices));
    let mut receipts = Vec::new();
    let mut balance = 0u128;
    for ArchiveOutput {
        txid,
        index,
        height,
        context,
        output,
    } in archive.outputs()
    {
        for (account, scanner) in accounts.iter().zip(&scanners) {
            let Some((subaddress, opening)) = scanner
                .scan(&context, output)
                .map_err(|e| anyhow!("CT1 scan: {e:?}"))?
            else {
                continue;
            };
            let (confirmed, key) = recover_spend(
                &context,
                output,
                account.view_private_key(),
                &account.subaddress_spend_private(subaddress),
                keys.kem_keypair(),
            )
            .map_err(|e| anyhow!("CT1 spend-key recovery: {e:?}"))?;
            ensure!(opening == confirmed, "CT1 view and spend openings disagree");
            let spent = archive.is_spent(KeyImage::from(&key).as_bytes());
            if !spent {
                balance += u128::from(opening.amount);
            }
            receipts.push(Receipt {
                height,
                txid: hex::encode(txid),
                output_index: index,
                subaddress: subaddress.to_string(),
                amount_picocredits: opening.amount.to_string(),
                spent,
            });
            break;
        }
    }
    receipts.sort_by(|a, b| {
        (a.height, &a.txid, a.output_index).cmp(&(b.height, &b.txid, b.output_index))
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "height":archive.next_height()-1, "tip":hex::encode(archive.tip()),
            "unspent_picocredits":balance.to_string(), "receipts":receipts,
        }))?
    );
    Ok(())
}
