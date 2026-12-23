//! Resilient RPC Client Pool
//!
//! Manages connections to multiple Botho nodes with:
//! - Automatic failover on errors
//! - Health-based node selection
//! - Response verification across multiple nodes for critical queries

use crate::discovery::{public_endpoints, NodeDiscovery};
use anyhow::{anyhow, Result};
use bth_address_codec::Network;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use tracing::{debug, warn};

/// Timeout for RPC requests
const RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Time allowed to check one public node before trying the next
const PUBLIC_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum number of concurrent connections
const MAX_CONNECTIONS: usize = 5;

/// JSON-RPC request ID counter
static REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// JSON-RPC 2.0 request
#[derive(Debug, Serialize)]
struct JsonRpcRequest {
    jsonrpc: &'static str,
    method: String,
    params: Value,
    id: u64,
}

/// JSON-RPC 2.0 response
#[derive(Debug, Deserialize)]
struct JsonRpcResponse<T> {
    #[allow(dead_code)]
    jsonrpc: String,
    result: Option<T>,
    error: Option<JsonRpcError>,
    #[allow(dead_code)]
    id: u64,
}

/// JSON-RPC error
#[derive(Debug, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

/// Single RPC client connection
#[derive(Debug)]
struct RpcClient {
    addr: Option<SocketAddr>,
    client: reqwest::Client,
    base_url: String,
}

impl RpcClient {
    fn new(addr: SocketAddr) -> Self {
        let client = reqwest::Client::builder()
            .timeout(RPC_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("Failed to create HTTP client");

        Self {
            addr: Some(addr),
            client,
            base_url: format!("http://{}", addr),
        }
    }

    fn pinned(endpoint: &str) -> Result<Self> {
        let url = reqwest::Url::parse(endpoint)?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
            "RPC endpoint must be an absolute HTTP(S) URL"
        );
        anyhow::ensure!(
            url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
            "RPC endpoint must not contain userinfo or a fragment"
        );
        let client = reqwest::Client::builder()
            .timeout(RPC_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            addr: None,
            client,
            base_url: url.to_string(),
        })
    }

    async fn check_network(&self, expected: Option<Network>) -> Result<(NodeStatus, u32)> {
        let (status, latency) = self.call::<NodeStatus>("node_getStatus", json!({})).await?;
        if let Some(network) = expected {
            anyhow::ensure!(
                status.network == network.chain_id(),
                "RPC node reported a different network"
            );
            let (block, _) = self
                .call::<Value>("getBlockByHeight", json!({"height": 0}))
                .await?;
            anyhow::ensure!(
                block["height"].as_u64() == Some(0)
                    && block["hash"].as_str() == Some(network.genesis_hash()),
                "RPC block zero differs from the expected {} genesis",
                network.chain_id()
            );
        }
        Ok((status, latency))
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<(T, u32)> {
        let id = REQUEST_ID.fetch_add(1, Ordering::SeqCst);
        let request = JsonRpcRequest {
            jsonrpc: "2.0",
            method: method.to_string(),
            params,
            id,
        };

        let start = Instant::now();

        let response = self
            .client
            .post(&self.base_url)
            .json(&request)
            .send()
            .await?;

        let latency = start.elapsed().as_millis() as u32;

        if !response.status().is_success() {
            return Err(anyhow!("HTTP error: {}", response.status()));
        }

        let json_response: JsonRpcResponse<T> = response.json().await?;

        if let Some(error) = json_response.error {
            return Err(anyhow!("RPC error {}: {}", error.code, error.message));
        }

        json_response
            .result
            .ok_or_else(|| anyhow!("Missing result in RPC response"))
            .map(|r| (r, latency))
    }
}

struct PinnedEndpoint {
    client: RpcClient,
    network: Network,
    verified: bool,
}

/// Pool of RPC connections with failover
pub struct RpcPool {
    /// Explicit endpoint mode never discovers, fails over, or repopulates
    /// clients.
    pinned: Option<PinnedEndpoint>,
    /// Restrict discovered clients (including replacement connections) to this
    /// chain.
    network: Option<Network>,
    /// Public nodes to try, in order, when no node on this computer answers.
    public_endpoints: Vec<String>,
    /// The public node in use. Kept apart from `pinned` because the user did
    /// not choose it, so it must never be asked which of the wallet's key
    /// images are spent. A submitted payment still reveals its own.
    public: Option<RpcClient>,
    /// Node discovery for finding new nodes
    discovery: NodeDiscovery,

    /// Active RPC clients
    clients: HashMap<SocketAddr, RpcClient>,

    /// Index of the primary (preferred) node
    primary_addr: Option<SocketAddr>,

    /// Minimum nodes to maintain connections to
    min_connections: usize,
}

impl RpcPool {
    /// Create a new RPC pool
    pub fn new(discovery: NodeDiscovery) -> Self {
        Self {
            pinned: None,
            network: None,
            public_endpoints: Vec::new(),
            public: None,
            discovery,
            clients: HashMap::new(),
            primary_addr: None,
            min_connections: 3,
        }
    }

    /// Discover nodes whose network name and block zero match the wallet.
    pub fn for_network(discovery: NodeDiscovery, network: Network) -> Self {
        Self {
            network: Some(network),
            public_endpoints: public_endpoints(network)
                .iter()
                .map(|endpoint| endpoint.to_string())
                .collect(),
            ..Self::new(discovery)
        }
    }

    /// Use only `endpoint`, which the user named. `discovery` is kept so that
    /// saving the wallet does not lose its known peers.
    pub fn for_endpoint(
        discovery: NodeDiscovery,
        endpoint: &str,
        network: Network,
    ) -> Result<Self> {
        Ok(Self {
            pinned: Some(PinnedEndpoint {
                client: RpcClient::pinned(endpoint)?,
                network,
                verified: false,
            }),
            ..Self::new(discovery)
        })
    }

    /// Use the first public node that is on the wallet's network.
    async fn connect_public(&mut self) {
        for endpoint in &self.public_endpoints {
            let Ok(client) = RpcClient::pinned(endpoint) else {
                continue;
            };
            let check = client.check_network(self.network);
            match tokio::time::timeout(PUBLIC_PROBE_TIMEOUT, check).await {
                Ok(Ok(_)) => {
                    self.public = Some(client);
                    return;
                }
                Ok(Err(e)) => debug!("Public node {endpoint} is not usable: {e}"),
                Err(_) => debug!("Public node {endpoint} did not answer in time"),
            }
        }
    }

    async fn connect_discovered(&mut self, addr: SocketAddr) {
        let client = RpcClient::new(addr);
        match client.check_network(self.network).await {
            Ok((status, latency)) => {
                debug!(
                    "Connected to {} (v{}, height {})",
                    addr, status.version, status.chain_height
                );
                self.discovery
                    .record_success(addr, latency, status.chain_height);
                self.clients.insert(addr, client);
                self.primary_addr.get_or_insert(addr);
                return;
            }
            Err(e) => debug!("Failed to connect to {}: {}", addr, e),
        }

        self.discovery.record_failure(addr);
        self.clients.remove(&addr);
        if self.primary_addr == Some(addr) {
            self.primary_addr = None;
        }
    }

    /// Connect to the selected endpoint and check its network name and block
    /// zero.
    pub async fn connect_endpoint(endpoint: &str, expected_network: &str) -> Result<Self> {
        let network = Network::from_chain_id(expected_network)
            .ok_or_else(|| anyhow!("Unrecognized wallet network"))?;
        let mut pool = Self::for_endpoint(NodeDiscovery::new(), endpoint, network)?;
        pool.connect().await?;
        Ok(pool)
    }

    /// Initialize connections to nodes
    pub async fn connect(&mut self) -> Result<()> {
        if let Some(endpoint) = &mut self.pinned {
            endpoint.verified = false;
            endpoint
                .client
                .check_network(Some(endpoint.network))
                .await
                .map_err(|e| {
                    anyhow!("Could not use the node {}: {e:#}", endpoint.client.base_url)
                })?;
            endpoint.verified = true;
            return Ok(());
        }
        self.clients.clear();
        self.public = None;
        self.primary_addr = None;
        let nodes = match self.network {
            Some(network) => self.discovery.discover_for_network(network).await,
            None => self.discovery.discover().await,
        };

        self.connect_candidates(nodes).await;

        if self.clients.is_empty() && self.public.is_none() {
            if let Some(network) = self.network {
                return Err(anyhow!(
                    "No reachable nodes matched the network and genesis for {}. \
                     Use --node <URL> to choose one.",
                    network.chain_id()
                ));
            }
            return Err(anyhow!("Failed to connect to any nodes"));
        }

        Ok(())
    }

    /// Connect to `nodes` and the public nodes in order of trust.
    async fn connect_candidates(&mut self, nodes: Vec<SocketAddr>) {
        // A node on this computer comes first, then a public node over HTTPS.
        // Peers learned from other nodes are used without HTTPS, so they only
        // join a local node or stand in when no public node answers.
        let (local, peers): (Vec<_>, Vec<_>) =
            nodes.into_iter().partition(|addr| addr.ip().is_loopback());
        for addr in local.into_iter().take(MAX_CONNECTIONS) {
            self.connect_discovered(addr).await;
        }
        if self.clients.is_empty() {
            self.connect_public().await;
        }
        if self.public.is_some() {
            return;
        }
        for addr in peers.into_iter().take(MAX_CONNECTIONS) {
            if self.clients.len() >= MAX_CONNECTIONS {
                break;
            }
            self.connect_discovered(addr).await;
        }
    }

    /// Execute an RPC call with automatic failover
    pub async fn call<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> Result<T> {
        if let Some(endpoint) = &self.pinned {
            anyhow::ensure!(
                endpoint.verified,
                "Pinned endpoint requires successful network verification"
            );
            return endpoint
                .client
                .call(method, params)
                .await
                .map(|(result, _)| result);
        }
        if let Some(client) = &self.public {
            return client.call(method, params).await.map(|(result, _)| result);
        }
        // Try primary node first
        if let Some(primary) = self.primary_addr {
            if let Some(client) = self.clients.get(&primary) {
                match client.call::<T>(method, params.clone()).await {
                    Ok((result, latency)) => {
                        self.discovery.record_success(primary, latency, 0);
                        return Ok(result);
                    }
                    Err(e) => {
                        warn!("Primary node {} failed: {}", primary, e);
                        self.discovery.record_failure(primary);
                    }
                }
            }
        }

        // Try other nodes
        let addrs: Vec<_> = self.clients.keys().cloned().collect();
        for addr in addrs {
            if Some(addr) == self.primary_addr {
                continue; // Already tried
            }

            if let Some(client) = self.clients.get(&addr) {
                match client.call::<T>(method, params.clone()).await {
                    Ok((result, latency)) => {
                        self.discovery.record_success(addr, latency, 0);
                        // Promote this node to primary
                        self.primary_addr = Some(addr);
                        return Ok(result);
                    }
                    Err(e) => {
                        debug!("Node {} failed: {}", addr, e);
                        self.discovery.record_failure(addr);
                    }
                }
            }
        }

        Err(anyhow!("All nodes failed"))
    }

    /// Execute an RPC call and verify across multiple nodes
    ///
    /// Used for critical queries where we want to detect lying nodes.
    pub async fn call_verified<T>(&mut self, method: &str, params: Value) -> Result<T>
    where
        T: DeserializeOwned + PartialEq + Clone,
    {
        anyhow::ensure!(
            self.pinned.is_none() && self.public.is_none(),
            "A single endpoint cannot provide multi-node verification"
        );
        let mut results: Vec<(SocketAddr, T)> = Vec::new();

        let addrs: Vec<_> = self.clients.keys().cloned().collect();
        for addr in addrs {
            if let Some(client) = self.clients.get(&addr) {
                match client.call::<T>(method, params.clone()).await {
                    Ok((result, latency)) => {
                        self.discovery.record_success(addr, latency, 0);
                        results.push((addr, result));
                    }
                    Err(e) => {
                        debug!("Node {} failed during verification: {}", addr, e);
                        self.discovery.record_failure(addr);
                    }
                }
            }
        }

        if results.is_empty() {
            return Err(anyhow!("No nodes responded"));
        }

        // Find majority result
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for (i, (_, result)) in results.iter().enumerate() {
            for (j, (_, other)) in results.iter().enumerate() {
                if i != j && result == other {
                    *counts.entry(i).or_default() += 1;
                }
            }
        }

        // Return the result with most matches, or first if all different
        let best_idx = counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(idx, _)| idx)
            .unwrap_or(0);

        Ok(results.remove(best_idx).1)
    }

    /// Get node status
    pub async fn get_node_status(&mut self) -> Result<NodeStatus> {
        self.call("node_getStatus", json!({})).await
    }

    /// Get chain info
    pub async fn get_chain_info(&mut self) -> Result<ChainInfo> {
        self.call("getChainInfo", json!({})).await
    }

    /// Get every block's outputs in `[start_height, end_height]` (for wallet
    /// sync and decoy-ring building).
    ///
    /// The node caps one `chain_getOutputs` call at `MAX_GET_OUTPUTS_BLOCKS`
    /// (1000) blocks and clamps a longer request (#1656), so this pages: it
    /// re-requests from the last served height + 1 until it reaches
    /// `end_height` or the node returns an empty page (past the tip). Callers
    /// asking for `[0, tip]` therefore still get the whole range rather than
    /// silently only its first 1000 blocks. Against an uncapped (older) node
    /// the first page already covers the range.
    pub async fn get_outputs(
        &mut self,
        start_height: u64,
        end_height: u64,
    ) -> Result<Vec<BlockOutputs>> {
        let mut blocks: Vec<BlockOutputs> = Vec::new();
        let mut next = start_height;
        while next <= end_height {
            let page: Vec<BlockOutputs> = self
                .call(
                    "chain_getOutputs",
                    json!({
                        "start_height": next,
                        "end_height": end_height
                    }),
                )
                .await?;
            let last = page.last().map(|b| b.height);
            blocks.extend(page);
            match next_outputs_page(next, end_height, last)? {
                Some(height) => next = height,
                None => break,
            }
        }
        Ok(blocks)
    }

    /// Older nodes only expose a per-wallet image lookup. Never send the
    /// wallet's image set to a dynamically discovered remote peer or
    /// through failover.
    pub(crate) async fn wallet_spend_status(
        &self,
        images: &[String],
        tip: &ChainInfo,
    ) -> Result<Vec<bool>> {
        let local;
        let client = if let Some(endpoint) = &self.pinned {
            anyhow::ensure!(
                endpoint.verified,
                "Pinned endpoint requires successful network verification"
            );
            &endpoint.client
        } else {
            let addr = self
                .clients
                .keys()
                .find(|addr| addr.ip().is_loopback())
                .ok_or_else(|| {
                    anyhow!("Wallet spend data unavailable. Use an upgraded node or a local node.")
                })?;
            // A redirect from a loopback endpoint must not forward the query to another
            // host.
            local = RpcClient::pinned(&format!("http://{addr}"))?;
            &local
        };
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Status {
            key_image: String,
            spent: bool,
            pending: bool,
            error: Option<String>,
        }
        let verify_anchor = || async {
            let (block, _) = client
                .call::<Value>("getBlockByHeight", json!({"height":tip.height}))
                .await?;
            anyhow::ensure!(
                block["hash"].as_str() == Some(tip.tip_hash.as_str()),
                "Wallet scan tip changed"
            );
            Ok::<_, anyhow::Error>(())
        };
        verify_anchor().await?;
        let mut spent = Vec::with_capacity(images.len());
        for chunk in images.chunks(128) {
            let (rows, _) = client
                .call::<Vec<Status>>("chain_areKeyImagesSpent", json!({"keyImages":chunk}))
                .await?;
            anyhow::ensure!(
                rows.len() == chunk.len(),
                "Incomplete wallet spend response"
            );
            for (row, image) in rows.into_iter().zip(chunk) {
                anyhow::ensure!(
                    row.error.is_none() && row.key_image == *image,
                    "Invalid wallet spend response"
                );
                spent.push(row.spent || row.pending);
            }
        }
        verify_anchor().await?;
        Ok(spent)
    }

    /// Submit a signed transaction
    pub async fn submit_transaction(&mut self, tx_hex: &str) -> Result<String> {
        let result: SubmitTxResult = self.call("tx_submit", json!({ "tx_hex": tx_hex })).await?;
        Ok(result.tx_hash)
    }

    /// Get fee estimate
    pub async fn estimate_fee(&mut self, priority: &str) -> Result<u64> {
        let result: FeeEstimate = self
            .call("tx_estimateFee", json!({ "priority": priority }))
            .await?;
        Ok(result.recommended_fee)
    }

    /// Price an encoded transaction using a copy with the spend authorizations
    /// removed.
    pub async fn quote_draft_fee(
        &mut self,
        tx_hex: &str,
    ) -> Result<crate::fee_estimation::DraftFeeQuote> {
        self.quote_transfer_fee(bincode::deserialize(&hex::decode(tx_hex)?)?)
            .await
    }

    pub(crate) async fn quote_transfer_fee(
        &mut self,
        draft: bth_transaction_clsag::Transaction,
    ) -> Result<crate::fee_estimation::DraftFeeQuote> {
        let pricing_hex = crate::transaction::fee_quote_hex(draft)?;
        self.call("estimateFee", json!({ "tx_hex": pricing_hex }))
            .await
    }

    /// Get current network fee rate.
    ///
    /// Returns the dynamic base fee rate from the network, including congestion
    /// information. Wallets should use this to update their local FeeEstimator.
    pub async fn get_fee_rate(&mut self) -> Result<NetworkFeeRate> {
        self.call("fee_getRate", json!({})).await
    }

    /// Get connected peers from a node (for gossip discovery)
    pub async fn get_peers(&mut self) -> Result<Vec<SocketAddr>> {
        let result: PeersResult = self.call("network_getPeers", json!({})).await?;
        Ok(result.peers)
    }

    /// Request testnet coins from the faucet
    ///
    /// Sends a faucet_request RPC with the wallet address and returns
    /// the transaction hash and amount dispensed.
    pub async fn faucet_request(&mut self, address: &str) -> Result<FaucetRequestResult> {
        self.call("faucet_request", json!({ "address": address }))
            .await
    }

    // ========================================================================
    // Exchange Integration Methods
    // ========================================================================

    /// Get transaction by hash (for exchange integration)
    ///
    /// Returns transaction info including status, block height, and
    /// confirmations.
    pub async fn get_transaction(&mut self, tx_hash: &str) -> Result<TransactionInfo> {
        self.call("getTransaction", json!({ "tx_hash": tx_hash }))
            .await
    }

    /// Get transaction status (lightweight version)
    ///
    /// Returns just the confirmation status without full transaction details.
    pub async fn get_transaction_status(&mut self, tx_hash: &str) -> Result<TransactionStatus> {
        self.call("getTransactionStatus", json!({ "tx_hash": tx_hash }))
            .await
    }

    /// Validate a Botho address
    ///
    /// Returns address info including network and type (classical/quantum).
    pub async fn validate_address(&mut self, address: &str) -> Result<AddressValidation> {
        self.call("validateAddress", json!({ "address": address }))
            .await
    }

    /// Get mutable reference to discovery
    pub fn discovery_mut(&mut self) -> &mut NodeDiscovery {
        &mut self.discovery
    }

    /// Get reference to discovery
    pub fn discovery(&self) -> &NodeDiscovery {
        &self.discovery
    }

    /// Get number of connected clients
    pub fn connected_count(&self) -> usize {
        if let Some(endpoint) = &self.pinned {
            usize::from(endpoint.verified)
        } else {
            self.clients.len() + usize::from(self.public.is_some())
        }
    }

    /// Say which node or nodes the wallet is relying on
    pub fn describe_connection(&self) -> String {
        let endpoint = self.pinned.as_ref().map(|endpoint| &endpoint.client);
        if let Some(client) = endpoint.or(self.public.as_ref()) {
            return client.base_url.clone();
        }
        let mut nodes: Vec<_> = self.clients.keys().map(SocketAddr::to_string).collect();
        nodes.sort();
        nodes.join(", ")
    }

    /// Ensure we have enough connections
    pub async fn maintain_connections(&mut self) -> Result<()> {
        if self.pinned.is_some() || self.public.is_some() {
            return self.connect().await;
        }
        // Remove dead clients
        let dead: Vec<_> = self
            .clients
            .keys()
            .filter(|addr| {
                self.discovery
                    .get_health(addr)
                    .map(|h| h.failures >= 3)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();

        for addr in dead {
            self.clients.remove(&addr);
            if self.primary_addr == Some(addr) {
                self.primary_addr = None;
            }
        }

        // Add new connections if needed
        if self.clients.len() < self.min_connections {
            let best_nodes = self.discovery.get_best_nodes(MAX_CONNECTIONS);

            for addr in best_nodes {
                if self.clients.contains_key(&addr) {
                    continue;
                }

                self.connect_discovered(addr).await;
            }
        }

        Ok(())
    }
}

// Response types for RPC calls

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NodeStatus {
    pub version: String,
    pub network: String,
    pub uptime_seconds: u64,
    pub sync_status: String,
    pub chain_height: u64,
    pub tip_hash: String,
    pub peer_count: usize,
    pub mempool_size: usize,
    pub minting_active: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChainInfo {
    pub height: u64,
    pub tip_hash: String,
    pub difficulty: u64,
    /// Total picocredits mined. The node emits this as a decimal string
    /// because the u128 value exceeds JS's 2^53 safe-integer limit
    /// (botho/src/rpc/mod.rs, `getChainInfo` handler). Callers that need a
    /// numeric value should parse it (e.g. `.parse::<u128>()`).
    pub total_mined: String,
    pub mempool_size: usize,
    pub mempool_fees: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BlockOutputs {
    pub height: u64,
    pub outputs: Vec<TxOutput>,
}

/// Canonical ledger location, separate from the legacy RPC identifier.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LedgerOutpoint {
    pub tx_hash: String,
    pub output_index: u32,
}

use bth_transaction_clsag::lottery_v2::crypto_output_index;

/// The only lottery-context wire version a wallet accepts (#1286 / #1641).
pub const LOTTERY_CONTEXT_VERSION: u8 = bth_transaction_clsag::lottery_v2::CONTEXT_VERSION;

/// Where to resume a paged `chain_getOutputs` scan of `[.., end]` after a page
/// requested from `requested` whose last block is `last` (#1656).
///
/// `None` = done: the page was empty (past the tip) or reached `end`.
/// A page whose last height is below `requested` cannot make progress and is
/// an error rather than an infinite loop.
pub fn next_outputs_page(requested: u64, end: u64, last: Option<u64>) -> Result<Option<u64>> {
    match last {
        None => Ok(None),
        Some(height) if height < requested => Err(anyhow!(
            "chain_getOutputs page from {requested} ended at {height}: no progress"
        )),
        Some(height) if height >= end => Ok(None),
        Some(height) => Ok(Some(height + 1)),
    }
}

/// V2 lottery payout derivation context, as emitted by `chain_getOutputs` on
/// a V2 chain (frozen contract, #1641).
///
/// The payout's one-time key is `P = P_base + T·G`, where `P_base` is the
/// winner's original one-time key at derivation index `baseIndex` and `T` is
/// the cumulative `tweak` scalar. A wallet scans the base target `P − T·G` at
/// `baseIndex` and recovers `x_base + T`, which must satisfy `x·G = P`.
///
/// # Trust model ("trusts own node")
///
/// The wallet cannot authenticate this context against the chain: it does
/// not check the block's V2 body root. It takes the context from the node it
/// talks to. That is safe for the wallet's funds, because a forged context
/// can only cause one of two outcomes:
///
/// - **A missed payout.** A forged tweak or base index moves the base target
///   off the wallet's keys, so the ownership check fails and nothing is
///   discovered.
/// - **A spend the ledger rejects.** Recovery always proves `x·G = P` for the
///   row's own target `P`, so the wallet never signs with a key for a target it
///   does not control. A context that passes that check for a target the chain
///   does not hold yields a ring the honest ledger refuses.
///
/// It cannot make the wallet sign for someone else's output or leak a key.
/// Point the wallet at a node you run when payout discovery must be complete.
pub use bth_transaction_clsag::lottery_v2::LotteryContext;

pub(crate) use bth_transaction_clsag::lottery_v2::OutputDerivation;

/// Resolve a row's derivation from its additive metadata.
///
/// - A row with a lottery context must be a well-formed, non-coinbase lottery
///   row whose `cryptoOutputIndex`, if present, equals `baseIndex`.
/// - A row without a context keeps the context-free contract of
///   [`crypto_output_index`]. That includes legacy V1 lottery receipts, which
///   stay scannable for accounting but never canonical or spendable (#1450).
pub(crate) fn output_derivation(
    index: u32,
    coinbase: bool,
    lottery: bool,
    explicit: Option<u32>,
    context: Option<&LotteryContext>,
) -> Option<OutputDerivation> {
    match context {
        Some(wire) => {
            let context = wire.derivation()?;
            if !lottery
                || coinbase
                || index == u32::MAX
                || explicit.is_some_and(|value| value != context.base_index)
            {
                return None;
            }
            Some(OutputDerivation::LotteryV2 { context })
        }
        None => crypto_output_index(index, coinbase, explicit)
            .map(|index| OutputDerivation::Direct { index }),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TxOutput {
    // Node emits `txHash` (botho/src/rpc/mod.rs, chain_getOutputs handler).
    pub tx_hash: String,
    // Node emits `outputIndex`.
    pub output_index: u32,
    /// Optional derivation index; absent on older nodes and legacy lottery
    /// rows. On a V2 lottery row it equals `lotteryContext.baseIndex`, not
    /// `outputIndex`.
    #[serde(default)]
    pub crypto_output_index: Option<u32>,
    /// Explicit existing RPC discriminator, needed for old-node compatibility.
    #[serde(default)]
    pub coinbase: bool,
    /// Lottery payout discriminator. Legacy (context-less) payouts reuse a
    /// winner's target key with a different amount: they cannot be decoys for
    /// the ledger's first-target lookup and are never spendable. V2 payouts
    /// carry a [`LotteryContext`] and a distinct target.
    #[serde(default)]
    pub lottery: bool,
    /// V2 payout derivation context (#1641). `None` on ordinary rows and on
    /// legacy lottery rows.
    #[serde(default)]
    pub lottery_context: Option<LotteryContext>,
    /// V2 payout's winning outpoint, `"<hash>:<index>"`. Informational only.
    #[serde(default)]
    pub winner_outpoint: Option<String>,
    /// Additive canonical ledger identity. Never substitutes for crypto index.
    #[serde(default)]
    pub ledger_outpoint: Option<LedgerOutpoint>,
    /// One-time target key (stealth spend key)
    pub target_key: String,
    /// Ephemeral public key (for DH derivation)
    pub public_key: String,
    /// Amount commitment (or plaintext amount)
    pub amount_commitment: String,
    /// Cluster tags for progressive fee calculation.
    /// Array of [cluster_id, weight] pairs where weight is parts per million.
    #[serde(default)]
    pub cluster_tags: Vec<[u64; 2]>,
    /// Unified ML-KEM-768 ciphertext (1088 bytes, hex-encoded), emitted by the
    /// node as `kemCiphertext` on the single hybrid scan path (issue #970).
    /// `None` for a classical/legacy KEM-less output. The scanner decapsulates
    /// this with the wallet's derived ML-KEM secret to detect hybrid outputs;
    /// there is no longer a separate `is_pq_output` flag — presence of the
    /// ciphertext IS the hybrid marker.
    #[serde(default)]
    pub kem_ciphertext: Option<String>,
}

impl TxOutput {
    /// This row's derivation, or `None` for inconsistent metadata.
    pub(crate) fn derivation(&self) -> Option<OutputDerivation> {
        output_derivation(
            self.output_index,
            self.coinbase,
            self.lottery,
            self.crypto_output_index,
            self.lottery_context.as_ref(),
        )
    }

    /// A V2 lottery payout with a well-formed context.
    pub fn is_v2_lottery(&self) -> bool {
        matches!(self.derivation(), Some(OutputDerivation::LotteryV2 { .. }))
    }

    /// A legacy lottery receipt: flagged `lottery` but with no context.
    /// Retained for accounting, never canonical or spendable (#1450).
    pub fn is_legacy_lottery(&self) -> bool {
        self.lottery && self.lottery_context.is_none()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitTxResult {
    tx_hash: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeeEstimate {
    #[allow(dead_code)]
    minimum_fee: u64,
    recommended_fee: u64,
    #[allow(dead_code)]
    high_priority_fee: u64,
}

#[derive(Debug, Deserialize)]
struct PeersResult {
    peers: Vec<SocketAddr>,
}

/// Result of a faucet request
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaucetRequestResult {
    /// Whether the request was successful
    pub success: bool,
    /// Transaction hash (only if successful)
    #[serde(default)]
    pub tx_hash: String,
    /// Amount dispensed in picocredits (as string)
    #[serde(default)]
    pub amount: String,
    /// Formatted amount (e.g., "10.000000 BTH")
    #[serde(default)]
    pub amount_formatted: String,
}

/// Network fee rate information returned by fee_getRate.
///
/// Wallets should cache this information and refresh periodically
/// to ensure accurate fee estimation.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkFeeRate {
    /// Current base fee rate in picocredits per byte.
    pub base_rate: u64,

    /// Minimum possible base rate (floor).
    pub base_min: u64,

    /// Maximum possible base rate (ceiling).
    pub base_max: u64,

    /// Current multiplier (base_rate / base_min).
    pub multiplier: f64,

    /// Network congestion level (0.0 to 1.0).
    pub congestion: f64,

    /// Target block fullness threshold.
    pub target_fullness: f64,

    /// Whether dynamic fee adjustment is active.
    pub adjustment_active: bool,

    /// Estimated blocks until fees return to minimum.
    pub blocks_to_recovery: usize,
}

// ============================================================================
// Exchange Integration Response Types
// ============================================================================

/// Transaction information returned by getTransaction
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransactionInfo {
    /// Transaction hash (hex)
    pub tx_hash: String,
    /// Transaction status: "pending", "confirmed", or "unknown"
    pub status: String,
    /// Block height (null if pending)
    pub block_height: Option<u64>,
    /// Number of confirmations (0 if pending)
    pub confirmations: u64,
    /// Whether the transaction is in the mempool
    pub in_mempool: bool,
    /// Transaction type: "simple" or "ring"
    #[serde(rename = "type")]
    pub tx_type: Option<String>,
    /// Transaction fee in picocredits
    pub fee: Option<u64>,
    /// Number of outputs
    pub output_count: Option<usize>,
    /// Total output amount in picocredits
    pub total_output: Option<u64>,
    /// Block height when transaction was created
    pub created_at_height: Option<u64>,
}

/// Transaction status returned by getTransactionStatus
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransactionStatus {
    /// Transaction hash (hex)
    pub tx_hash: String,
    /// Transaction status: "pending", "confirmed", or "unknown"
    pub status: String,
    /// Number of confirmations (0 if pending or unknown)
    pub confirmations: u64,
    /// Whether the transaction is confirmed (at least 1 confirmation)
    pub confirmed: bool,
}

/// Address validation result returned by validateAddress
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressValidation {
    /// Whether the address is valid
    pub valid: bool,
    /// The address (canonical form if valid, original if invalid)
    pub address: String,
    /// Network name: "Mainnet" or "Testnet" (only if valid)
    pub network: Option<String>,
    /// Address type: "classical" or "quantum" (only if valid)
    #[serde(rename = "type")]
    pub address_type: Option<String>,
    /// Whether this is a quantum-safe address (only if valid)
    pub is_quantum: Option<bool>,
    /// Error message (only if invalid)
    pub error: Option<String>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn pinned_endpoint_rejects_ambiguous_urls() {
        for endpoint in [
            "file:///tmp/rpc",
            "http://user:password@localhost/rpc",
            "https://localhost/rpc#fragment",
            "localhost:17101",
        ] {
            assert!(RpcClient::pinned(endpoint).is_err(), "{endpoint}");
        }
        let client = RpcClient::pinned("https://example.invalid/custom/rpc?route=wallet").unwrap();
        assert_eq!(
            client.base_url,
            "https://example.invalid/custom/rpc?route=wallet"
        );
        assert!(client.addr.is_none());
    }

    async fn fixture_endpoint(
        responses: Vec<String>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = vec![0; 8192];
                let count = stream.read(&mut bytes).await.unwrap();
                requests.push(String::from_utf8_lossy(&bytes[..count]).into_owned());
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            requests
        });
        (format!("http://{addr}/explicit/rpc"), task)
    }

    fn rpc_response(result: Value) -> String {
        let body = json!({"jsonrpc":"2.0", "id":1, "result":result}).to_string();
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn status_response(network: &str) -> String {
        rpc_response(json!({
            "version":"fixture", "network":network, "uptimeSeconds":0,
            "syncStatus":"synced", "chainHeight":0, "tipHash":"00",
            "peerCount":0,"mempoolSize":0,"mintingActive":false
        }))
    }

    fn testnet_responses() -> Vec<String> {
        vec![
            status_response("botho-testnet"),
            rpc_response(json!({"height": 0, "hash": Network::Testnet.genesis_hash()})),
        ]
    }

    #[tokio::test]
    async fn discovered_and_replacement_clients_must_report_the_wallet_network() {
        let (wrong_url, wrong_request) =
            fixture_endpoint(vec![status_response("botho-mainnet")]).await;
        let (right_url, right_request) = fixture_endpoint(testnet_responses()).await;
        let addr = |url: &str| -> SocketAddr {
            url.strip_prefix("http://")
                .unwrap()
                .split('/')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        let wrong = addr(&wrong_url);
        let right = addr(&right_url);
        let mut pool =
            RpcPool::for_network(NodeDiscovery::new(), bth_address_codec::Network::Testnet);
        pool.connect_discovered(wrong).await;
        assert!(wrong_request.await.unwrap()[0].contains("node_getStatus"));
        assert!(pool.clients.is_empty());
        // Maintenance can also learn a node after the first connection.
        pool.discovery.add_peers(&[right]);
        pool.maintain_connections().await.unwrap();
        assert!(right_request.await.unwrap()[1].contains("getBlockByHeight"));
        assert_eq!(pool.connected_count(), 1);
        assert_eq!(pool.primary_addr, Some(right));
        assert!(!pool.clients.contains_key(&wrong));
    }

    #[tokio::test]
    async fn pinned_wallet_requires_its_own_block_zero() {
        for block in [
            json!({"height":0, "hash":Network::Testnet.genesis_hash()}),
            json!({"height":1, "hash":Network::Mainnet.genesis_hash()}),
            json!({}),
        ] {
            let (url, server) =
                fixture_endpoint(vec![status_response("botho-mainnet"), rpc_response(block)]).await;
            let err = RpcPool::connect_endpoint(&url, "botho-mainnet")
                .await
                .err()
                .unwrap();
            assert!(err.to_string().contains("genesis"));
            assert!(server.await.unwrap()[1].contains("getBlockByHeight"));
        }
    }

    #[tokio::test]
    async fn failed_recheck_revokes_the_pinned_endpoint_until_it_recovers() {
        let mut responses = testnet_responses();
        responses.extend([
            status_response("botho-testnet"),
            rpc_response(json!({"height": 0, "hash": Network::Mainnet.genesis_hash()})),
        ]);
        responses.extend(testnet_responses());
        let (url, server) = fixture_endpoint(responses).await;
        let mut pool = RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .unwrap();
        assert!(pool.maintain_connections().await.is_err());
        assert_eq!(pool.connected_count(), 0);
        assert!(pool
            .get_node_status()
            .await
            .unwrap_err()
            .to_string()
            .contains("requires successful network verification"));
        pool.connect().await.unwrap();
        assert_eq!(pool.connected_count(), 1);
        assert_eq!(server.await.unwrap().len(), 6);
    }

    #[tokio::test]
    async fn pinned_endpoint_matches_network_and_never_fails_over() {
        let (url, server) = fixture_endpoint(testnet_responses()).await;
        let mut pool = RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .unwrap();
        let request = server.await.unwrap();
        assert!(request
            .iter()
            .all(|r| r.starts_with("POST /explicit/rpc HTTP/1.1")));
        assert_eq!(pool.connected_count(), 1);
        assert!(pool.clients.is_empty());
        assert!(pool.get_node_status().await.is_err()); // fixture listener is gone
        assert!(pool.connect().await.is_err());
        assert!(pool.maintain_connections().await.is_err());
        assert!(pool.clients.is_empty());
        assert!(pool
            .call_verified::<Value>("node_getStatus", json!({}))
            .await
            .is_err());
    }

    /// A testnet node that answers any number of status and genesis requests.
    async fn testnet_node() -> String {
        rpc_fixture(|request| match request["method"].as_str().unwrap() {
            "node_getStatus" => json!({
                "version":"fixture", "network":"botho-testnet", "uptimeSeconds":0,
                "syncStatus":"synced", "chainHeight":0, "tipHash":"00",
                "peerCount":0,"mempoolSize":0,"mintingActive":false
            }),
            "getBlockByHeight" => json!({"height":0,"hash":Network::Testnet.genesis_hash()}),
            other => panic!("unexpected method {other}"),
        })
        .await
    }

    /// Try only `endpoints`, so a real node on this computer cannot interfere.
    async fn connect_public_only(endpoints: &[&str]) -> RpcPool {
        let mut pool = RpcPool::for_network(NodeDiscovery::new(), Network::Testnet);
        pool.public_endpoints = endpoints.iter().map(|url| url.to_string()).collect();
        pool.connect_public().await;
        pool
    }

    #[tokio::test]
    async fn public_node_must_match_the_network_and_bad_ones_are_skipped() {
        let (wrong, _server) = fixture_endpoint(vec![status_response("botho-mainnet")]).await;
        let right = testnet_node().await;
        let mut pool = connect_public_only(&["http://127.0.0.1:1/rpc", &wrong, &right]).await;
        assert_eq!(pool.describe_connection(), right);
        assert_eq!(pool.connected_count(), 1);
        assert_eq!(
            pool.get_node_status().await.unwrap().network,
            "botho-testnet"
        );
        assert!(pool
            .call_verified::<Value>("node_getStatus", json!({}))
            .await
            .is_err());

        let pool = connect_public_only(&["http://127.0.0.1:1/rpc"]).await;
        assert_eq!(pool.connected_count(), 0);
    }

    /// The user did not choose the public node, so it must not be asked about
    /// the wallet's own key images.
    #[tokio::test]
    async fn public_node_never_receives_wallet_key_images() {
        let right = testnet_node().await;
        let pool = connect_public_only(&[&right]).await;
        assert_eq!(pool.connected_count(), 1);
        let tip = ChainInfo {
            height: 1,
            tip_hash: "test-tip".into(),
            difficulty: 1,
            total_mined: "0".into(),
            mempool_size: 0,
            mempool_fees: 0,
        };
        let err = pool
            .wallet_spend_status(&["00".repeat(32)], &tip)
            .await
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Use an upgraded node or a local node"));
    }

    #[tokio::test]
    async fn local_node_then_public_node_then_saved_peers() {
        let addr = |url: &str| -> SocketAddr {
            url.trim_start_matches("http://")
                .trim_end_matches("/rpc")
                .parse()
                .unwrap()
        };
        let local = addr(&testnet_node().await);
        let public = testnet_node().await;
        let saved: SocketAddr = "192.0.2.1:17101".parse().unwrap();
        let mut pool = RpcPool::for_network(NodeDiscovery::new(), Network::Testnet);

        // Both nodes work, so only the order decides.
        pool.public_endpoints = vec![public.clone()];
        pool.connect_candidates(vec![local]).await;
        assert!(pool.public.is_none());
        assert_eq!(pool.describe_connection(), local.to_string());

        // Without a local node, the saved peer is not even tried.
        pool.clients.clear();
        pool.connect_candidates(vec![saved]).await;
        assert_eq!(pool.describe_connection(), public);
        assert!(pool.discovery().get_health(&saved).is_none());
    }

    #[tokio::test]
    async fn named_node_is_the_only_one_used_and_keeps_known_peers() {
        let peer: SocketAddr = "192.0.2.1:17101".parse().unwrap();
        let known = || {
            let mut discovery = NodeDiscovery::new();
            discovery.add_peers(&[peer]);
            discovery
        };
        let node = testnet_node().await;
        let mut pool = RpcPool::for_endpoint(known(), &node, Network::Testnet).unwrap();
        pool.connect().await.unwrap();
        assert_eq!(pool.describe_connection(), node);
        assert!(pool.discovery().known_peers().contains(&peer));

        let dead = "http://127.0.0.1:1/rpc";
        let mut pool = RpcPool::for_endpoint(known(), dead, Network::Testnet).unwrap();
        let err = pool.connect().await.unwrap_err();
        assert!(err.to_string().contains(dead));
        assert!(pool.clients.is_empty() && pool.public.is_none());
    }

    pub(crate) async fn rpc_fixture(reply: impl Fn(&Value) -> Value + Send + 'static) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0u8; 4096];
                // Read headers + Content-Length body.
                let body = loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break None;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if let Some(split) = text.find("\r\n\r\n") {
                        let len = text[..split]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= split + 4 + len {
                            break Some(text[split + 4..split + 4 + len].to_string());
                        }
                    }
                };
                let Some(body) = body else { continue };
                let request: Value = serde_json::from_str(&body).unwrap();
                let result = reply(&request);
                let body =
                    json!({"jsonrpc":"2.0","id":request["id"].clone(),"result":result}).to_string();
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        format!("http://{addr}/rpc")
    }

    /// A loopback node that caps `chain_getOutputs` at `cap` blocks and has
    /// blocks `0..=tip`, one output each (`txHash` = the height). Serves
    /// `node_getStatus` too, so `connect_endpoint` works. Counts the
    /// `chain_getOutputs` calls it answered.
    async fn capped_outputs_node(
        tip: u64,
        cap: u64,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let url = rpc_fixture(move |request| match request["method"].as_str().unwrap() {
            "node_getStatus" => json!({
                "version":"fixture", "network":"botho-testnet", "uptimeSeconds":0,
                "syncStatus":"synced", "chainHeight":tip, "tipHash":"00",
                "peerCount":0,"mempoolSize":0,"mintingActive":false
            }),
            "getBlockByHeight" => {
                assert_eq!(request["params"]["height"], 0);
                json!({"height":0,"hash":Network::Testnet.genesis_hash()})
            }
            "chain_getOutputs" => {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let start = request["params"]["start_height"].as_u64().unwrap();
                let end = request["params"]["end_height"].as_u64().unwrap();
                let end = end.min(start.saturating_add(cap - 1));
                let blocks: Vec<Value> = (start..=end)
                    .take_while(|h| *h <= tip)
                    .map(|h| {
                        json!({"height": h, "outputs": [{
                            "txHash": format!("{h:064x}"), "outputIndex": 0,
                            "targetKey": "aa", "publicKey": "bb",
                            "amountCommitment": "0100000000000000", "clusterTags": [],
                        }]})
                    })
                    .collect();
                json!(blocks)
            }
            other => panic!("unexpected method {other}"),
        })
        .await;
        (url, calls)
    }

    #[tokio::test]
    async fn full_balance_scan_removes_confirmed_and_pending_spends_across_pages() {
        use crate::{
            keys::WalletKeys,
            lottery_fixtures::ordinary_row,
            transaction::{wallet_balance_snapshot, WalletScanner},
        };
        use bth_crypto_ring_signature::KeyImage;
        use bth_transaction_clsag::TxOutput as SignedOutput;
        let keys = WalletKeys::generate().unwrap();
        let rows: Vec<_> = (1..=3u8)
            .map(|n| {
                ordinary_row(
                    &SignedOutput::new(n as u64, &keys.public_address()),
                    [n; 32],
                    0,
                )
            })
            .collect();
        let block: BlockOutputs =
            serde_json::from_value(json!({"height":99,"outputs":rows})).unwrap();
        let images: Vec<_> = WalletScanner::new(&keys)
            .scan_outputs(&[block])
            .iter()
            .map(|o| hex::encode(KeyImage::from(&o.recover_spend_key(&keys).unwrap()).as_bytes()))
            .collect();
        assert_eq!(images.len(), 3);
        let url=rpc_fixture(move |req| {
            let params=&req["params"];
            match req["method"].as_str().unwrap() {
                "node_getStatus"=>json!({"version":"fixture","network":"botho-testnet","uptimeSeconds":0,
                    "syncStatus":"synced","chainHeight":100,"tipHash":"tip","peerCount":0,"mempoolSize":1,"mintingActive":false}),
                "getChainInfo"=>json!({"height":100,"tipHash":"tip","difficulty":1,"totalMined":"0","mempoolSize":1,"mempoolFees":0}),
                "chain_getOutputs"=>{
                    assert_eq!(params["includeSpendImages"],true);
                    let start=params["start_height"].as_u64().unwrap();
                    let end=params["end_height"].as_u64().unwrap();
                    assert!((start,end)==(0,99) || (start,end)==(100,100));
                    json!((start..=end).map(|h|json!({"height":h,
                        "outputs":if h==99 {rows.clone()}else{vec![]},
                        "spentKeyImages":if h==100 {vec![images[0].clone()]}else{vec![]}
                    })).collect::<Vec<_>>())
                }
                "getMempoolInfo"=>{assert_eq!(params["includeSpendImages"],true);json!({"pendingKeyImages":[images[1]]})}
                "getBlockByHeight" if params["height"]==0=>json!({"height":0,"hash":Network::Testnet.genesis_hash()}),
                "getBlockByHeight"=>{assert_eq!(params["height"],100);json!({"hash":"tip"})}
                method=>panic!("unexpected snapshot request: {method}"),
            }
        }).await;
        let mut rpc = RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .unwrap();
        let (utxos, height) = wallet_balance_snapshot(&mut rpc, &keys).await.unwrap();
        assert_eq!(height, 100);
        assert_eq!(utxos.iter().map(|u| u.amount).collect::<Vec<_>>(), vec![3]);
    }

    #[tokio::test]
    async fn legacy_wallet_images_require_pinned_or_loopback_client() {
        let mut pool = RpcPool::new(NodeDiscovery::new());
        let addr = "192.0.2.1:8545".parse().unwrap();
        pool.clients.insert(addr, RpcClient::new(addr));
        let tip = ChainInfo {
            height: 1,
            tip_hash: "test-tip".into(),
            difficulty: 1,
            total_mined: "0".into(),
            mempool_size: 0,
            mempool_fees: 0,
        };
        let err = pool
            .wallet_spend_status(&["00".repeat(32)], &tip)
            .await
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Use an upgraded node or a local node"));
    }

    #[test]
    fn next_outputs_page_contract() {
        assert_eq!(next_outputs_page(0, 10, None).unwrap(), None);
        assert_eq!(next_outputs_page(0, 10, Some(4)).unwrap(), Some(5));
        assert_eq!(next_outputs_page(0, 10, Some(10)).unwrap(), None);
        assert_eq!(next_outputs_page(0, 10, Some(12)).unwrap(), None);
        assert!(next_outputs_page(5, 10, Some(4)).is_err());
        assert_eq!(
            next_outputs_page(0, u64::MAX, Some(u64::MAX)).unwrap(),
            None
        );
    }

    /// #1656: against a node that clamps each call to 3 blocks, a `[0, tip]`
    /// fetch (the decoy-ring / canonical-history path) and a past-the-tip
    /// fetch both return every block exactly once, in order.
    #[tokio::test]
    async fn get_outputs_pages_across_the_server_cap() {
        let (url, calls) = capped_outputs_node(7, 3).await;
        let mut pool = RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .unwrap();

        let blocks = pool.get_outputs(0, 7).await.unwrap();
        let heights: Vec<u64> = blocks.iter().map(|b| b.height).collect();
        assert_eq!(heights, (0..=7).collect::<Vec<_>>());
        for block in &blocks {
            assert_eq!(block.outputs.len(), 1);
            assert_eq!(block.outputs[0].tx_hash, format!("{:064x}", block.height));
        }
        // [0,2] [3,5] [6,7]: the last page reaches `end`, no extra call.
        assert_eq!(calls.swap(0, std::sync::atomic::Ordering::SeqCst), 3);

        let heights: Vec<u64> = pool
            .get_outputs(2, 1_000_000)
            .await
            .unwrap()
            .iter()
            .map(|b| b.height)
            .collect();
        assert_eq!(heights, (2..=7).collect::<Vec<_>>());
        // [2,4] [5,7] then one empty past-the-tip page.
        assert_eq!(calls.swap(0, std::sync::atomic::Ordering::SeqCst), 3);

        // Within one page: a single call, unchanged behavior.
        assert_eq!(pool.get_outputs(4, 5).await.unwrap().len(), 2);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pinned_endpoint_rejects_other_reported_network() {
        let (url, server) = fixture_endpoint(vec![status_response("botho-mainnet")]).await;
        assert!(RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .is_err());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn pinned_endpoint_does_not_follow_redirects() {
        let (url, server) = fixture_endpoint(vec!["HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/never\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]).await;
        let error = RpcPool::connect_endpoint(&url, "botho-testnet")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("302"));
        server.await.unwrap();
    }

    #[test]
    fn test_rpc_pool_new() {
        let discovery = NodeDiscovery::new();
        let pool = RpcPool::new(discovery);
        assert_eq!(pool.connected_count(), 0);
    }

    // ---------------------------------------------------------------------
    // RPC wire-format regression guards (#610)
    //
    // The node emits camelCase JSON (see botho/src/rpc/mod.rs handlers).
    // These fixtures mirror the *actual* shape each handler emits so that a
    // future field-casing drift is caught at `cargo test` time rather than
    // live against the testnet ("Failed to connect to any nodes"). This is
    // the wallet edition of the #541-#544 hardcoded-observability bug class.
    // ---------------------------------------------------------------------

    use serde_json::json;

    /// Mirrors `node_getStatus` (botho/src/rpc/mod.rs). Wallet only reads a
    /// subset of the emitted fields; extra fields must be ignored gracefully.
    #[test]
    fn test_node_status_deserializes_from_node_json() {
        let fixture = json!({
            "version": "3.0.0",
            "nodeVersion": "3.0.0",
            "gitCommit": "deadbeef",
            "gitCommitShort": "deadbee",
            "buildTime": "unknown",
            "network": "botho-testnet",
            "uptimeSeconds": 3600u64,
            "syncStatus": "synced",
            "syncProgress": 1.0,
            "synced": true,
            "chainHeight": 204u64,
            "tipHash": "0000000000000000000000000000000000000000000000000000000000000000",
            "peerCount": 2usize,
            "scpPeerCount": 2usize,
            "mempoolSize": 0usize,
            "mintingActive": true,
            "mintingThreads": 4u64,
            "totalTransactions": 17u64,
            "quorumFaultTolerant": false,
            "quorumDegenerate": true,
            "minerStalled": false,
        });

        let status: NodeStatus =
            serde_json::from_value(fixture).expect("NodeStatus should deserialize camelCase JSON");
        assert_eq!(status.version, "3.0.0");
        assert_eq!(status.network, "botho-testnet");
        assert_eq!(status.uptime_seconds, 3600);
        assert_eq!(status.sync_status, "synced");
        assert_eq!(status.chain_height, 204);
        assert_eq!(
            status.tip_hash,
            "0000000000000000000000000000000000000000000000000000000000000000"
        );
        assert_eq!(status.peer_count, 2);
        assert_eq!(status.mempool_size, 0);
        assert!(status.minting_active);
    }

    /// Mirrors `getChainInfo` (botho/src/rpc/mod.rs). `totalMined` is a
    /// decimal string (u128 > JS safe-integer), not a number.
    #[test]
    fn test_chain_info_deserializes_with_string_total_mined() {
        let fixture = json!({
            "height": 204u64,
            "tipHash": "1111111111111111111111111111111111111111111111111111111111111111",
            "difficulty": 12345u64,
            "totalMined": "611000000000000000000",
            "totalFeesBurned": "1000",
            "circulatingSupply": "610999999999999999000",
            "mempoolSize": 3usize,
            "mempoolFees": 5000u64,
        });

        let info: ChainInfo =
            serde_json::from_value(fixture).expect("ChainInfo should deserialize camelCase JSON");
        assert_eq!(info.height, 204);
        assert_eq!(
            info.tip_hash,
            "1111111111111111111111111111111111111111111111111111111111111111"
        );
        assert_eq!(info.difficulty, 12345);
        // total_mined is a decimal string that round-trips exactly and parses
        // into the full-precision u128 value.
        assert_eq!(info.total_mined, "611000000000000000000");
        assert_eq!(
            info.total_mined.parse::<u128>().unwrap(),
            611_000_000_000_000_000_000u128
        );
        assert_eq!(info.mempool_size, 3);
        assert_eq!(info.mempool_fees, 5000);
    }

    /// Mirrors a regular transaction output emitted by `chain_getOutputs`
    /// (botho/src/rpc/mod.rs). Exercises both the newly-renamed fields
    /// (`txHash`/`outputIndex`) and the previously-working stealth-key fields.
    #[test]
    fn test_tx_output_deserializes_from_node_json() {
        let fixture = json!({
            "txHash": "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899",
            "outputIndex": 0u32,
            "targetKey": "deadbeef",
            "publicKey": "cafebabe",
            "amountCommitment": "0100000000000000",
            "clusterTags": [[1u64, 1_000_000u64], [2u64, 500_000u64]],
        });

        let out: TxOutput =
            serde_json::from_value(fixture).expect("TxOutput should deserialize camelCase JSON");
        assert_eq!(
            out.tx_hash,
            "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899"
        );
        assert_eq!(out.output_index, 0);
        assert_eq!(out.target_key, "deadbeef");
        assert_eq!(out.public_key, "cafebabe");
        assert_eq!(out.amount_commitment, "0100000000000000");
        assert_eq!(out.cluster_tags, vec![[1, 1_000_000], [2, 500_000]]);
        // The unified ML-KEM ciphertext field defaults to None when absent.
        assert!(out.kem_ciphertext.is_none());
        assert!(!out.lottery);
    }

    /// Mirrors the coinbase output shape emitted by `chain_getOutputs`
    /// (`outputIndex` == u32::MAX, no explicit `clusterTags` guaranteed).
    #[test]
    fn test_tx_output_coinbase_shape_deserializes() {
        let fixture = json!({
            "txHash": "0011223344556677889900112233445566778899001122334455667788990011",
            "outputIndex": u32::MAX,
            "targetKey": "aa",
            "publicKey": "bb",
            "amountCommitment": "cc",
            "clusterTags": [],
            "coinbase": true,
        });

        let out: TxOutput = serde_json::from_value(fixture)
            .expect("coinbase TxOutput should deserialize camelCase JSON");
        assert_eq!(out.output_index, u32::MAX);
        assert!(out.coinbase);
        assert_eq!(out.crypto_output_index, None);
        assert_eq!(
            crypto_output_index(out.output_index, out.coinbase, out.crypto_output_index),
            Some(0)
        );
        assert!(out.ledger_outpoint.is_none());
        assert!(out.cluster_tags.is_empty());
    }

    #[test]
    fn additive_output_metadata_keeps_legacy_decoder_and_lottery_identity() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct LegacyId {
            tx_hash: String,
            output_index: u32,
        }
        let mut row = json!({"txHash":"aa", "outputIndex":u32::MAX,
            "targetKey":"bb", "publicKey":"cc", "amountCommitment":"dd",
            "coinbase":true, "cryptoOutputIndex":0,
            "ledgerOutpoint":{"txHash":"ee", "outputIndex":0}});
        let legacy: LegacyId = serde_json::from_value(row.clone()).unwrap();
        let decoded: TxOutput = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(legacy.tx_hash, decoded.tx_hash);
        assert_eq!(legacy.output_index, decoded.output_index);
        assert_eq!(
            decoded.ledger_outpoint.unwrap(),
            LedgerOutpoint {
                tx_hash: "ee".into(),
                output_index: 0
            }
        );
        row.as_object_mut().unwrap().remove("coinbase");
        row.as_object_mut().unwrap().remove("cryptoOutputIndex");
        row["lottery"] = json!(true);
        row["outputIndex"] = json!(3);
        row["ledgerOutpoint"] = json!({"txHash":"aa", "outputIndex":3});
        let lottery: TxOutput = serde_json::from_value(row).unwrap();
        assert!(!lottery.coinbase);
        assert!(lottery.lottery);
        assert_eq!(lottery.output_index, 3);
        assert_eq!(lottery.crypto_output_index, None);
        assert_eq!(
            crypto_output_index(
                lottery.output_index,
                lottery.coinbase,
                lottery.crypto_output_index
            ),
            Some(3)
        );
    }

    #[test]
    fn crypto_index_contract_preserves_identity_and_requires_coinbase() {
        assert_eq!(crypto_output_index(u32::MAX, true, None), Some(0));
        assert_eq!(crypto_output_index(u32::MAX, true, Some(0)), Some(0));
        assert_eq!(crypto_output_index(u32::MAX, false, None), None);
        assert_eq!(crypto_output_index(3, false, None), Some(3));
        assert_eq!(crypto_output_index(3, false, Some(3)), Some(3));
        assert_eq!(crypto_output_index(3, false, Some(0)), None);
        assert_eq!(crypto_output_index(u32::MAX, true, Some(1)), None);
        assert_eq!(crypto_output_index(1, true, Some(0)), None);
        // Legacy lottery index is retained, not reinterpreted as a source index.
        assert_eq!(crypto_output_index(2, false, None), Some(2));
    }

    /// The frozen #1641 V2 payout row shape decodes, and only a well-formed
    /// context makes a lottery row V2.
    #[test]
    fn v2_lottery_row_follows_the_frozen_rpc_contract() {
        use bth_crypto_ring_signature::Scalar;
        let tweak = hex::encode(Scalar::from(0xabu64).to_bytes());
        let row = json!({"txHash":"bb".repeat(32), "outputIndex":2, "cryptoOutputIndex":3,
            "ledgerOutpoint":{"txHash":"bb".repeat(32), "outputIndex":2},
            "targetKey":"aa", "publicKey":"cc", "amountCommitment":"dd",
            "clusterTags":[[4u64, 1_000_000u64]], "lottery":true,
            "lotteryContext":{"version":2,"baseIndex":3,"tweak":tweak,"ordinal":1,"height":1234},
            "winnerOutpoint":format!("{}:3", "ee".repeat(32))});
        let out: TxOutput = serde_json::from_value(row.clone()).unwrap();
        assert!(out.is_v2_lottery() && !out.is_legacy_lottery());
        assert_eq!(out.cluster_tags, vec![[4, 1_000_000]]);
        assert_eq!(
            out.winner_outpoint.as_deref(),
            Some(format!("{}:3", "ee".repeat(32)).as_str())
        );
        let Some(OutputDerivation::LotteryV2 { context }) = out.derivation() else {
            panic!("V2 derivation expected");
        };
        assert_eq!(context.base_index, 3);
        assert_eq!(context.tweak, Scalar::from(0xabu64).to_bytes());

        let derivation = |mutate: &dyn Fn(&mut Value)| {
            let mut value = row.clone();
            mutate(&mut value);
            serde_json::from_value::<TxOutput>(value)
                .ok()
                .and_then(|o| o.derivation())
        };
        // cryptoOutputIndex may be omitted, never contradict baseIndex.
        assert!(derivation(&|v| {
            v.as_object_mut().unwrap().remove("cryptoOutputIndex");
        })
        .is_some());
        for bad in [
            &(|v: &mut Value| v["cryptoOutputIndex"] = json!(2)) as &dyn Fn(&mut Value),
            &|v| v["lottery"] = json!(false),
            &|v| v["coinbase"] = json!(true),
            &|v| v["outputIndex"] = json!(u32::MAX),
            &|v| v["lotteryContext"]["version"] = json!(1),
            &|v| v["lotteryContext"]["tweak"] = json!(tweak.to_uppercase()),
            &|v| v["lotteryContext"]["tweak"] = json!("00".repeat(32)),
            &|v| v["lotteryContext"]["tweak"] = json!("ff".repeat(32)),
            &|v| v["lotteryContext"]["tweak"] = json!("09"),
            &|v| v["lotteryContext"]["extra"] = json!(0),
        ] {
            assert_eq!(derivation(bad), None);
        }
        // Context-less lottery rows are legacy and keep the #1450 contract.
        let legacy = derivation(&|v| {
            v.as_object_mut().unwrap().remove("lotteryContext");
            v.as_object_mut().unwrap().remove("cryptoOutputIndex");
        });
        assert_eq!(legacy, Some(OutputDerivation::Direct { index: 2 }));
        let mut value = row;
        value.as_object_mut().unwrap().remove("lotteryContext");
        let legacy: TxOutput = serde_json::from_value(value).unwrap();
        assert!(legacy.is_legacy_lottery() && !legacy.is_v2_lottery());
    }

    /// Mirrors `tx_submit` success (botho/src/rpc/mod.rs).
    #[test]
    fn test_submit_tx_result_deserializes_from_node_json() {
        let fixture = json!({
            "txHash": "abcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcd0",
        });

        let result: SubmitTxResult =
            serde_json::from_value(fixture).expect("SubmitTxResult should deserialize txHash");
        assert_eq!(
            result.tx_hash,
            "abcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcd0"
        );
    }

    /// Mirrors `estimateFee` (botho/src/rpc/mod.rs). Only a subset of the
    /// emitted fields is consumed; extras must be ignored.
    #[test]
    fn test_fee_estimate_deserializes_from_node_json() {
        let fixture = json!({
            "minimumFee": 1000u64,
            "clusterFactor": 1000u64,
            "clusterFactorDisplay": "1.00x",
            "recommendedFee": 2000u64,
            "highPriorityFee": 4000u64,
            // clusterWealth is now a STRING (u128 pico, #626); FeeEstimate does
            // not consume it, but the fixture mirrors the real string contract.
            "clusterWealth": "0",
            "params": {
                "amount": 100u64,
                "txType": "transfer",
                "memos": 0u64,
            },
        });

        let fee: FeeEstimate =
            serde_json::from_value(fixture).expect("FeeEstimate should deserialize camelCase JSON");
        assert_eq!(fee.minimum_fee, 1000);
        assert_eq!(fee.recommended_fee, 2000);
        assert_eq!(fee.high_priority_fee, 4000);
    }
}
