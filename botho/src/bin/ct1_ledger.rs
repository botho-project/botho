//! Inspect and replay the proposed native confidential block format on an
//! isolated ledger.
use anyhow::{ensure, Result};
use botho::ledger::{CandidateBlock, ConfidentialLedger};
use bth_transaction_types::Network;
use clap::{Parser, Subcommand, ValueEnum};
use libp2p::Multiaddr;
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
    /// Serve certified receipt evidence to local wallets without a signing key.
    ServeReceipts {
        #[arg(long)]
        listen: std::net::SocketAddr,
    },
    /// Serve the accepted candidate chain from the ledger.
    Serve {
        #[arg(long, default_value = "/ip4/127.0.0.1/tcp/0")]
        listen: Multiaddr,
        #[arg(long)]
        key_file: Option<PathBuf>,
    },
    /// Catch up from explicit archive peers to a trusted height and block hash.
    Sync {
        /// Verify and retain a quorum certificate for every block using this
        /// committee.
        #[arg(long)]
        committee: Option<PathBuf>,
        #[arg(long, required = true)]
        peer: Vec<Multiaddr>,
        #[arg(long)]
        height: u64,
        #[arg(long, value_parser=hash)]
        tip: [u8; 32],
    },
    /// Export a versioned public snapshot of a certified confidential replica.
    SnapshotCreate {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        committee: PathBuf,
    },
    /// Restore a certified snapshot into a new or empty replica directory.
    SnapshotRestore {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        committee: PathBuf,
        #[arg(long, value_parser=hash)]
        tip: [u8; 32],
        #[arg(long, value_parser=hash)]
        state_root: [u8; 32],
    },
    /// Read or create the Ed25519 peer identity at this path.
    ValidatorId {
        #[arg(long)]
        key_file: PathBuf,
    },
    /// Validate and vote on new blocks with the configured SCP committee.
    Validator {
        #[arg(long)]
        committee: PathBuf,
        #[arg(long)]
        key_file: PathBuf,
        #[arg(long)]
        listen: Multiaddr,
        #[arg(long)]
        proposals: Option<PathBuf>,
    },
    /// Verify the persisted quorum signatures for this block.
    Certificate {
        #[arg(long)]
        committee: PathBuf,
        height: u64,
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
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let a = Args::parse();
    let n = match a.network {
        Chain::Mainnet => Network::Mainnet,
        Chain::Testnet => Network::Testnet,
    };
    use botho::network::ct_sync::validator;
    if let Command::ValidatorId { key_file } = &a.command {
        println!("{}", validator::identity(key_file)?);
        return Ok(());
    }
    if let Command::SnapshotRestore {
        input,
        committee,
        tip,
        state_root,
    } = &a.command
    {
        let result = ConfidentialLedger::restore_snapshot(
            &a.ledger,
            n,
            input,
            committee,
            *tip,
            *state_root,
        )?;
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    let l = match &a.command {
        Command::Fork { source, parent } => {
            ConfidentialLedger::fork(source, &a.ledger, n, *parent)?
        }
        _ => ConfidentialLedger::open(&a.ledger, n)?,
    };
    match a.command {
        Command::ValidatorId { .. } => unreachable!(),
        Command::Validator {
            committee,
            key_file,
            listen,
            proposals,
        } => validator::run(&l, n, &committee, &key_file, listen, proposals.as_deref()).await?,
        Command::Certificate { committee, height } => {
            println!("{}", validator::certificate(&l, n, &committee, height)?)
        }
        Command::SnapshotCreate { output, committee } => {
            println!(
                "{}",
                serde_json::to_string(&l.export_snapshot(&output, &committee)?)?
            );
        }
        Command::SnapshotRestore { .. } => unreachable!(),
        Command::ServeReceipts { listen } => validator::serve_receipts(l, listen).await?,
        Command::Serve { listen, key_file } => {
            let path = key_file.unwrap_or_else(|| a.ledger.join("ct1-peer.key"));
            botho::network::ct_sync::serve(&l, n, &path, listen).await?;
        }
        Command::Sync {
            peer,
            height,
            tip,
            committee,
        } => {
            let result = botho::network::ct_sync::catch_up_with_committee(
                &l,
                n,
                peer,
                height,
                tip,
                committee.as_deref(),
            )
            .await?;
            println!("{}", serde_json::to_string(&result)?);
        }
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
