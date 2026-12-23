//! Node Discovery
//!
//! Candidate nodes, in the order the wallet tries them:
//! 1. A node on this computer, on the network's standard RPC port
//! 2. The project's public nodes, over HTTPS ([`public_endpoints`])
//! 3. Peers learned from nodes used before
//!
//! A user can bypass all of these by naming a node.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    time::Instant,
};
use tracing::{debug, warn};

/// Public testnet nodes. Every host must be under a domain the project owns
/// (#2141): whoever answers here can misreport balances, fees and decoys.
const TESTNET_PUBLIC_ENDPOINTS: &[&str] = &[
    "https://seed.botho.io/rpc",
    "https://seed2.botho.io/rpc",
    "https://eu.seed.botho.io/rpc",
    "https://ap.seed.botho.io/rpc",
];

/// Public nodes for `network`. There is no mainnet yet, so it has none.
pub fn public_endpoints(network: bth_address_codec::Network) -> &'static [&'static str] {
    match network {
        bth_address_codec::Network::Mainnet => &[],
        bth_address_codec::Network::Testnet => TESTNET_PUBLIC_ENDPOINTS,
    }
}

/// Additional addresses to try on this computer
const BOOTSTRAP_NODES: &[&str] = &[
    "127.0.0.1:8545", // Local development
];

/// Health status for a node
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeHealth {
    /// Last time we successfully communicated with this node
    pub last_seen: Option<u64>, // Unix timestamp
    /// Round-trip latency in milliseconds
    pub latency_ms: u32,
    /// Number of consecutive failures
    pub failures: u32,
    /// Last known block height
    pub block_height: u64,
    /// Node version string
    pub version: Option<String>,
}

impl NodeHealth {
    /// Check if this node is considered healthy
    pub fn is_healthy(&self) -> bool {
        self.failures < 3
    }

    /// Score this node for selection (higher is better)
    pub fn score(&self) -> u32 {
        if self.failures >= 3 {
            return 0;
        }

        let mut score = 100u32;

        // Prefer lower latency
        score = score.saturating_sub(self.latency_ms / 10);

        // Prefer recently seen nodes
        if let Some(last_seen) = self.last_seen {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let age_minutes = (now.saturating_sub(last_seen)) / 60;
            score = score.saturating_sub(age_minutes as u32);
        }

        // Prefer higher block height (more synced)
        score = score.saturating_add((self.block_height / 1000) as u32);

        score
    }
}

/// Node discovery manager
#[derive(Debug)]
pub struct NodeDiscovery {
    /// Hardcoded bootstrap node addresses
    bootstrap_nodes: Vec<SocketAddr>,

    /// Discovered peers from gossip
    known_peers: HashSet<SocketAddr>,

    /// Health tracking for each node
    node_health: HashMap<SocketAddr, NodeHealth>,

    /// Last full discovery timestamp
    last_discovery: Option<Instant>,
}

impl Default for NodeDiscovery {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeDiscovery {
    /// Create a new node discovery instance
    pub fn new() -> Self {
        let bootstrap_nodes = BOOTSTRAP_NODES
            .iter()
            .filter_map(|s| s.parse().ok())
            .collect();

        Self {
            bootstrap_nodes,
            known_peers: HashSet::new(),
            node_health: HashMap::new(),
            last_discovery: None,
        }
    }

    /// Add a custom bootstrap node
    pub fn add_bootstrap_node(&mut self, addr: SocketAddr) {
        self.bootstrap_nodes.push(addr);
    }

    /// Try a co-located node on the selected network's standard port first.
    /// Cached peers and custom or legacy bootstrap ports remain candidates.
    /// Public nodes are not included; see [`public_endpoints`].
    pub async fn discover_for_network(
        &mut self,
        network: bth_address_codec::Network,
    ) -> Vec<SocketAddr> {
        use bth_transaction_types::constants::Network;
        let node_network = match network {
            bth_address_codec::Network::Mainnet => Network::Mainnet,
            bth_address_codec::Network::Testnet => Network::Testnet,
        };
        let local = SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            node_network.default_rpc_port(),
        ));
        let mut nodes = self.discover().await;
        nodes.retain(|addr| *addr != local);
        nodes.insert(0, local);
        nodes
    }

    /// List local candidates and healthy peers, best first
    pub async fn discover(&mut self) -> Vec<SocketAddr> {
        let mut nodes = self.bootstrap_nodes.clone();

        // Include known good peers from previous sessions
        let healthy_peers: Vec<_> = self
            .known_peers
            .iter()
            .filter(|addr| {
                self.node_health
                    .get(*addr)
                    .map(|h| h.is_healthy())
                    .unwrap_or(true)
            })
            .cloned()
            .collect();

        debug!("Adding {} healthy known peers", healthy_peers.len());
        nodes.extend(healthy_peers);

        // Deduplicate
        let unique: HashSet<_> = nodes.into_iter().collect();
        let mut result: Vec<_> = unique.into_iter().collect();

        // Sort by health score
        result.sort_by(|a, b| {
            let score_a = self.node_health.get(a).map(|h| h.score()).unwrap_or(50);
            let score_b = self.node_health.get(b).map(|h| h.score()).unwrap_or(50);
            score_b.cmp(&score_a)
        });

        self.last_discovery = Some(Instant::now());

        debug!("{} local or previously used node addresses", result.len());
        result
    }

    /// Add peers discovered from a connected node
    pub fn add_peers(&mut self, peers: &[SocketAddr]) {
        for peer in peers {
            self.known_peers.insert(*peer);
        }
    }

    /// Record a successful connection to a node
    pub fn record_success(&mut self, addr: SocketAddr, latency_ms: u32, block_height: u64) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let health = self.node_health.entry(addr).or_default();
        health.last_seen = Some(now);
        health.latency_ms = latency_ms;
        health.block_height = block_height;
        health.failures = 0;

        self.known_peers.insert(addr);
    }

    /// Record a failed connection attempt
    pub fn record_failure(&mut self, addr: SocketAddr) {
        let health = self.node_health.entry(addr).or_default();
        health.failures = health.failures.saturating_add(1);

        if health.failures >= 10 {
            warn!("Removing unreliable node: {}", addr);
            self.known_peers.remove(&addr);
            self.node_health.remove(&addr);
        }
    }

    /// Get the best nodes to connect to
    pub fn get_best_nodes(&self, count: usize) -> Vec<SocketAddr> {
        let mut nodes: Vec<_> = self.known_peers.iter().cloned().collect();

        nodes.sort_by(|a, b| {
            let score_a = self.node_health.get(a).map(|h| h.score()).unwrap_or(50);
            let score_b = self.node_health.get(b).map(|h| h.score()).unwrap_or(50);
            score_b.cmp(&score_a)
        });

        nodes.truncate(count);
        nodes
    }

    /// Get node health info
    pub fn get_health(&self, addr: &SocketAddr) -> Option<&NodeHealth> {
        self.node_health.get(addr)
    }

    /// Get all known peers
    pub fn known_peers(&self) -> &HashSet<SocketAddr> {
        &self.known_peers
    }

    /// Serialize discovery state for persistence
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let state = DiscoveryState {
            known_peers: self.known_peers.iter().map(|a| a.to_string()).collect(),
            node_health: self
                .node_health
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        };
        Ok(bincode::serialize(&state)?)
    }

    /// Deserialize discovery state
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let state: DiscoveryState = bincode::deserialize(data)?;

        let known_peers = state
            .known_peers
            .iter()
            .filter_map(|s| s.parse().ok())
            .collect();

        let node_health = state
            .node_health
            .iter()
            .filter_map(|(k, v)| k.parse().ok().map(|addr| (addr, v.clone())))
            .collect();

        Ok(Self {
            bootstrap_nodes: BOOTSTRAP_NODES
                .iter()
                .filter_map(|s| s.parse().ok())
                .collect(),
            known_peers,
            node_health,
            last_discovery: None,
        })
    }
}

/// Serializable discovery state
#[derive(Serialize, Deserialize)]
struct DiscoveryState {
    known_peers: Vec<String>,
    node_health: HashMap<String, NodeHealth>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn default_local_node_matches_wallet_network_and_preserves_bootstrap_ports() {
        for (network, port) in [
            (bth_address_codec::Network::Mainnet, 7101),
            (bth_address_codec::Network::Testnet, 17101),
        ] {
            let local = SocketAddr::from(([127, 0, 0, 1], port));
            let custom = SocketAddr::from(([127, 0, 0, 1], 49123));
            let mut discovery = NodeDiscovery::new();
            discovery.add_bootstrap_node(local);
            discovery.add_bootstrap_node(custom);
            let nodes = discovery.discover_for_network(network).await;
            assert_eq!(nodes[0], local);
            assert_eq!(nodes.iter().filter(|addr| **addr == local).count(), 1);
            assert!(nodes.contains(&custom));
            assert!(nodes.contains(&SocketAddr::from(([127, 0, 0, 1], 8545))));
        }
    }

    #[test]
    fn test_node_health_score() {
        let mut health = NodeHealth::default();
        assert!(health.score() > 0);

        health.failures = 3;
        assert_eq!(health.score(), 0);
    }

    /// #2141: the wallet once looked for nodes under domains nobody owned.
    #[test]
    fn public_endpoints_are_https_on_the_project_domain() {
        use bth_address_codec::Network;
        assert!(!public_endpoints(Network::Testnet).is_empty());
        for network in [Network::Mainnet, Network::Testnet] {
            for endpoint in public_endpoints(network) {
                let url = reqwest::Url::parse(endpoint).unwrap();
                assert_eq!(url.scheme(), "https", "{endpoint}");
                assert!(url.host_str().unwrap().ends_with(".botho.io"), "{endpoint}");
            }
        }
        // Nothing else is contacted by default except this computer.
        assert!(NodeDiscovery::new()
            .bootstrap_nodes
            .iter()
            .all(|addr| addr.ip().is_loopback()));
    }

    #[test]
    fn test_record_success_and_failure() {
        let mut discovery = NodeDiscovery::new();
        let addr: SocketAddr = "127.0.0.1:8545".parse().unwrap();

        discovery.record_success(addr, 50, 1000);
        assert!(discovery.known_peers.contains(&addr));
        assert_eq!(discovery.node_health.get(&addr).unwrap().failures, 0);

        discovery.record_failure(addr);
        assert_eq!(discovery.node_health.get(&addr).unwrap().failures, 1);
    }
}
