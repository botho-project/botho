//! Botho Exchange Scanner CLI
//!
//! A deposit detection tool for cryptocurrency exchanges.

mod rows;

use anyhow::{Context, Result};
use bth_address_codec::Network;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use botho_exchange_scanner::{
    batch::scan_confirmed_batch,
    config::ScannerConfig,
    output::{create_handler, OutputHandler},
    scanner::{ExchangeScanner, RpcOutput, ScannerKeys},
    sync::{ScanScope, SyncState},
};

#[derive(Parser)]
#[command(name = "botho-exchange-scanner")]
#[command(about = "Exchange deposit scanner for Botho cryptocurrency")]
#[command(version)]
struct Cli {
    /// Path to configuration file
    #[arg(short, long, default_value = "scanner.toml")]
    config: PathBuf,

    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, default_value = "info")]
    log_level: String,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the scanner in continuous mode
    Scan {
        /// Start from a specific block height (overrides saved state)
        #[arg(long)]
        from_height: Option<u64>,

        /// Run once and exit (don't poll)
        #[arg(long)]
        once: bool,

        /// Bind an older checkpoint to its original account and customer range
        #[arg(long)]
        adopt_legacy_scope: bool,

        /// Report only V2 lottery payouts with a separate checkpoint
        #[arg(long)]
        lottery_payouts_only: bool,
    },

    /// Derive a subaddress for a customer
    DeriveAddress {
        /// Subaddress index
        #[arg(short, long)]
        index: u64,
    },

    /// Derive multiple subaddresses
    DeriveAddressBatch {
        /// Starting index
        #[arg(short, long)]
        start: u64,

        /// Number of addresses to derive
        #[arg(short, long, default_value = "10")]
        count: u64,
    },

    /// Show current sync status
    Status {
        /// Show the payout checkpoint
        #[arg(long)]
        lottery_payouts_only: bool,
    },

    /// Validate configuration file
    ValidateConfig,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Initialize logging
    init_logging(&cli.log_level)?;

    // Load configuration
    let config = match ScannerConfig::from_file(&cli.config) {
        Ok(c) => c,
        Err(e) => {
            if matches!(cli.command, Commands::ValidateConfig) {
                eprintln!("Configuration validation failed: {}", e);
                std::process::exit(1);
            }
            anyhow::bail!("Failed to load config from {:?}: {}", cli.config, e);
        }
    };

    match cli.command {
        Commands::Scan {
            from_height,
            once,
            lottery_payouts_only,
            adopt_legacy_scope,
        } => {
            run_scanner(
                &config,
                from_height,
                once,
                lottery_payouts_only,
                adopt_legacy_scope,
            )
            .await
        }
        Commands::DeriveAddress { index } => derive_address(&config, index),
        Commands::DeriveAddressBatch { start, count } => {
            derive_address_batch(&config, start, count)
        }
        Commands::Status {
            lottery_payouts_only,
        } => show_status(&config, lottery_payouts_only),
        Commands::ValidateConfig => {
            ScannerKeys::from_config(&config)?;
            println!("Configuration is valid.");
            println!("  Network: {}", config.expected_network()?.chain_id());
            println!("  RPC endpoints: {:?}", config.rpc_endpoints);
            println!(
                "  Subaddress range: {} - {} ({} addresses)",
                config.subaddress_min,
                config.subaddress_max,
                config.subaddress_count()
            );
            println!("  Min confirmations: {}", config.min_confirmations);
            println!("  Output mode: {:?}", config.output_mode);
            Ok(())
        }
    }
}

fn init_logging(level: &str) -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .init();

    Ok(())
}

async fn run_scanner(
    config: &ScannerConfig,
    mut from_height: Option<u64>,
    once: bool,
    payouts_only: bool,
    adopt_legacy_scope: bool,
) -> Result<()> {
    tracing::info!("Starting exchange scanner");

    let network = config.expected_network()?;

    // Initialize scanner
    let scanner = ExchangeScanner::from_config(config)?;
    tracing::info!(
        "Scanner initialized with {} subaddresses",
        scanner.subaddress_count()
    );

    // Load or create sync state
    let checkpoint = config.checkpoint_path(payouts_only);
    let _state_lock = SyncState::lock(&checkpoint)?;
    let mut sync_state = SyncState::load(&checkpoint)?;

    sync_state.check_network(network, config.network.is_some())?;

    let account = config.hybrid.as_ref().map(|h| h.account_address.as_str());
    sync_state.check_scope(
        &ScanScope::from_scanner(&scanner),
        account,
        payouts_only,
        adopt_legacy_scope,
    )?;
    sync_state.lottery_payouts_only = payouts_only;
    sync_state.hybrid_account = account.map(str::to_owned);

    // Create output handler
    let handler = create_handler(
        &config.output_mode,
        config.webhook_url.as_deref(),
        config.database_url.as_deref(),
    )?;

    // Create HTTP client for RPC
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    // Main scanning loop
    loop {
        match scan_batch(
            &client,
            &scanner,
            handler.as_ref(),
            &mut sync_state,
            config,
            network,
            &mut from_height,
        )
        .await
        {
            Ok(deposits_found) => {
                if deposits_found > 0 {
                    tracing::info!(
                        "Found {} deposits, synced to height {}",
                        deposits_found,
                        sync_state.last_scanned_height
                    );
                }

                // Save state after each batch
                sync_state.save(&checkpoint)?;
            }
            Err(e) if once => return Err(e),
            Err(e) => {
                tracing::error!("Scan error: {}", e);
            }
        }

        if once {
            tracing::info!("Single scan complete, exiting");
            break;
        }

        // Wait before next poll
        tokio::time::sleep(std::time::Duration::from_secs(config.poll_interval_secs)).await;
    }

    Ok(())
}

async fn scan_batch(
    client: &reqwest::Client,
    scanner: &ExchangeScanner,
    handler: &dyn OutputHandler,
    sync_state: &mut SyncState,
    config: &ScannerConfig,
    network: Network,
    from_height: &mut Option<u64>,
) -> Result<u64> {
    let next_height = from_height.unwrap_or_else(|| sync_state.next_scan_height());
    let (endpoint, tip) = verified_endpoint(
        client,
        &config.rpc_endpoints,
        network,
        next_height,
        config.min_confirmations,
    )
    .await?;
    if sync_state.genesis_hash.is_none() || sync_state.scan_scope.is_none() {
        // Persist identity before the first webhook can be delivered, even if
        // the process exits before checkpointing that delivery.
        let mut bound = sync_state.clone();
        bound.genesis_hash = Some(network.genesis_hash().to_owned());
        bound.scan_scope = Some(ScanScope::from_scanner(scanner));
        bound.save(&config.checkpoint_path(sync_state.lottery_payouts_only))?;
        *sync_state = bound;
    }
    if let Some(height) = from_height.take() {
        tracing::info!("Starting from specified height: {height}");
        sync_state.set_start_height(height);
    }

    // Scans only blocks that already have `min_confirmations` (#1779), at
    // most `effective_batch_size` of them (#1656), and checkpoints there.
    let payouts_only = sync_state.lottery_payouts_only;
    scan_confirmed_batch(
        scanner,
        handler,
        sync_state,
        tip,
        config.min_confirmations,
        config.effective_batch_size(),
        |start, end| get_outputs(client, endpoint, start, end, payouts_only),
    )
    .await
}

async fn verified_endpoint<'a>(
    client: &reqwest::Client,
    endpoints: &'a [String],
    network: Network,
    next_height: u64,
    min_confirmations: u64,
) -> Result<(&'a str, u64)> {
    let mut idle = None;
    let mut last_error = anyhow::anyhow!("No scanner RPC endpoints configured");
    for endpoint in endpoints {
        match verified_chain_height(client, endpoint, network).await {
            Ok(height) => {
                if botho_exchange_scanner::sync::confirmed_tip(height, min_confirmations)
                    .is_some_and(|confirmed| confirmed >= next_height)
                {
                    return Ok((endpoint, height));
                }
                // If every verified endpoint is waiting for confirmations, the
                // batch is idle. Preserve the operator's configured order.
                idle.get_or_insert((endpoint.as_str(), height));
            }
            Err(error) => {
                tracing::warn!("Skipping scanner RPC endpoint: {error}");
                last_error = error;
            }
        }
    }
    idle.ok_or(last_error)
        .context("No scanner RPC endpoint passed chain verification")
}

async fn verified_chain_height(
    client: &reqwest::Client,
    endpoint: &str,
    network: Network,
) -> Result<u64> {
    let status = rpc_result(client, endpoint, "node_getStatus", serde_json::json!({})).await?;
    anyhow::ensure!(
        status["network"].as_str() == Some(network.chain_id()),
        "RPC network differs from the configured {}",
        network.chain_id()
    );
    let block = rpc_result(
        client,
        endpoint,
        "getBlockByHeight",
        serde_json::json!({"height": 0}),
    )
    .await?;
    anyhow::ensure!(
        block["height"].as_u64() == Some(0)
            && block["hash"].as_str() == Some(network.genesis_hash()),
        "RPC block zero differs from the expected {} genesis",
        network.chain_id()
    );
    status["chainHeight"]
        .as_u64()
        .context("Missing chain height in node status")
}

async fn rpc_result(
    client: &reqwest::Client,
    endpoint: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let response = client
        .post(endpoint)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
            "id": 1
        }))
        .send()
        .await?;
    anyhow::ensure!(
        response.status().is_success(),
        "HTTP {} from {method}",
        response.status()
    );
    let mut response: serde_json::Value = response.json().await?;
    anyhow::ensure!(
        response.get("error").is_none_or(serde_json::Value::is_null)
            && !response["result"].is_null(),
        "Missing successful result from {method}"
    );
    Ok(response["result"].take())
}

async fn get_outputs(
    client: &reqwest::Client,
    endpoint: &str,
    start_height: u64,
    end_height: u64,
    payouts_only: bool,
) -> Result<Vec<RpcOutput>> {
    let result = rpc_result(
        client,
        endpoint,
        "chain_getOutputs",
        serde_json::json!({"start_height": start_height, "end_height": end_height}),
    )
    .await?;

    // The node returns the block list as the result itself; accept a legacy
    // `{blocks: [...]}` wrapper too.
    let blocks = result
        .as_array()
        .or_else(|| result.get("blocks").and_then(|b| b.as_array()))
        .ok_or_else(|| anyhow::anyhow!("No blocks in response"))?;

    rows::decode_page(blocks, start_height, end_height, payouts_only)
}

fn derive_address(config: &ScannerConfig, index: u64) -> Result<()> {
    let derived = ScannerKeys::from_config(config)?.address(index)?;

    println!("Subaddress {}:", index);
    println!("  Address: {}", derived.address_string);
    println!("  View Public Key: {}", derived.view_public_key_hex);
    println!("  Spend Public Key: {}", derived.spend_public_key_hex);

    Ok(())
}

fn derive_address_batch(config: &ScannerConfig, start: u64, count: u64) -> Result<()> {
    println!(
        "Deriving {} subaddresses starting from index {}:",
        count, start
    );
    println!();

    let keys = ScannerKeys::from_config(config)?;
    for i in 0..count {
        let index = start
            .checked_add(i)
            .ok_or_else(|| anyhow::anyhow!("subaddress index overflow"))?;
        let derived = keys.address(index)?;

        println!("{}: {}", index, derived.address_string);
    }

    Ok(())
}

fn show_status(config: &ScannerConfig, payouts_only: bool) -> Result<()> {
    let state = SyncState::load(&config.checkpoint_path(payouts_only))?;
    println!("{}", state.summary());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    // Serve exactly the scripted methods. An output request to a rejected
    // candidate, or a missing genesis request on the selected one, fails.
    async fn endpoint(script: Vec<(&'static str, Value)>) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for (method, result) in script {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut length = None;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("content-length") {
                            length = Some(value.trim().parse::<usize>().unwrap());
                        }
                    }
                }
                let mut body = vec![0; length.unwrap()];
                reader.read_exact(&mut body).await.unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["method"], method);
                if method == "getBlockByHeight" {
                    assert_eq!(request["params"], json!({"height": 0}));
                }
                let reply =
                    json!({"jsonrpc":"2.0", "id":request["id"], "result":result}).to_string();
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                reader
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        (format!("http://{address}/rpc"), task)
    }

    async fn mainnet_tip(height: u64) -> (String, tokio::task::JoinHandle<()>) {
        let network = Network::Mainnet;
        endpoint(vec![
            (
                "node_getStatus",
                json!({"network": network.chain_id(), "chainHeight": height}),
            ),
            (
                "getBlockByHeight",
                json!({"height": 0, "hash": network.genesis_hash()}),
            ),
        ])
        .await
    }

    #[tokio::test]
    async fn scanner_prefers_first_node_with_a_confirmed_next_block() {
        let (behind, first) = mainnet_tip(440).await;
        let (ready, second) = mainnet_tip(441).await;
        let endpoints = [behind, ready];
        let (url, tip) = verified_endpoint(
            &reqwest::Client::new(),
            &endpoints,
            Network::Mainnet,
            440,
            2,
        )
        .await
        .unwrap();
        assert_eq!((url, tip), (endpoints[1].as_str(), 441));
        first.await.unwrap();
        second.await.unwrap();
    }

    #[tokio::test]
    async fn scanner_waits_when_all_verified_nodes_are_still_confirming() {
        let (preferred, first) = mainnet_tip(439).await;
        let (other, second) = mainnet_tip(440).await;
        let endpoints = [preferred, other];
        let (url, tip) = verified_endpoint(
            &reqwest::Client::new(),
            &endpoints,
            Network::Mainnet,
            440,
            2,
        )
        .await
        .unwrap();
        assert_eq!((url, tip), (endpoints[0].as_str(), 439));
        first.await.unwrap();
        second.await.unwrap();
    }

    #[tokio::test]
    async fn scanner_skips_wrong_genesis_before_selecting_a_tip() {
        let network = Network::Mainnet;
        let status = json!({"network":network.chain_id(),"chainHeight":12});
        let (bad, bad_requests) = endpoint(vec![
            ("node_getStatus", status.clone()),
            (
                "getBlockByHeight",
                json!({"height":0, "hash":Network::Testnet.genesis_hash()}),
            ),
        ])
        .await;
        let (good, good_requests) = endpoint(vec![
            ("node_getStatus", status),
            (
                "getBlockByHeight",
                json!({"height":0, "hash":network.genesis_hash()}),
            ),
        ])
        .await;
        let endpoints = [bad, good];
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (url, height) =
                verified_endpoint(&reqwest::Client::new(), &endpoints, network, 10, 2)
                    .await
                    .unwrap();
            assert_eq!((url, height), (endpoints[1].as_str(), 12));
            bad_requests.await.unwrap();
            good_requests.await.unwrap();
        })
        .await
        .unwrap();
    }
}
