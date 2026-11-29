//! Inspect and replay the proposed native confidential block format on an
//! isolated ledger.
use anyhow::{ensure, Result};
use botho::ledger::{CandidateBlock, ConfidentialLedger};
use bth_transaction_types::Network;
use clap::{Parser, Subcommand, ValueEnum};
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Clone, Copy, ValueEnum)]
enum Chain {
    Mainnet,
    Testnet,
}
#[derive(Parser)]
struct Args {
    #[arg(long, value_enum)]
    network: Chain,
    #[arg(long)]
    ledger: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Fork a pinned protocol 10 database into a new candidate directory.
    Fork {
        #[arg(long)]
        source: PathBuf,
        #[arg(long,value_parser=hash)]
        parent: [u8; 32],
    },
    /// Verify and atomically apply a candidate block.
    Apply {
        file: PathBuf,
    },
    Status,
    Output {
        #[arg(value_parser=hash)]
        txid: [u8; 32],
        index: u32,
    },
    Spent {
        #[arg(value_parser=hash)]
        image: [u8; 32],
    },
}
fn hash(s: &str) -> Result<[u8; 32], String> {
    let mut v = [0; 32];
    hex::decode_to_slice(s, &mut v).map_err(|_| "expected 32-byte hexadecimal hash".to_owned())?;
    Ok(v)
}
fn main() -> Result<()> {
    let a = Args::parse();
    let n = match a.network {
        Chain::Mainnet => Network::Mainnet,
        Chain::Testnet => Network::Testnet,
    };
    let l = match &a.command {
        Command::Fork { source, parent } => {
            ConfidentialLedger::fork(source, &a.ledger, n, *parent)?
        }
        _ => ConfidentialLedger::open(&a.ledger, n)?,
    };
    match a.command {
        Command::Apply { file } => {
            let mut bytes = Vec::new();
            File::open(file)?
                .take(20 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            let b = CandidateBlock::decode(&bytes)?;
            println!("{}", hex::encode(l.apply(&b)?));
        }
        Command::Output { txid, index } => {
            let o = l.output(txid, index)?;
            println!(
                "{}",
                serde_json::json!({"txid":hex::encode(o.txid),"index":o.index,"created_at":o.height,"output":hex::encode(o.bytes)})
            );
        }
        Command::Spent { image } => println!(
            "{}",
            serde_json::json!({"spent_at":l.spent_height(&image)?})
        ),
        Command::Fork { .. } | Command::Status => {
            let state = l.state()?;
            ensure!(
                state.total_mined >= state.total_fees_burned,
                "invalid monetary state"
            );
            println!(
                "{}",
                serde_json::json!({"height":state.height,"tip":hex::encode(state.tip_hash),"total_mined":state.total_mined.to_string(),"fees_burned":state.total_fees_burned.to_string(),"lottery_pool":l.lottery_pool()?.to_string(),"total_tx":state.total_tx,"difficulty":state.difficulty})
            );
        }
    }
    Ok(())
}
