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
    about = "Verify one detached confidential transfer against accepted mining rewards or a detached funding checkpoint"
)]
struct Args {
    #[arg(long, value_enum)]
    network: Chain,
    #[arg(long)]
    ledger: PathBuf,
    #[arg(long, value_parser = hash)]
    parent: [u8; 32],
    #[arg(long, required_unless_present = "coinbase")]
    funding: Option<PathBuf>,
    #[arg(long, value_parser = hash, required_unless_present = "coinbase")]
    funding_sha256: Option<[u8; 32]>,
    /// Resolve every ring member from its accepted mining reward.
    #[arg(long, conflicts_with_all = ["funding", "funding_sha256"])]
    coinbase: bool,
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
    let transaction = bounded(&args.transaction, 102400)?;
    let result = if args.coinbase {
        ledger.verify_coinbase_funded_transfer(args.parent, &transaction)?
    } else {
        ledger.verify_detached_domestic_transfer(
            args.parent,
            &bounded(&args.funding.context("missing funding file")?, 256 * 1024)?,
            args.funding_sha256.context("missing funding checksum")?,
            &transaction,
        )?
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
