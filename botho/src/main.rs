use anyhow::{Context, Result};
use bth_transaction_types::constants::Network;
use clap::{Parser, Subcommand};
use hex::FromHex;

use botho::{commands, config, telemetry};

fn cli_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        format!(
            "{} (protocol {})",
            env!("CARGO_PKG_VERSION"),
            botho::network::PROTOCOL_VERSION
        )
    })
}

#[derive(Parser)]
#[command(name = "botho")]
#[command(about = "A privacy-preserving mined cryptocurrency", long_about = None)]
#[command(version = cli_version())]
struct Cli {
    /// Use testnet (default during beta)
    #[arg(long, global = true, conflicts_with = "mainnet")]
    testnet: bool,

    /// Use mainnet (requires BOTHO_ENABLE_MAINNET=1)
    #[arg(long, global = true, conflicts_with = "testnet")]
    mainnet: bool,

    /// Path to config file (default: ~/.botho/{network}/config.toml)
    #[arg(short, long, global = true)]
    config: Option<String>,

    /// Enable verbose logging
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Commands,
}

impl Cli {
    /// Determine the network from CLI flags (defaults to testnet)
    fn network(&self) -> Network {
        if self.mainnet {
            Network::Mainnet
        } else {
            Network::Testnet
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new wallet or relay node
    Init {
        /// Recover wallet from existing mnemonic
        #[arg(long)]
        recover: bool,

        /// Create a relay node config (no wallet, for seed/infrastructure
        /// nodes)
        #[arg(long)]
        relay: bool,
    },

    /// Run the node (sync, scan wallet, optionally mine)
    Run {
        #[cfg(feature = "ct1")]
        #[command(flatten)]
        confidential: ConfidentialRun,
        /// Enable minting
        #[arg(long)]
        mint: bool,

        /// Number of minting threads (default: CPU count, capped at 16)
        #[arg(long)]
        mint_threads: Option<u32>,

        /// Keep testnet minting past the balance pause until this Unix
        /// timestamp (at most 82 hours ahead; still requires --mint or
        /// config enablement)
        #[arg(long, value_name = "UNIX_SECONDS")]
        testnet_mint_until: Option<u64>,

        /// Port for Prometheus metrics endpoint (overrides config, 0 to
        /// disable)
        #[arg(long)]
        metrics_port: Option<u16>,
    },

    /// Manage signed withdrawals waiting for ledger confirmation
    Pending {
        #[command(subcommand)]
        action: commands::pending::Action,
    },

    /// Show node and wallet status
    Status,

    /// Show wallet balance
    Balance,

    /// Show receiving address
    Address {
        /// Save address to a file (e.g. myaddress.botho)
        #[arg(long)]
        save: Option<String>,
    },

    /// Send BTH to an address
    Send {
        /// Recipient address
        address: String,

        /// Amount to send (in BTH)
        amount: String,

        /// Use ring signatures for sender privacy (hides which UTXO you spent)
        #[arg(long)]
        private: bool,

        /// Attach an encrypted memo to the transaction (max 62 bytes)
        /// Only the recipient can decrypt and read this message
        #[arg(long)]
        memo: Option<String>,
    },

    /// Back up and verify full ledger databases
    Ledger {
        #[command(subcommand)]
        action: LedgerAction,
    },

    /// Manage UTXO snapshots for fast initial sync
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },

    /// Operator tooling (read-only trust surface, #707)
    Operator {
        #[command(subcommand)]
        action: OperatorAction,
    },
}

#[cfg(feature = "ct1")]
#[derive(clap::Args, Debug)]
struct ConfidentialRun {
    /// Run the confidential block protocol with this enrolled committee.
    #[arg(long,requires_all=["ct_ledger","ct_key","ct_listen","ct_rpc"],conflicts_with_all=["testnet_mint_until","metrics_port"])]
    ct_committee: Option<std::path::PathBuf>,
    /// Separate confidential ledger directory with a pinned starting
    /// checkpoint.
    #[arg(long, requires = "ct_committee")]
    ct_ledger: Option<std::path::PathBuf>,
    /// Validator signing identity file.
    #[arg(long, requires = "ct_committee")]
    ct_key: Option<std::path::PathBuf>,
    /// Committee transport listen address.
    #[arg(long, requires = "ct_committee")]
    ct_listen: Option<libp2p::Multiaddr>,
    /// Loopback JSON-RPC address for signed wallet transactions.
    #[arg(long, requires = "ct_committee")]
    ct_rpc: Option<std::net::SocketAddr>,
    /// Network-specific address for new mining rewards.
    #[arg(long, requires = "ct_committee")]
    ct_payout: Option<String>,
}
#[cfg(feature = "ct1")]
impl ConfidentialRun {
    fn start(
        self,
        network: Network,
        committee: std::path::PathBuf,
        mint: bool,
        threads: u32,
    ) -> Result<()> {
        use anyhow::Context;
        use botho::network::ct_sync::validator::{run_live, LiveOptions};
        anyhow::ensure!(
            mint == self.ct_payout.is_some(),
            "confidential minting requires both minting enablement and --ct-payout"
        );
        let payout = self
            .ct_payout
            .as_deref()
            .map(|address| botho::address::parse_classical_address(address, network))
            .transpose()?;
        let ledger = botho::ledger::ConfidentialLedger::open(
            &self.ct_ledger.context("missing confidential ledger")?,
            network,
        )?;
        let options = LiveOptions {
            committee,
            key: self.ct_key.context("missing signer key")?,
            listen: self.ct_listen.context("missing listen address")?,
            rpc: self.ct_rpc.context("missing wallet RPC address")?,
            payout,
            threads: botho::node::minter::effective_mint_threads(threads),
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(run_live(ledger, network, options))
    }
}

#[derive(Subcommand)]
enum OperatorAction {
    /// Mint a node-verified magic-link READ token and print the dashboard URL.
    ///
    /// Reads the `[rpc.operator] read_token_secret` from the node config file.
    /// The link is a bearer credential granting READ-ONLY access to operator
    /// trust internals; it grants no write capability.
    MintReadLink {
        /// Dashboard base URL the link points at.
        #[arg(long, default_value = commands::operator::DEFAULT_DASHBOARD_URL)]
        dashboard: String,

        /// Token lifetime in seconds (default: 7 days).
        #[arg(long)]
        ttl: Option<u64>,
    },

    /// Generate an operator signing keypair (Ed25519) on this workstation.
    ///
    /// Writes a key file whose PRIVATE KEY is encrypted at rest under a
    /// MANDATORY passphrase (prompted, or from $BOTHO_OPERATOR_KEY_PASSPHRASE).
    /// Prints the public key and its `signerKeyId` fingerprint to provision
    /// into each node's `[rpc.operator] action_public_keys`. The private key
    /// never leaves this machine (#747, P4.4a).
    Keygen {
        /// Output path for the key file (default: ./operator-key.json).
        #[arg(long, short)]
        output: Option<String>,
    },
}

#[derive(Subcommand)]
enum LedgerAction {
    /// Copy a live ledger to a new data.mdb file using a consistent LMDB read
    Backup {
        #[arg(long)]
        source: std::path::PathBuf,
        #[arg(long)]
        output: std::path::PathBuf,
    },
    /// Check the stored schema, chain state and tip on the selected network
    Verify {
        #[arg(long)]
        source: std::path::PathBuf,
        /// Expected tip block hash from an independent checkpoint (64 hex
        /// digits)
        #[arg(long)]
        verify_hash: Option<String>,
    },
}

#[derive(Subcommand)]
enum SnapshotAction {
    /// Create a snapshot of the current UTXO set
    Create {
        /// Output file path for the snapshot
        #[arg(short, long)]
        output: String,
    },

    /// Load a snapshot from a file
    Load {
        /// Input file path for the snapshot
        #[arg(short, long)]
        input: String,

        /// Expected tip block hash from a trusted checkpoint (64 hex digits)
        #[arg(long)]
        verify_hash: Option<String>,

        /// Expected V2 state commitment from a trusted checkpoint (64 hex
        /// digits)
        #[arg(long)]
        verify_commitment: Option<String>,
    },

    /// Show snapshot metadata and return an error if verification fails
    Info {
        /// Snapshot file path
        file: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    // Determine network (defaults to testnet)
    let network = cli.network();

    // Validate network is enabled
    config::validate_network(network)?;

    let custom_path = cli.config.is_some();
    let config_path = cli
        .config
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| config::config_path(network));
    let uses_config = !matches!(
        &cli.command,
        Commands::Init { .. }
            | Commands::Ledger { .. }
            | Commands::Snapshot {
                action: SnapshotAction::Info { .. }
            }
            | Commands::Operator {
                action: OperatorAction::Keygen { .. }
            }
    );
    let existing_config = if uses_config {
        config::Config::load(&config_path).ok()
    } else {
        None
    };
    let network = if let Some(config) = &existing_config {
        let configured = config.network_type();
        if cli.testnet || cli.mainnet || !custom_path {
            anyhow::ensure!(
                configured == network,
                "Configuration selects {configured}, but the CLI selected {network}"
            );
        }
        config::validate_network(configured)?;
        configured
    } else {
        network
    };

    let _telemetry_guard = match &cli.command {
        Commands::Run { .. } => {
            if let Some(config) = &existing_config {
                let telemetry_config = telemetry::TelemetryConfig {
                    enabled: config.telemetry.enabled,
                    endpoint: config.telemetry.endpoint.clone(),
                    service_name: config.telemetry.service_name.clone(),
                    sampling_rate: config.telemetry.sampling_rate,
                };
                telemetry::init_tracing(&telemetry_config, cli.verbose)?
            } else {
                // Config doesn't exist yet, use basic logging
                init_basic_tracing(cli.verbose);
                None
            }
        }
        _ => {
            // Other commands use basic logging
            init_basic_tracing(cli.verbose);
            None
        }
    };

    // Show network indicator
    if network.is_production() {
        eprintln!("[MAINNET] Using production network - transactions have real value!");
    } else {
        eprintln!("[TESTNET] Using test network - coins have no real value");
    }

    // Execute command
    match cli.command {
        Commands::Init { recover, relay } => {
            commands::init::run(&config_path, recover, relay, network)
        }
        Commands::Run {
            mint,
            mint_threads,
            testnet_mint_until,
            metrics_port,
            #[cfg(feature = "ct1")]
            mut confidential,
        } => {
            #[cfg(feature = "ct1")]
            if let Some(committee) = confidential.ct_committee.take() {
                let configured = existing_config.as_ref().map(|c| &c.minting);
                return confidential.start(
                    network,
                    committee,
                    mint || configured.is_some_and(|c| c.enabled),
                    mint_threads
                        .or_else(|| configured.map(|c| c.threads))
                        .unwrap_or(0),
                );
            }
            commands::run::run(
                &config_path,
                mint,
                mint_threads,
                metrics_port,
                testnet_mint_until,
            )
        }
        Commands::Pending { action } => commands::pending::run(&config_path, action),
        Commands::Status => commands::status::run(&config_path),
        Commands::Balance => commands::balance::run(&config_path),
        Commands::Address { save } => commands::address::run(&config_path, save.as_deref()),
        Commands::Send {
            address,
            amount,
            private,
            memo,
        } => commands::send::run(&config_path, &address, &amount, private, memo.as_deref()),
        Commands::Ledger { action } => match action {
            LedgerAction::Backup { source, output } => {
                botho::ledger::backup::copy(&source, &output, network)
            }
            LedgerAction::Verify {
                source,
                verify_hash,
            } => {
                let expected = verify_hash
                    .as_deref()
                    .map(<[u8; 32]>::from_hex)
                    .transpose()
                    .context("Expected block hash must be 64 hex digits")?;
                let (height, tip_hash) = botho::ledger::backup::verify(&source, network)?;
                if let Some(expected) = expected {
                    anyhow::ensure!(
                        tip_hash == expected,
                        "Ledger tip differs from the trusted checkpoint"
                    );
                }
                println!("height={height} tip_hash={}", hex::encode(tip_hash));
                Ok(())
            }
        },
        Commands::Snapshot { action } => match action {
            SnapshotAction::Create { output } => commands::snapshot::create(&config_path, &output),
            SnapshotAction::Load {
                input,
                verify_hash,
                verify_commitment,
            } => commands::snapshot::load_with_checkpoint(
                &config_path,
                &input,
                verify_hash.as_deref(),
                verify_commitment.as_deref(),
            ),
            SnapshotAction::Info { file } => commands::snapshot::info(&file),
        },
        Commands::Operator { action } => match action {
            OperatorAction::MintReadLink { dashboard, ttl } => {
                commands::operator::mint_read_link(&config_path, &dashboard, ttl)
            }
            OperatorAction::Keygen { output } => {
                commands::operator::keygen(output.as_deref(), network)
            }
        },
    }
}

/// Initialize basic tracing without OpenTelemetry
fn init_basic_tracing(verbose: bool) {
    let level = if verbose {
        tracing::Level::DEBUG
    } else {
        tracing::Level::INFO
    };

    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .init();
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_version_reports_crate_and_protocol_version() {
        let rendered = Cli::command().render_version();
        let expected = format!(
            "botho {} (protocol {})\n",
            env!("CARGO_PKG_VERSION"),
            botho::network::PROTOCOL_VERSION
        );
        assert_eq!(rendered, expected);
        // Must preserve the `<name> ` prefix checked by
        // `scripts/check-release-runtime.sh`.
        assert!(rendered.starts_with("botho "));
    }

    #[test]
    fn bounded_testnet_minting_flag_parses_without_implicitly_enabling_minting() {
        let cli = Cli::try_parse_from([
            "botho",
            "--testnet",
            "run",
            "--testnet-mint-until",
            "1234567890",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Run {
                mint: false,
                testnet_mint_until: Some(1234567890),
                ..
            }
        ));
        assert!(Cli::try_parse_from(["botho", "run", "--testnet-mint-until", "-1"]).is_err());
    }
}
