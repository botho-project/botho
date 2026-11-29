//! Offline verification of an experimental CT transfer at a protocol 10
//! checkpoint.
use anyhow::{ensure, Context, Result};
use botho::ledger::Ledger;
use bth_transaction_types::Network;
use clap::{Parser, ValueEnum};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, ValueEnum)]
enum Chain {
    Mainnet,
    Testnet,
}

#[derive(Parser)]
#[command(
    about = "Verify one detached confidential transfer against a local ledger and an independent funding checkpoint"
)]
struct Args {
    #[arg(long, value_enum)]
    network: Chain,
    #[arg(long)]
    ledger: PathBuf,
    #[arg(long, value_parser = hash)]
    parent: [u8; 32],
    #[arg(long)]
    funding: PathBuf,
    #[arg(long, value_parser = hash)]
    funding_sha256: [u8; 32],
    #[arg(long)]
    transaction: PathBuf,
}
fn hash(s: &str) -> Result<[u8; 32], String> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(s, &mut bytes)
        .map_err(|_| "expected a 32-byte hexadecimal value".to_string())?;
    Ok(bytes)
}
fn bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= max,
        "{} exceeds its format limit",
        path.display()
    );
    Ok(bytes)
}
fn main() -> Result<()> {
    let args = Args::parse();
    let network = match args.network {
        Chain::Mainnet => Network::Mainnet,
        Chain::Testnet => Network::Testnet,
    };
    let ledger = Ledger::open_read_only_for_network(&args.ledger, network)?;
    let result = ledger.verify_detached_domestic_transfer(
        args.parent,
        &bounded(&args.funding, 256 * 1024)?,
        args.funding_sha256,
        &bounded(&args.transaction, 102400)?,
    )?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
