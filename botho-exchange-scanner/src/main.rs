//! Botho Exchange Scanner CLI
//!
//! A deposit detection tool for cryptocurrency exchanges.

use anyhow::{Context, Result};
use bth_address_codec::Network;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use botho_exchange_scanner::{
    batch::scan_confirmed_batch,
    config::ScannerConfig,
    output::{create_handler, OutputHandler},
    scanner::{ExchangeScanner, RpcOutput},
    subaddress::derive_subaddress_from_hex,
    sync::SyncState,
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
    Status,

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
        Commands::Scan { from_height, once } => run_scanner(&config, from_height, once).await,
        Commands::DeriveAddress { index } => derive_address(&config, index),
        Commands::DeriveAddressBatch { start, count } => {
            derive_address_batch(&config, start, count)
        }
        Commands::Status => show_status(&config),
        Commands::ValidateConfig => {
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
    let _state_lock = SyncState::lock(&config.state_file)?;
    let mut sync_state = SyncState::load(&config.state_file)?;

    sync_state.check_network(network, config.network.is_some())?;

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
                sync_state.save(&config.state_file)?;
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
    let (endpoint, tip) = verified_endpoint(client, &config.rpc_endpoints, network).await?;
    if sync_state.genesis_hash.is_none() {
        // Persist identity before the first webhook can be delivered, even if
        // the process exits before checkpointing that delivery.
        let mut bound = sync_state.clone();
        bound.genesis_hash = Some(network.genesis_hash().to_owned());
        bound.save(&config.state_file)?;
        *sync_state = bound;
    }
    if let Some(height) = from_height.take() {
        tracing::info!("Starting from specified height: {height}");
        sync_state.set_start_height(height);
    }

    // Scans only blocks that already have `min_confirmations` (#1779), at
    // most `effective_batch_size` of them (#1656), and checkpoints there.
    scan_confirmed_batch(
        scanner,
        handler,
        sync_state,
        tip,
        config.min_confirmations,
        config.effective_batch_size(),
        |start, end| get_outputs(client, endpoint, start, end),
    )
    .await
}

async fn verified_endpoint<'a>(
    client: &reqwest::Client,
    endpoints: &'a [String],
    network: Network,
) -> Result<(&'a str, u64)> {
    let mut last_error = anyhow::anyhow!("No scanner RPC endpoints configured");
    for endpoint in endpoints {
        match verified_chain_height(client, endpoint, network).await {
            Ok(height) => return Ok((endpoint, height)),
            Err(error) => {
                tracing::warn!("Skipping scanner RPC endpoint: {error}");
                last_error = error;
            }
        }
    }
    Err(last_error).context("No scanner RPC endpoint passed chain verification")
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

    // Every requested block must be served, or the checkpoint (advanced to
    // `end_height` by the caller) would skip the missing ones' deposits.
    let last = blocks
        .last()
        .and_then(|b| b.get("height"))
        .and_then(|h| h.as_u64());
    if last != Some(end_height) {
        anyhow::bail!(
            "chain_getOutputs [{start_height}, {end_height}] ended at {last:?}; \
             refusing to advance past unserved blocks"
        );
    }

    let mut outputs = Vec::new();

    for block in blocks {
        let block_height = block.get("height").and_then(|h| h.as_u64()).unwrap_or(0);

        let block_outputs = block
            .get("outputs")
            .and_then(|o| o.as_array())
            .map(|arr| arr.as_slice())
            .unwrap_or(&[]);

        for output in block_outputs {
            let tx_hash = output
                .get("txHash")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let output_index = output
                .get("outputIndex")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            let target_key = output
                .get("targetKey")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let public_key = output
                .get("publicKey")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let amount = output
                .get("amountCommitment")
                .and_then(|v| v.as_str())
                .and_then(parse_amount_le)
                .unwrap_or(0);

            // Unified ML-KEM ciphertext (issue #970): present marks a hybrid
            // output. Without it the scanner would silently miss hybrid funds.
            let kem_ciphertext = output
                .get("kemCiphertext")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            outputs.push(RpcOutput {
                tx_hash,
                output_index,
                target_key,
                public_key,
                amount,
                block_height,
                kem_ciphertext,
            });
        }
    }

    Ok(outputs)
}

fn parse_amount_le(hex_str: &str) -> Option<u64> {
    let bytes = hex::decode(hex_str).ok()?;
    if bytes.len() >= 8 {
        Some(u64::from_le_bytes(bytes[..8].try_into().ok()?))
    } else {
        None
    }
}

fn derive_address(config: &ScannerConfig, index: u64) -> Result<()> {
    let derived =
        derive_subaddress_from_hex(&config.view_private_key, &config.spend_public_key, index)?;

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

    for i in 0..count {
        let index = start + i;
        let derived =
            derive_subaddress_from_hex(&config.view_private_key, &config.spend_public_key, index)?;

        println!("{}: {}", index, derived.address_string);
    }

    Ok(())
}

fn show_status(config: &ScannerConfig) -> Result<()> {
    let state = SyncState::load(&config.state_file)?;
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
            let (url, height) = verified_endpoint(&reqwest::Client::new(), &endpoints, network)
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
