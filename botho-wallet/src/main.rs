//! Botho Thin Wallet CLI
//!
//! A standalone wallet for the Botho cryptocurrency network.

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

mod commands;
mod decoy_selection;
mod discovery;
mod fee_estimation;
mod keys;
#[cfg(test)]
mod lottery_fixtures;
mod ring_builder;
mod rpc_pool;
mod secmem;
mod storage;
mod transaction;
mod transaction_legacy;

#[derive(Parser)]
#[command(name = "botho-wallet")]
#[command(about = "Botho thin wallet - manage your BTH securely")]
#[command(version)]
struct Cli {
    /// Enable verbose logging
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Custom wallet file path
    #[arg(short, long, global = true)]
    wallet: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a new wallet
    Init {
        /// Recover from existing mnemonic
        #[arg(long)]
        recover: bool,

        /// Create or recover a testnet wallet (default: mainnet)
        #[arg(long)]
        testnet: bool,
    },

    /// Show wallet receive address
    Address {
        /// Also display the raw quantum-safe public keys
        #[arg(long)]
        pq: bool,
    },

    /// Check wallet balance
    Balance {
        /// Show detailed UTXO breakdown
        #[arg(long)]
        detailed: bool,

        #[command(flatten)]
        node: commands::NodeChoice,
    },

    /// Send BTH to an address
    Send {
        /// Recipient address
        address: String,

        /// Amount to send in BTH
        amount: String,

        #[command(flatten)]
        fee_limit: commands::send::FeeLimit,

        /// Skip confirmation prompt
        #[arg(long)]
        yes: bool,

        /// Use quantum-private transaction (larger, higher fee, post-quantum
        /// secure)
        #[arg(long)]
        quantum_private: bool,

        #[command(flatten)]
        node: commands::NodeChoice,
    },

    /// Look up a submitted transaction on the wallet's network
    Status {
        /// Full 64-character transaction hash printed by send
        tx_hash: String,

        #[command(flatten)]
        node: commands::NodeChoice,
    },

    /// Sync wallet with the network
    Sync {
        /// Force full rescan from genesis
        #[arg(long)]
        full: bool,

        #[command(flatten)]
        node: commands::NodeChoice,
    },

    /// Show transaction history
    History {
        /// Maximum number of transactions to show
        #[arg(short, long, default_value = "20")]
        limit: usize,

        #[command(flatten)]
        node: commands::NodeChoice,
    },

    /// Verify a first-epoch CT1 rehearsal archive and show this test wallet's
    /// receipts
    #[cfg(feature = "ct1-archive")]
    Ct1History(commands::ct1_history::ArchiveArgs),

    /// Pay a fixed BTH amount on an explicitly selected confidential committee
    #[cfg(feature = "ct1-wallet")]
    Ct1Send(commands::ct1_send::Args),

    /// Recover the decision for a previously approved confidential payment
    #[cfg(feature = "ct1-wallet")]
    Ct1Status(commands::ct1_send::StatusArgs),

    /// Write a private, read-only deposit scanner configuration to a new file.
    #[cfg(feature = "pq")]
    ExportScanner {
        #[arg(long)]
        output: std::path::PathBuf,
        /// Monitor addresses issued by the historical Rust PQ helpers.
        #[arg(long)]
        historical_pq: bool,
    },

    /// Export wallet backup
    Export {
        /// Output file path
        #[arg(short, long)]
        output: Option<String>,
    },

    /// Show connected nodes
    Nodes {
        /// Discover new nodes
        #[arg(long)]
        discover: bool,

        #[command(flatten)]
        node: commands::NodeChoice,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Initialize logging
    let filter = if cli.verbose { "debug" } else { "info" };
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| filter.into()),
        )
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .init();

    // Determine wallet path
    let wallet_path = cli.wallet.map(std::path::PathBuf::from).unwrap_or_else(|| {
        dirs::home_dir()
            .expect("Could not find home directory")
            .join(".botho-wallet")
            .join("wallet.dat")
    });

    match cli.command {
        Commands::Init { recover, testnet } => {
            let network = if testnet {
                bth_address_codec::Network::Testnet
            } else {
                bth_address_codec::Network::Mainnet
            };
            commands::init::run_on_network(&wallet_path, recover, network).await
        }
        Commands::Address { pq } => commands::address::run(&wallet_path, pq).await,
        Commands::Balance { detailed, node } => {
            commands::balance::run(&wallet_path, detailed, node).await
        }
        Commands::Send {
            address,
            amount,
            yes,
            quantum_private,
            fee_limit,
            node,
        } => {
            commands::send::run(
                &wallet_path,
                &address,
                amount,
                yes,
                quantum_private,
                fee_limit,
                node,
            )
            .await
        }
        Commands::Status { tx_hash, node } => {
            commands::status::run(&wallet_path, &tx_hash, node).await
        }
        Commands::Sync { full, node } => commands::sync::run(&wallet_path, full, node).await,
        Commands::History { limit, node } => {
            commands::history::run(&wallet_path, limit, node).await
        }
        #[cfg(feature = "ct1-archive")]
        Commands::Ct1History(args) => commands::ct1_history::run(&wallet_path, args),
        #[cfg(feature = "ct1-wallet")]
        Commands::Ct1Send(args) => commands::ct1_send::run(&wallet_path, args).await,
        #[cfg(feature = "ct1-wallet")]
        Commands::Ct1Status(args) => commands::ct1_send::status(&wallet_path, args).await,
        #[cfg(feature = "pq")]
        Commands::ExportScanner {
            output,
            historical_pq,
        } => commands::export::scanner(&wallet_path, &output, historical_pq),
        Commands::Export { output } => commands::export::run(&wallet_path, output).await,
        Commands::Nodes { discover, node } => {
            commands::nodes::run(&wallet_path, discover, node).await
        }
    }
}
