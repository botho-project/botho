use anyhow::{anyhow, Context, Result};
use bth_transaction_types::constants::Network;
use futures::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

/// Main configuration for Botho
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Network type (mainnet or testnet)
    #[serde(default)]
    pub network_type: Network,
    /// Wallet configuration (optional for relay/seed nodes)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet: Option<WalletConfig>,
    pub network: NetworkConfig,
    pub minting: MintingConfig,
    /// Faucet configuration for testnet coin distribution
    #[serde(default)]
    pub faucet: FaucetConfig,
    /// Telemetry configuration for distributed tracing
    #[serde(default)]
    pub telemetry: TelemetryConfig,
    /// RPC-server configuration, including the optional operator surface
    /// (#707, P4.2 of the #695 proposal). Absent by default so existing
    /// configs and node behavior are unchanged.
    #[serde(default)]
    pub rpc: RpcConfig,
}

/// RPC-server configuration.
///
/// An absent `[rpc]` section preserves the 100 requests/minute default and
/// leaves the operator surface disabled.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcConfig {
    /// Default quota per API-key bucket (including the shared anonymous
    /// bucket). Must be an integer in 1..=10_000; this does not grant
    /// authentication.
    #[serde(
        default = "default_rpc_requests_per_minute",
        deserialize_with = "deserialize_rpc_requests_per_minute"
    )]
    requests_per_minute: u32,

    /// Operator read-surface configuration (#707). Absent ⇒ the whole
    /// operator feature is OFF: `operator_*` RPCs return a clean "not enabled"
    /// error and the `botho operator mint-read-link` CLI refuses to mint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<OperatorConfig>,
}

fn default_rpc_requests_per_minute() -> u32 {
    100
}

fn deserialize_rpc_requests_per_minute<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = u32::deserialize(deserializer)?;
    if !(1..=10_000).contains(&value) {
        return Err(serde::de::Error::custom(
            "rpc.requests_per_minute must be an integer in 1..=10000",
        ));
    }
    Ok(value)
}

impl Default for RpcConfig {
    fn default() -> Self {
        Self {
            requests_per_minute: default_rpc_requests_per_minute(),
            operator: None,
        }
    }
}

/// Operator read-surface configuration (`[rpc.operator]`, #707).
///
/// The mere PRESENCE of this section (with a non-empty secret) turns the
/// operator read RPCs on. It is deliberately a separate opt-in from the rest
/// of the RPC surface: the operator-only reads (per-peer gate classification,
/// configured quorum contents, audit log) are a targeting map an adversary
/// must not get for free, so they are gated behind a node-verified magic-link
/// token keyed on `read_token_secret`.
///
/// This surface is READ-ONLY by construction. The write path (operator-signed
/// quorum curation) is a separate, separately-reviewed deliverable (#709,
/// governed by `docs/security/quorum-write-path.md`); no field here grants any
/// write capability.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperatorConfig {
    /// HMAC-SHA256 secret the node uses to verify operator read tokens of the
    /// form `op.<expUnixSeconds>.<hmacSha256Hex(secret, "op.<exp>")>`. Minted
    /// off-node by `botho operator mint-read-link`. An empty secret is treated
    /// as "not configured" (fail closed).
    pub read_token_secret: String,

    /// Operator-action signing public keys (hex-encoded Ed25519, 64 hex chars
    /// each), one per authorized operator key (#747, P4.4a; design
    /// `docs/security/quorum-write-path.md` §2). **Public keys only** — no
    /// private key material ever lives on a node.
    ///
    /// An empty/absent list means the node has **no write surface at all**
    /// (fail closed): downstream sub-issues gate `operator_submitAction` on a
    /// non-empty list. This issue lands ONLY the field + accessor + RpcState
    /// plumbing; no RPC consumes it yet.
    ///
    /// This list is provisioned and changed over SSH/config exclusively. There
    /// is intentionally NO RPC or signed-action code path that reads, adds, or
    /// removes entries — key management must not be self-referential (a stolen
    /// key must not enroll further keys, §2). That property is verified by
    /// absence: no accessor here or elsewhere mutates this list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_public_keys: Vec<String>,
}

impl OperatorConfig {
    /// The configured secret if it is present AND non-empty; `None` otherwise.
    /// An empty secret must not enable the feature (fail closed).
    pub fn effective_secret(&self) -> Option<&str> {
        let s = self.read_token_secret.trim();
        if s.is_empty() {
            None
        } else {
            Some(self.read_token_secret.as_str())
        }
    }

    /// The configured operator-action public keys, with empty/whitespace-only
    /// entries filtered out and trimmed. Returns an empty `Vec` when none are
    /// usably configured (fail closed — "no keys" ⇒ no write surface).
    pub fn effective_action_public_keys(&self) -> Vec<String> {
        self.action_public_keys
            .iter()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect()
    }
}

impl RpcConfig {
    /// Validated default RPC quota per minute, including anonymous requests.
    pub fn requests_per_minute(&self) -> u32 {
        self.requests_per_minute
    }

    /// The effective operator read-token secret, or `None` when the operator
    /// surface is not configured (absent section OR empty secret). When this
    /// is `None` the operator RPCs are OFF and the node behaves as today.
    pub fn operator_read_token_secret(&self) -> Option<&str> {
        self.operator.as_ref().and_then(|o| o.effective_secret())
    }

    /// The effective operator-action signing public keys (hex Ed25519),
    /// filtered fail-closed: empty/whitespace-only entries removed, absent
    /// `[rpc.operator]` section ⇒ empty `Vec` ("no keys"). Downstream
    /// sub-issues (#748+) require this to be non-empty before exposing any
    /// operator write surface; an empty result means the write path stays OFF
    /// and the node behaves exactly as today (#747).
    pub fn operator_action_public_keys(&self) -> Vec<String> {
        self.operator
            .as_ref()
            .map(|o| o.effective_action_public_keys())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletConfig {
    /// BIP39 mnemonic phrase (24 words)
    pub mnemonic: String,
    /// First customer subaddress to scan in addition to the default and change.
    #[serde(default)]
    pub subaddress_min: u64,
    /// Last customer subaddress to scan, inclusive.
    #[serde(default = "default_customer_subaddress_max")]
    pub subaddress_max: u64,
}

fn default_customer_subaddress_max() -> u64 {
    bth_account_keys::DEFAULT_CUSTOMER_SUBADDRESS_MAX
}

impl Config {
    /// Check if this config has a wallet configured
    pub fn has_wallet(&self) -> bool {
        self.wallet.is_some()
    }

    /// Get the mnemonic if wallet is configured
    pub fn mnemonic(&self) -> Option<&str> {
        self.wallet.as_ref().map(|w| w.mnemonic.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    /// Port for gossip (libp2p) connections.
    /// If not set, uses network-specific default (7100 for mainnet, 17100 for
    /// testnet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gossip_port: Option<u16>,

    /// Port for JSON-RPC server (for thin wallet connections).
    /// If not set, uses network-specific default (7101 for mainnet, 17101 for
    /// testnet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_port: Option<u16>,

    /// Port for Prometheus metrics endpoint.
    /// If not set, uses network-specific default (9090 for mainnet, 19090 for
    /// testnet). Set to 0 to disable the metrics server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics_port: Option<u16>,

    /// Local IP address the gossip, RPC and metrics listeners bind to
    /// (issue #1582). IPv4 or IPv6, e.g. `"127.0.0.1"`, `"10.0.0.5"` or
    /// `"::1"`. If not set, all three bind `0.0.0.0` (all IPv4 interfaces),
    /// which is the historical behaviour. See
    /// [`NetworkConfig::listen_address`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_listen_address"
    )]
    pub listen_address: Option<IpAddr>,

    /// Allowed CORS origins for RPC server.
    /// Default is ["http://localhost:*", "http://127.0.0.1:*"] for security.
    /// Use ["*"] to allow all origins (not recommended for production).
    #[serde(default = "default_cors_origins")]
    pub cors_origins: Vec<String>,

    /// Bootstrap peers for initial discovery (multiaddr format).
    /// If empty, uses DNS discovery and/or the built-in public seed nodes
    /// (see `fallback_seeds`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bootstrap_peers: Vec<String>,

    /// DNS seed discovery configuration.
    /// When enabled, seeds are discovered via DNS TXT records.
    #[serde(default)]
    pub dns_seeds: DnsSeedConfig,

    /// Fall back to the built-in public seed nodes when `bootstrap_peers` is
    /// empty and DNS discovery is disabled, fails, or returns no records.
    ///
    /// Default `true` (an empty `bootstrap_peers` means "use the defaults",
    /// which BaaS-provisioned nodes rely on). Set to `false` together with
    /// `[network.dns_seeds] enabled = false` for an isolated node or private
    /// cluster that never dials a peer it was not told to dial (#1578).
    #[serde(default = "default_fallback_seeds")]
    pub fallback_seeds: bool,

    /// Optional override for the persistent libp2p node identity key path
    /// (issue #439). If unset, the key lives at `<data_dir>/node_key` alongside
    /// the ledger and config. The key is generated on first run and loaded
    /// thereafter so the node's peer ID is stable across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key_path: Option<PathBuf>,

    /// Quorum configuration
    #[serde(default)]
    pub quorum: QuorumConfig,

    /// API keys for authenticated exchange endpoints.
    /// If empty, authentication is disabled for exchange endpoints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api_keys: Vec<ApiKeyEntry>,

    /// Maximum connections allowed per IP address for Sybil protection.
    /// Set to 0 to disable rate limiting. Default: 10.
    #[serde(default = "default_max_connections_per_ip")]
    pub max_connections_per_ip: u32,

    /// IP addresses exempt from connection rate limiting.
    /// Use for known validators or trusted infrastructure.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connection_whitelist: Vec<String>,
}

/// API key entry for exchange authentication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyEntry {
    /// Unique identifier for this API key
    pub key_id: String,
    /// Secret key for HMAC signing
    pub key_secret: String,
    /// Permissions for this key
    #[serde(default)]
    pub permissions: ApiKeyPermissions,
    /// Rate limit (requests per minute)
    #[serde(default = "default_rate_limit")]
    pub rate_limit: u32,
    /// Optional IP whitelist (empty = allow all)
    #[serde(default)]
    pub ip_whitelist: Vec<String>,
}

fn default_rate_limit() -> u32 {
    100
}

fn default_max_connections_per_ip() -> u32 {
    10
}

/// Permissions for an API key.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApiKeyPermissions {
    /// Can access exchange-specific endpoints
    #[serde(default)]
    pub exchange_api: bool,
    /// Can register view keys for deposit notifications
    #[serde(default)]
    pub register_view_keys: bool,
    /// Can submit transactions
    #[serde(default)]
    pub submit_transactions: bool,
}

fn default_cors_origins() -> Vec<String> {
    vec![
        "http://localhost".to_string(),
        "http://127.0.0.1".to_string(),
    ]
}

/// DNS seed discovery configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsSeedConfig {
    /// Enable DNS-based seed discovery.
    /// When true, queries DNS TXT records for bootstrap peers.
    /// Default: true
    #[serde(default = "default_dns_seeds_enabled")]
    pub enabled: bool,

    /// Custom DNS seed domain (overrides network default).
    /// Default domains:
    /// - Mainnet: seeds.botho.io
    /// - Testnet: seeds.testnet.botho.io
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

fn default_dns_seeds_enabled() -> bool {
    true
}

/// Parse `network.listen_address`, rejecting anything that is not a bare IPv4
/// or IPv6 address with a message naming the key (issue #1582).
fn deserialize_listen_address<'de, D>(deserializer: D) -> Result<Option<IpAddr>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    raw.trim().parse::<IpAddr>().map(Some).map_err(|_| {
        serde::de::Error::custom(format!(
            "invalid network.listen_address {raw:?}: expected a bare IPv4 or IPv6 address \
             such as \"0.0.0.0\", \"127.0.0.1\" or \"::1\" (no port, no brackets)"
        ))
    })
}

/// Bind address used when `network.listen_address` is unset: all IPv4
/// interfaces, matching the pre-#1582 hard-coded behaviour.
pub const DEFAULT_LISTEN_ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

fn default_fallback_seeds() -> bool {
    true
}

/// Where a resolved bootstrap-peer list came from (#1578).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapSource {
    /// Explicit `network.bootstrap_peers` from config.
    Configured,
    /// DNS TXT-record discovery.
    Dns,
    /// The built-in public fallback seeds (`network.fallback_seeds = true`).
    FallbackSeeds,
    /// Nothing: the list is empty because the fallback is disabled. The node
    /// is isolated and only accepts inbound peers.
    None,
}

impl BootstrapSource {
    /// Stable lowercase label for logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Dns => "dns",
            Self::FallbackSeeds => "fallback_seeds",
            Self::None => "none",
        }
    }
}

/// A resolved bootstrap-peer list plus where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBootstrapPeers {
    /// Bootstrap multiaddrs to dial (also re-dialed by the reconnect tick).
    pub peers: Vec<String>,
    /// Where `peers` came from.
    pub source: BootstrapSource,
}

impl ResolvedBootstrapPeers {
    /// Log where the bootstrap list came from, honestly (#1578).
    pub fn log(&self) {
        tracing::info!(
            source = self.source.as_str(),
            count = self.peers.len(),
            "Resolved bootstrap peers"
        );
        match self.source {
            BootstrapSource::FallbackSeeds => tracing::warn!(
                count = self.peers.len(),
                "No bootstrap peers configured or discovered: dialing the built-in PUBLIC seed \
                 nodes. Set `network.fallback_seeds = false` (and `[network.dns_seeds] enabled \
                 = false`) to run an isolated node or private cluster"
            ),
            BootstrapSource::None => tracing::info!(
                "Isolated: no bootstrap peers (fallback_seeds = false); this node will not dial \
                 any peer and will only accept inbound connections"
            ),
            BootstrapSource::Configured | BootstrapSource::Dns => {}
        }
    }
}

impl Default for DnsSeedConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            domain: None,
        }
    }
}

/// Default bootstrap peers for network discovery, by network.
///
/// Delegates to [`crate::network::seeds::fallback_seeds`] (the single source of
/// truth) so the config defaults and the DNS-discovery fallback list never
/// drift apart. The regional (multi-seed) scaffolding is opt-in there.
fn default_bootstrap_peers(network: Network) -> Vec<String> {
    crate::network::fallback_seeds(network)
}

impl NetworkConfig {
    /// Get the gossip port, using network default if not explicitly set
    pub fn gossip_port(&self, network: Network) -> u16 {
        self.gossip_port
            .unwrap_or_else(|| network.default_gossip_port())
    }

    /// Local IP the gossip, RPC and metrics listeners bind to (issue #1582).
    ///
    /// Defaults to `0.0.0.0` when `listen_address` is unset, so existing
    /// configs keep listening on every IPv4 interface.
    pub fn listen_address(&self) -> IpAddr {
        self.listen_address.unwrap_or(DEFAULT_LISTEN_ADDRESS)
    }

    /// Socket address for the JSON-RPC server: `listen_address` + `rpc_port`.
    pub fn rpc_socket_addr(&self, network: Network) -> SocketAddr {
        SocketAddr::new(self.listen_address(), self.rpc_port(network))
    }

    /// Socket address for the Prometheus metrics server, or `None` when
    /// metrics are disabled (`metrics_port = 0`).
    pub fn metrics_socket_addr(&self, network: Network) -> Option<SocketAddr> {
        self.metrics_port(network)
            .map(|port| SocketAddr::new(self.listen_address(), port))
    }

    /// Get the RPC port, using network default if not explicitly set
    pub fn rpc_port(&self, network: Network) -> u16 {
        self.rpc_port.unwrap_or_else(|| network.default_rpc_port())
    }

    /// Get the metrics port, using network default if not explicitly set.
    ///
    /// Returns None if metrics are disabled (port set to 0).
    /// Default ports: 9090 for mainnet, 19090 for testnet.
    pub fn metrics_port(&self, network: Network) -> Option<u16> {
        match self.metrics_port {
            Some(0) => None, // Explicitly disabled
            Some(port) => Some(port),
            None => {
                // Network-specific defaults
                Some(match network {
                    Network::Mainnet => 9090,
                    Network::Testnet => 19090,
                })
            }
        }
    }

    /// Get bootstrap peers synchronously (no DNS query).
    ///
    /// For DNS-based discovery, use `bootstrap_peers_async` instead.
    pub fn bootstrap_peers(&self, network: Network) -> Vec<String> {
        self.resolve_bootstrap_peers(network).peers
    }

    /// Resolve bootstrap peers synchronously (no DNS query), reporting the
    /// source.
    ///
    /// Configured `bootstrap_peers` if non-empty, else the hardcoded fallback
    /// seeds unless `fallback_seeds = false`, else nothing.
    pub fn resolve_bootstrap_peers(&self, network: Network) -> ResolvedBootstrapPeers {
        if !self.bootstrap_peers.is_empty() {
            ResolvedBootstrapPeers {
                peers: self.bootstrap_peers.clone(),
                source: BootstrapSource::Configured,
            }
        } else {
            self.fallback_or_none(network)
        }
    }

    /// Get bootstrap peers asynchronously, using DNS discovery if enabled.
    ///
    /// Priority:
    /// 1. Explicitly configured bootstrap_peers (if not empty)
    /// 2. DNS TXT record discovery (if enabled)
    /// 3. Hardcoded fallback seeds, unless `fallback_seeds = false`
    pub async fn bootstrap_peers_async(&self, network: Network) -> Vec<String> {
        self.resolve_bootstrap_peers_async(network).await.peers
    }

    /// Like [`Self::bootstrap_peers_async`], but also reports where the list
    /// came from so the node can log it honestly (#1578).
    pub async fn resolve_bootstrap_peers_async(&self, network: Network) -> ResolvedBootstrapPeers {
        self.bootstrap_peer_updates(network)
            .next()
            .await
            .expect("bootstrap discovery always yields an initial result")
    }

    /// Yield the initial bootstrap list. For DNS discovery, keep yielding fresh
    /// directory results after expiry, including recovery from a failed lookup.
    pub(crate) fn bootstrap_peer_updates(
        &self,
        network: Network,
    ) -> stream::BoxStream<'static, ResolvedBootstrapPeers> {
        use crate::network::{DnsSeedDiscovery, DnsSeedSource};

        if !self.bootstrap_peers.is_empty() || !self.dns_seeds.enabled {
            return stream::iter([self.resolve_bootstrap_peers(network)]).boxed();
        }

        let discovery = match &self.dns_seeds.domain {
            Some(domain) => DnsSeedDiscovery::with_domain(network, domain.clone()),
            None => DnsSeedDiscovery::new(network),
        }
        .with_fallback(self.fallback_seeds);

        stream::unfold((discovery, None), |(discovery, deadline)| async move {
            if let Some(at) = deadline {
                tokio::time::sleep_until(at).await;
            }
            let ((peers, source), refresh_at) = discovery.discover_with_refresh_time().await;
            let source = match source {
                DnsSeedSource::Dns => BootstrapSource::Dns,
                DnsSeedSource::FallbackSeeds => BootstrapSource::FallbackSeeds,
                DnsSeedSource::None => BootstrapSource::None,
            };
            Some((
                ResolvedBootstrapPeers { peers, source },
                (discovery, Some(refresh_at.into())),
            ))
        })
        .boxed()
    }

    fn fallback_or_none(&self, network: Network) -> ResolvedBootstrapPeers {
        if self.fallback_seeds {
            ResolvedBootstrapPeers {
                peers: default_bootstrap_peers(network),
                source: BootstrapSource::FallbackSeeds,
            }
        } else {
            ResolvedBootstrapPeers {
                peers: Vec::new(),
                source: BootstrapSource::None,
            }
        }
    }

    /// Parse the connection whitelist strings into IpAddr values.
    /// Invalid addresses are logged and skipped.
    pub fn parsed_connection_whitelist(&self) -> Vec<std::net::IpAddr> {
        self.connection_whitelist
            .iter()
            .filter_map(|s| {
                s.parse::<std::net::IpAddr>().ok().or_else(|| {
                    tracing::warn!("Invalid IP address in connection whitelist: {}", s);
                    None
                })
            })
            .collect()
    }
}

/// Quorum configuration mode
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum QuorumMode {
    /// User explicitly lists trusted peer IDs
    Explicit,
    /// Automatically trust discovered peers (uses min_peers threshold)
    Recommended,
}

/// Byzantine faults `f` a flat symmetric `t`-of-`n` quorum tolerates (#1546,
/// #1605).
///
/// Liveness needs `n - t >= f` (a quorum survives `f` silent members) and
/// safety needs `2t - n > f` (any two quorums share an honest member), so
/// `f = min(n - t, 2t - n - 1)`, saturating at zero. An n-of-n quorum gives
/// `f = 0`; 4-of-5 gives `f = 1`.
///
/// This is the single source of the formula: both
/// [`QuorumConfig::explicit_byzantine_tolerance`] (config-derived) and the
/// `node_getStatus` `quorumByzantineTolerance` field (derived from the quorum
/// set the gate actually installed) call it, so the two cannot drift.
pub fn byzantine_tolerance(n: usize, t: usize) -> usize {
    n.saturating_sub(t).min((2 * t).saturating_sub(n + 1))
}

impl Default for QuorumMode {
    fn default() -> Self {
        Self::Recommended
    }
}

/// Fault model posture for `Recommended` quorum mode.
///
/// Selects how the auto-calculated quorum threshold is derived from the live
/// member count `n`:
///
/// - [`FaultModel::Crash`] (DEFAULT): crash-fault tolerance via a 2f+1 simple
///   majority — `threshold = floor(n/2) + 1`. This gives genuine fault
///   tolerance for small homogeneous clusters (e.g. 2-of-3 at n=3) so a single
///   crashed or lagging node cannot stall liveness. This is the
///   trusted-operator testnet posture and matches Stellar Core's
///   homogeneous-cluster default.
/// - [`FaultModel::Bft`]: Byzantine-fault tolerance via a 3f+1 quorum —
///   `threshold = n - floor((n-1)/3)`. Tolerates up to f Byzantine (arbitrarily
///   malicious) members but requires n >= 4 for any genuine BFT (n<=3 collapses
///   to unanimity).
///
/// Note: under either model botho currently auto-trusts every connected peer in
/// `Recommended` mode, so n<=3 has no real Byzantine robustness regardless;
/// `Crash` therefore loses nothing real at small n and gains liveness +
/// crash-fault tolerance. #420 no-fork safety is preserved because any two
/// 2f+1 majority subsets always intersect.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FaultModel {
    /// Crash-fault tolerance: 2f+1 simple majority (`floor(n/2) + 1`).
    Crash,
    /// Byzantine-fault tolerance: 3f+1 quorum (`n - floor((n-1)/3)`).
    Bft,
}

impl Default for FaultModel {
    fn default() -> Self {
        Self::Crash
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuorumConfig {
    /// Quorum mode: explicit (user lists peers) or recommended (auto-discover)
    #[serde(default)]
    pub mode: QuorumMode,

    /// Fault model posture for `Recommended` mode: `crash` (2f+1 simple
    /// majority, the default) or `bft` (3f+1 Byzantine quorum). Ignored in
    /// `Explicit` mode, where the operator sets an exact threshold.
    #[serde(default)]
    pub fault_model: FaultModel,

    /// For explicit mode: number of peers required to agree (e.g., 2 in a
    /// 2-of-3) For recommended mode: this is auto-calculated from `fault_model`
    #[serde(default = "default_threshold")]
    pub threshold: u32,

    /// Operator-curated quorum members (base58 PeerId strings) — the
    /// safety-bearing "curated core" of the quorum promotion gate (#651).
    ///
    /// - In `Explicit` mode these are the **only** peers (besides self)
    ///   admitted into the SCP quorum set; auto-discovered peers stay
    ///   peering/gossip-only.
    /// - In `Recommended` mode any *connected* curated member is always
    ///   admitted and does not count against [`Self::max_auto_members`].
    #[serde(default)]
    pub members: Vec<String>,

    /// For recommended mode: minimum peers before minting can start
    #[serde(default = "default_min_peers")]
    pub min_peers: u32,

    /// Quorum promotion gate (#651, epic #441 §3/P5): in `Recommended` mode,
    /// the maximum number of auto-discovered (non-curated) peers that may be
    /// promoted into the safety-critical SCP quorum set. Curated
    /// [`Self::members`] never count against this cap.
    ///
    /// Without a cap, a Sybil flood of connectable peers is auto-admitted
    /// into quorums on the next churn event — a safety (fork) risk, not just
    /// a liveness one. The cap bounds the auto-trusted set; peers beyond it
    /// remain connected for gossip/sync but hold no quorum membership.
    /// Selection above the cap is deterministic (candidates are ordered by
    /// their derived SCP `NodeID`), so the same peer set always yields the
    /// same quorum set regardless of arrival order.
    ///
    /// The default (8) is comfortably above the current live-testnet shape
    /// (self + 4 peers), so small honest clusters see zero behavior change,
    /// while keeping the quorum small enough for the exact
    /// `bth-quorum-sim` intersection check on every rebuild. Setting `0`
    /// makes `Recommended` mode curated-only (auto peers never validate).
    #[serde(default = "default_max_auto_members")]
    pub max_auto_members: u32,
}

impl Default for QuorumConfig {
    fn default() -> Self {
        Self {
            mode: QuorumMode::Recommended,
            fault_model: FaultModel::default(),
            threshold: 2,
            members: Vec::new(),
            min_peers: 1,
            max_auto_members: default_max_auto_members(),
        }
    }
}

impl QuorumConfig {
    /// Calculate the effective threshold for a given number of connected peers.
    ///
    /// In `Recommended` mode the threshold is derived from the configured
    /// [`FaultModel`] over `n = connected_count + 1` (peers plus self):
    ///
    /// - `Crash` (default): `floor(n/2) + 1` (2f+1 simple majority). n=1->1,
    ///   n=2->2, n=3->2, n=4->3, n=5->3, n=6->4.
    /// - `Bft`: `n - floor((n-1)/3)` (3f+1 quorum). n=1->1, n=2->2, n=3->3,
    ///   n=4->3, n=5->4, n=6->5.
    ///
    /// In `Explicit` mode the operator-configured `threshold` is returned
    /// as-is.
    pub fn effective_threshold(&self, connected_count: usize) -> usize {
        match self.mode {
            QuorumMode::Explicit => self.threshold as usize,
            QuorumMode::Recommended => {
                // n = total nodes including self
                let n = connected_count + 1;
                match self.fault_model {
                    // Crash-fault: 2f+1 simple majority.
                    FaultModel::Crash => n / 2 + 1,
                    // Byzantine-fault: 3f+1 quorum, threshold = n - f
                    // where f = floor((n-1)/3).
                    FaultModel::Bft => {
                        let f = n.saturating_sub(1) / 3;
                        n - f
                    }
                }
            }
        }
    }

    /// Minimum participating node count required for genuine Byzantine-fault
    /// tolerance (f >= 1) under the SCP 3f+1 bound.
    ///
    /// `3f + 1 <= n` with `f >= 1` requires `n >= 4`. Below this the quorum is
    /// degenerate (n-of-n or a bare crash-majority) and tolerates *zero*
    /// Byzantine faults regardless of the configured [`FaultModel`].
    ///
    /// This is a *necessary* bound, not a sufficient one: whether a given
    /// `t`-of-`n` set tolerates a fault is [`byzantine_tolerance`]`(n, t) >= 1`
    /// (e.g. the Crash-majority 3-of-5 tolerates zero, #1843). The status flag
    /// uses that formula; this constant remains the operator-action
    /// membership policy floor.
    pub const MIN_BFT_NODES: usize = 4;

    /// Whether a `Recommended`-mode cluster of `node_count` participating nodes
    /// (including self) is genuinely Byzantine-fault-tolerant.
    ///
    /// In `Recommended` mode returns
    /// `byzantine_tolerance(n, effective_threshold(n - 1)) >= 1` with
    /// `n = node_count`: the auto-derived `t`-of-`n` set must tolerate at
    /// least one Byzantine fault (#1843). Under `Bft` that holds for every
    /// `n >= 4`. Under the default `Crash` majority (`t = n/2 + 1`) it holds
    /// only for even `n >= 4`: at odd `n` the majority gives `2t - n = 1`, so
    /// two quorums may share only one member and `f = 0` (3-of-5, 4-of-7,
    /// 5-of-9 all tolerate zero Byzantine faults).
    ///
    /// In `Explicit` mode `node_count` is ignored and the answer comes from
    /// the configured threshold and member list via
    /// [`Self::explicit_byzantine_tolerance`] — an n-of-n quorum tolerates
    /// zero faults no matter how many nodes it has (#1546). `local_peer_id`
    /// (base58) lets explicit mode drop self from `members`, exactly as the
    /// quorum gate does; it is unused in `Recommended` mode.
    ///
    /// Below 4 nodes the auto-derived quorum is always degenerate — n=2 ->
    /// 2-of-2, n=3 -> 3-of-3 under `Bft`, or a bare crash-majority under
    /// `Crash`. See [`Self::is_degenerate_quorum`].
    pub fn is_bft_fault_tolerant(&self, node_count: usize, local_peer_id: &str) -> bool {
        match self.mode {
            QuorumMode::Explicit => self.explicit_byzantine_tolerance(local_peer_id) >= 1,
            QuorumMode::Recommended => {
                node_count >= 1
                    && byzantine_tolerance(node_count, self.effective_threshold(node_count - 1))
                        >= 1
            }
        }
    }

    /// Size `n` (including self) of the quorum set the gate actually builds
    /// from `members` in `Explicit` mode.
    ///
    /// Mirrors the Explicit branch of `gated_scp_quorum_set` in
    /// `commands/run.rs`: entries that do not parse as a base58 PeerId are
    /// skipped, self is skipped (an operator may pin it, and fleets often
    /// share one full roster), and duplicates count once. Counting the raw
    /// list instead overstates `n` and reports a 5-of-5 fleet as f=1 (#1546).
    pub fn explicit_quorum_size(&self, local_peer_id: &str) -> usize {
        let local = local_peer_id.parse::<libp2p::PeerId>().ok();
        let mut others: Vec<libp2p::PeerId> = Vec::new();
        for member in &self.members {
            let Ok(peer_id) = member.parse::<libp2p::PeerId>() else {
                continue;
            };
            if Some(peer_id) == local || others.contains(&peer_id) {
                continue;
            }
            others.push(peer_id);
        }
        others.len() + 1
    }

    /// Byzantine faults `f` an `Explicit`-mode quorum tolerates, from its
    /// threshold `t` and the effective quorum size `n` from
    /// [`Self::explicit_quorum_size`] (#1546).
    ///
    /// Liveness needs `n - t >= f` (a quorum survives `f` silent members) and
    /// safety needs `2t - n > f` (any two quorums share an honest member), so
    /// `f = min(n - t, 2t - n - 1)`. An n-of-n quorum gives `f = 0`: one lost
    /// or slow member halts the network.
    pub fn explicit_byzantine_tolerance(&self, local_peer_id: &str) -> usize {
        let n = self.explicit_quorum_size(local_peer_id);
        byzantine_tolerance(n, self.threshold as usize)
    }

    /// Whether the quorum is *degenerate*: it tolerates zero Byzantine faults.
    ///
    /// This is the inverse of [`Self::is_bft_fault_tolerant`]: in
    /// `Recommended` mode it is `true` when the auto-derived `t`-of-`n` set
    /// has zero [`byzantine_tolerance`] (every `n <= 3`, and odd `n` under the
    /// `Crash` majority, #1843); in `Explicit` mode it is `true` when
    /// [`Self::explicit_byzantine_tolerance`] is zero (e.g. n-of-n).
    pub fn is_degenerate_quorum(&self, node_count: usize, local_peer_id: &str) -> bool {
        !self.is_bft_fault_tolerant(node_count, local_peer_id)
    }

    /// Build the loud operator warning for a degenerate quorum, or `None` when
    /// the quorum tolerates at least one Byzantine fault.
    ///
    /// The wording is deliberately honest (#509 research, #510 Thread A): a
    /// degenerate cluster is **not Byzantine-fault-tolerant at all** — it
    /// tolerates *zero* Byzantine faults, not merely "degraded". The message
    /// names the real `t`-of-`n` set (#1843): below 4 nodes `3f + 1 >= 4` is
    /// the hard bound; at odd `n >= 5` under the `Crash` majority the fix is
    /// an even member count or `fault_model = "bft"`.
    pub fn degenerate_quorum_warning(
        &self,
        node_count: usize,
        local_peer_id: &str,
    ) -> Option<String> {
        if !self.is_degenerate_quorum(node_count, local_peer_id) {
            return None;
        }
        if matches!(self.mode, QuorumMode::Explicit) {
            let n = self.explicit_quorum_size(local_peer_id);
            let t = self.threshold;
            return Some(format!(
                "WARNING: explicit {t}-of-{n} quorum is NOT \
                 Byzantine-fault-tolerant — it tolerates ZERO node failures. \
                 f=1 needs n - t >= 1 and 2t - n >= 2 (e.g. 4-of-5)."
            ));
        }
        let n = node_count;
        let t = self.effective_threshold(n.saturating_sub(1));
        let remedy = if n < Self::MIN_BFT_NODES {
            "Add a 4th independent operator for f=1 BFT (3f+1>=4)."
        } else {
            "Use an even member count or fault_model = \"bft\" for f=1 BFT \
             (needs 2t - n >= 2)."
        };
        Some(format!(
            "WARNING: {n}-node cluster in recommended mode is NOT \
             Byzantine-fault-tolerant — its {t}-of-{n} quorum tolerates ZERO \
             Byzantine faults (f=0; crash-stop only, not BFT). {remedy}"
        ))
    }

    /// Check if we can reach quorum with the given connected peers
    /// Returns (can_mine, quorum_size, threshold)
    pub fn can_reach_quorum(&self, connected_peer_ids: &[String]) -> (bool, usize, usize) {
        match self.mode {
            QuorumMode::Explicit => {
                // Count how many of our trusted members are connected
                let trusted_connected: usize = connected_peer_ids
                    .iter()
                    .filter(|p| self.members.contains(p))
                    .count();

                // Quorum includes self + trusted connected peers
                let quorum_size = trusted_connected + 1;
                let threshold = self.threshold as usize;

                (quorum_size >= threshold, quorum_size, threshold)
            }
            QuorumMode::Recommended => {
                // In recommended mode, we trust all connected peers
                let connected = connected_peer_ids.len();

                // Must have at least min_peers connected
                if connected < self.min_peers as usize {
                    return (false, connected + 1, self.min_peers as usize + 1);
                }

                // Quorum includes self + all connected peers
                let quorum_size = connected + 1;
                let threshold = self.effective_threshold(connected);

                (quorum_size >= threshold, quorum_size, threshold)
            }
        }
    }
}

fn default_threshold() -> u32 {
    2
}

fn default_min_peers() -> u32 {
    1
}

/// Default cap on auto-promoted (non-curated) quorum members (#651). See
/// [`QuorumConfig::max_auto_members`].
fn default_max_auto_members() -> u32 {
    8
}

/// Maximum quorum set members (keeps things simple)
pub const MAX_QUORUM_MEMBERS: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintingConfig {
    /// Whether minting is enabled
    #[serde(default)]
    pub enabled: bool,

    /// Number of minting threads (0 = auto-detect)
    #[serde(default = "default_threads")]
    pub threads: u32,

    /// Stop minting while the wallet holds a large balance and no transaction
    /// is pending. Turn this off where the chain must keep growing without
    /// payments: wallets need new blocks to find decoys (#2145).
    #[serde(default = "default_pause_on_high_balance")]
    pub pause_on_high_balance: bool,
}

fn default_pause_on_high_balance() -> bool {
    true
}

fn default_threads() -> u32 {
    0
}

/// Faucet configuration for testnet coin distribution.
///
/// The faucet allows users to request testnet coins for testing purposes.
/// It includes rate limiting to prevent abuse.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaucetConfig {
    /// Whether the faucet is enabled.
    /// Default: false (must be explicitly enabled)
    #[serde(default)]
    pub enabled: bool,

    /// Amount to dispense per request in picocredits.
    /// Default: 1 BTH (1_000_000_000_000 picocredits)
    #[serde(default = "default_faucet_amount")]
    pub amount: u64,

    /// Maximum requests per IP address per hour.
    /// Default: 5
    #[serde(default = "default_faucet_per_ip_hourly_limit")]
    pub per_ip_hourly_limit: u32,

    /// Maximum requests per destination address per 24 hours.
    /// Default: 3
    #[serde(default = "default_faucet_per_address_daily_limit")]
    pub per_address_daily_limit: u32,

    /// Maximum total BTH to dispense per day (in picocredits).
    /// Default: 10,000 BTH (10_000_000_000_000_000 picocredits)
    #[serde(default = "default_faucet_daily_limit")]
    pub daily_limit: u64,

    /// Minimum seconds between requests from the same IP.
    /// Default: 60 seconds
    #[serde(default = "default_faucet_cooldown")]
    pub cooldown_secs: u64,
}

/// 1 BTH in picocredits
fn default_faucet_amount() -> u64 {
    1_000_000_000_000
}

fn default_faucet_per_ip_hourly_limit() -> u32 {
    5
}

fn default_faucet_per_address_daily_limit() -> u32 {
    3
}

/// 10,000 BTH in picocredits
fn default_faucet_daily_limit() -> u64 {
    10_000_000_000_000_000
}

fn default_faucet_cooldown() -> u64 {
    60
}

impl Default for FaucetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: default_faucet_amount(),
            per_ip_hourly_limit: default_faucet_per_ip_hourly_limit(),
            per_address_daily_limit: default_faucet_per_address_daily_limit(),
            daily_limit: default_faucet_daily_limit(),
            cooldown_secs: default_faucet_cooldown(),
        }
    }
}

/// Telemetry configuration for distributed tracing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryConfig {
    /// Whether telemetry export is enabled
    #[serde(default)]
    pub enabled: bool,

    /// OTLP endpoint (gRPC) for trace export
    #[serde(default = "default_telemetry_endpoint")]
    pub endpoint: String,

    /// Service name for traces
    #[serde(default = "default_service_name")]
    pub service_name: String,

    /// Sampling rate (0.0 to 1.0)
    /// 0.1 = 10% of traces, 1.0 = all traces
    #[serde(default = "default_sampling_rate")]
    pub sampling_rate: f64,
}

fn default_telemetry_endpoint() -> String {
    "http://localhost:4317".to_string()
}

fn default_service_name() -> String {
    "botho-node".to_string()
}

fn default_sampling_rate() -> f64 {
    1.0
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: default_telemetry_endpoint(),
            service_name: default_service_name(),
            sampling_rate: default_sampling_rate(),
        }
    }
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            gossip_port: None,    // Uses network-specific default
            rpc_port: None,       // Uses network-specific default
            metrics_port: None,   // Uses network-specific default (9090/19090)
            listen_address: None, // Binds 0.0.0.0
            cors_origins: default_cors_origins(),
            bootstrap_peers: Vec::new(), // Uses DNS discovery or network-specific defaults
            dns_seeds: DnsSeedConfig::default(),
            fallback_seeds: default_fallback_seeds(),
            node_key_path: None, // Defaults to <data_dir>/node_key

            quorum: QuorumConfig::default(),
            api_keys: Vec::new(),
            max_connections_per_ip: default_max_connections_per_ip(),
            connection_whitelist: Vec::new(),
        }
    }
}

impl Default for MintingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threads: 0,
            pause_on_high_balance: default_pause_on_high_balance(),
        }
    }
}

impl Config {
    /// Create a new config with the given mnemonic
    pub fn new(mnemonic: String, network_type: Network) -> Self {
        Self {
            network_type,
            wallet: Some(WalletConfig {
                mnemonic,
                subaddress_min: 0,
                subaddress_max: default_customer_subaddress_max(),
            }),
            network: NetworkConfig::default(),
            minting: MintingConfig::default(),
            faucet: FaucetConfig::default(),
            telemetry: TelemetryConfig::default(),
            rpc: RpcConfig::default(),
        }
    }

    /// Create a new config without a wallet (for relay/seed nodes)
    pub fn new_relay(network_type: Network) -> Self {
        Self {
            network_type,
            wallet: None,
            network: NetworkConfig::default(),
            minting: MintingConfig::default(),
            faucet: FaucetConfig::default(),
            telemetry: TelemetryConfig::default(),
            rpc: RpcConfig::default(),
        }
    }

    /// Get the network type
    pub fn network_type(&self) -> Network {
        self.network_type
    }

    /// Load config from a file
    pub fn load(path: &Path) -> Result<Self> {
        let contents = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config from {}", path.display()))?;

        toml::from_str(&contents)
            .with_context(|| format!("Failed to parse config from {}", path.display()))
    }

    /// Save config to a file
    pub fn save(&self, path: &Path) -> Result<()> {
        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory {}", parent.display()))?;
        }

        let contents = toml::to_string_pretty(self).context("Failed to serialize config")?;

        fs::write(path, contents)
            .with_context(|| format!("Failed to write config to {}", path.display()))?;

        // Set restrictive permissions on config file (contains secrets)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o600);
            fs::set_permissions(path, perms)
                .with_context(|| format!("Failed to set permissions on {}", path.display()))?;
        }

        Ok(())
    }

    /// Check if config file exists
    pub fn exists(path: &Path) -> bool {
        path.exists()
    }
}

/// Get the base botho directory (~/.botho)
pub fn base_data_dir() -> PathBuf {
    dirs::home_dir()
        .expect("Could not determine home directory")
        .join(".botho")
}

/// Get the network-specific data directory (~/.botho/testnet or
/// ~/.botho/mainnet)
pub fn data_dir(network: Network) -> PathBuf {
    base_data_dir().join(network.dir_name())
}

/// Get the config file path for a network
pub fn config_path(network: Network) -> PathBuf {
    data_dir(network).join("config.toml")
}

/// Get the ledger database path for a network
pub fn ledger_db_path(network: Network) -> PathBuf {
    data_dir(network).join("ledger")
}

/// Get the ledger database path from config file path
pub fn ledger_db_path_from_config(config_path: &Path) -> PathBuf {
    config_path.parent().unwrap_or(config_path).join("ledger")
}

/// Get the persistent libp2p node-key path from the config file path (issue
/// #439).
///
/// Defaults to `<data_dir>/node_key` (the data dir is the directory containing
/// `config.toml`, the same dir that holds `ledger/`). This is the file that
/// stores the node's identity keypair so its peer ID is stable across restarts.
pub fn node_key_path_from_config(config_path: &Path) -> PathBuf {
    config_path.parent().unwrap_or(config_path).join("node_key")
}

/// Get the wallet database path for a network
pub fn wallet_db_path(network: Network) -> PathBuf {
    data_dir(network).join("wallet")
}

/// Check if mainnet is enabled
///
/// During beta, mainnet is disabled by default.
/// Set BOTHO_ENABLE_MAINNET=1 to enable.
pub fn is_mainnet_enabled() -> bool {
    std::env::var("BOTHO_ENABLE_MAINNET")
        .map(|v| v == "1" || v.to_lowercase() == "true")
        .unwrap_or(false)
}

/// Whether the local dev/test RPC surface is enabled.
///
/// Some testnet conveniences are unsafe to expose on an *internet-facing*
/// public testnet node even though they are firewalled off mainnet:
///
///   * `dev_settleToBackground` — an unauthenticated, CPU-heavy (full UTXO scan
///     + CLSAG ring build), *mutating* self-send RPC, and
///   * lifting the anonymous RPC rate limit to effectively unlimited.
///
/// Both are DoS-amplification vectors if reachable on a live public node, so
/// they are gated on Testnet AND this explicit opt-in flag (off by default).
/// The local full-loop e2e harness (`botho-testnet`) sets it for the throwaway
/// nodes it spawns; a normal `botho --testnet run` does not, so a public
/// testnet node keeps its 100/min anonymous limit and never exposes the dev
/// RPC. Mainnet is unaffected (already firewalled by network type).
///
/// Set `BOTHO_ENABLE_DEV_RPC=1` (or `true`) to enable.
pub fn is_dev_rpc_enabled() -> bool {
    std::env::var("BOTHO_ENABLE_DEV_RPC")
        .map(|v| v == "1" || v.to_lowercase() == "true")
        .unwrap_or(false)
}

/// Validate that the requested network can be used.
/// Returns an error if mainnet is requested but not enabled.
pub fn validate_network(network: Network) -> Result<()> {
    if network == Network::Mainnet && !is_mainnet_enabled() {
        return Err(anyhow!(
            "Mainnet is not yet enabled.\n\
             \n\
             Botho is currently in beta. Only testnet is available.\n\
             \n\
             To use testnet (recommended):\n\
             $ botho --testnet init\n\
             \n\
             To enable mainnet (for developers only):\n\
             $ BOTHO_ENABLE_MAINNET=1 botho --mainnet init"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_rpc_quota_config_admission() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut base = toml::Value::try_from(Config::new_relay(Network::Testnet)).unwrap();
        base.as_table_mut().unwrap().remove("rpc");
        let base = toml::to_string(&base).unwrap();
        fs::write(&path, &base).unwrap();
        assert_eq!(Config::load(&path).unwrap().rpc.requests_per_minute(), 100);
        for (section, expected) in [
            ("[rpc]".to_string(), 100),
            ("[rpc]\nrequests_per_minute = 1".to_string(), 1),
            ("[rpc]\nrequests_per_minute = 600".to_string(), 600),
            ("[rpc]\nrequests_per_minute = 10000".to_string(), 10000),
        ] {
            fs::write(&path, format!("{base}\n{section}\n")).unwrap();
            let config = Config::load(&path).unwrap();
            assert_eq!(config.rpc.requests_per_minute(), expected);
            config.save(&path).unwrap();
            assert_eq!(
                Config::load(&path).unwrap().rpc.requests_per_minute(),
                expected
            );
        }
        for invalid in [
            "0",
            "10001",
            "-1",
            "4294967296",
            "600.0",
            "true",
            "\"600\"",
            "[600]",
        ] {
            fs::write(
                &path,
                format!("{base}\n[rpc]\nrequests_per_minute = {invalid}\n"),
            )
            .unwrap();
            assert!(Config::load(&path).is_err(), "accepted {invalid}");
        }
    }

    // ---- Issue #1582: `network.listen_address` ----

    #[test]
    fn test_listen_address_unset_binds_all_ipv4_interfaces() {
        let unspecified: IpAddr = "0.0.0.0".parse().unwrap();
        for cfg in [NetworkConfig::default(), network_from_toml("")] {
            assert_eq!(cfg.listen_address, None);
            assert_eq!(cfg.listen_address(), unspecified);
            for network in [Network::Mainnet, Network::Testnet] {
                assert_eq!(
                    cfg.rpc_socket_addr(network),
                    SocketAddr::new(unspecified, network.default_rpc_port())
                );
                assert_eq!(cfg.metrics_socket_addr(network).unwrap().ip(), unspecified);
            }
        }
        // Unset key is not written back out, so saved configs stay unchanged.
        assert!(!toml::to_string(&NetworkConfig::default())
            .unwrap()
            .contains("listen_address"));
    }

    #[test]
    fn test_listen_address_applies_to_rpc_and_metrics() {
        let cfg = network_from_toml(
            "listen_address = \"127.0.0.1\"\nrpc_port = 8101\nmetrics_port = 8090\n",
        );
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(cfg.listen_address(), lo);
        assert_eq!(
            cfg.rpc_socket_addr(Network::Testnet),
            SocketAddr::new(lo, 8101)
        );
        assert_eq!(
            cfg.metrics_socket_addr(Network::Testnet),
            Some(SocketAddr::new(lo, 8090))
        );
        // metrics_port = 0 still disables metrics regardless of address.
        let off = network_from_toml("listen_address = \"127.0.0.1\"\nmetrics_port = 0\n");
        assert_eq!(off.metrics_socket_addr(Network::Mainnet), None);
    }

    #[test]
    fn test_pause_on_high_balance_defaults_on_and_can_be_turned_off() {
        let old: MintingConfig = toml::from_str("enabled = true\nthreads = 2\n").unwrap();
        assert!(old.pause_on_high_balance);
        assert!(MintingConfig::default().pause_on_high_balance);
        let faucet = include_str!("../../infra/faucet/faucet-config.toml.template");
        let faucet: Config = toml::from_str(faucet).unwrap();
        assert!(!faucet.minting.pause_on_high_balance);
    }

    #[test]
    fn test_listen_address_accepts_ipv6_and_roundtrips() {
        for raw in ["::1", "::", "10.0.0.5", "127.0.0.1"] {
            let cfg = network_from_toml(&format!("listen_address = \"{raw}\"\n"));
            assert_eq!(cfg.listen_address(), raw.parse::<IpAddr>().unwrap());
            let back: NetworkConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(back.listen_address, cfg.listen_address);
        }
    }

    /// Acceptance: binding the RPC/metrics socket addresses derived from a
    /// loopback `listen_address` yields loopback-only listeners.
    #[test]
    fn test_listen_address_loopback_socket_bind() {
        let cfg =
            network_from_toml("listen_address = \"127.0.0.1\"\nrpc_port = 0\nmetrics_port = 1\n");
        let rpc = std::net::TcpListener::bind(cfg.rpc_socket_addr(Network::Testnet)).unwrap();
        assert!(rpc.local_addr().unwrap().ip().is_loopback());
        let mut metrics_addr = cfg.metrics_socket_addr(Network::Testnet).unwrap();
        metrics_addr.set_port(0); // ephemeral, but same configured IP
        let metrics = std::net::TcpListener::bind(metrics_addr).unwrap();
        assert!(metrics.local_addr().unwrap().ip().is_loopback());
    }

    #[test]
    fn test_listen_address_invalid_fails_config_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for invalid in [
            "\"localhost\"",
            "\"127.0.0.1:7100\"",
            "\"[::1]\"",
            "\"999.0.0.1\"",
            "\"\"",
            "7",
        ] {
            fs::write(
                &path,
                format!("[network]\nlisten_address = {invalid}\n[minting]\n"),
            )
            .unwrap();
            let err = format!("{:#}", Config::load(&path).unwrap_err());
            assert!(err.contains("listen_address"), "{invalid}: {err}");
        }
        // Sanity: the same file with a valid address loads.
        fs::write(
            &path,
            "[network]\nlisten_address = \"127.0.0.1\"\n[minting]\n",
        )
        .unwrap();
        assert!(Config::load(&path).is_ok());
    }

    // ---- Issue #1578: `network.fallback_seeds` opt-out ----

    fn network_from_toml(toml_str: &str) -> NetworkConfig {
        toml::from_str(toml_str).expect("parse [network]")
    }

    #[tokio::test]
    async fn bootstrap_refresh_ends_for_configured_or_dns_disabled_nodes() {
        for settings in [
            "bootstrap_peers = [\"/ip4/127.0.0.1/tcp/17100\"]",
            "fallback_seeds = false\n[dns_seeds]\nenabled = false",
            "[dns_seeds]\nenabled = false",
        ] {
            let config = network_from_toml(settings);
            let mut updates = config.bootstrap_peer_updates(Network::Testnet);
            assert_eq!(
                updates.next().await,
                Some(config.resolve_bootstrap_peers(Network::Testnet))
            );
            assert!(updates.next().await.is_none());
        }
    }

    #[test]
    fn test_fallback_seeds_defaults_to_true_when_omitted() {
        assert!(network_from_toml("").fallback_seeds);
        assert!(network_from_toml("bootstrap_peers = []\n").fallback_seeds);
        assert!(NetworkConfig::default().fallback_seeds);
        assert!(!network_from_toml("fallback_seeds = false\n").fallback_seeds);
        assert!(network_from_toml("fallback_seeds = true\n").fallback_seeds);
    }

    #[test]
    fn test_fallback_seeds_toml_roundtrip() {
        for value in [true, false] {
            let cfg = network_from_toml(&format!("fallback_seeds = {value}\n"));
            let back: NetworkConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(back.fallback_seeds, value);
        }
    }

    #[tokio::test]
    async fn test_empty_bootstrap_peers_without_key_still_uses_fallback() {
        // Regression guard for BaaS configs (infra/baas/node-bootstrap.sh):
        // `bootstrap_peers = []`, DNS disabled, no `fallback_seeds` key ->
        // unchanged behaviour, the hardcoded seeds.
        let cfg = network_from_toml("bootstrap_peers = []\n[dns_seeds]\nenabled = false\n");
        for network in [Network::Testnet, Network::Mainnet] {
            let expected = crate::network::fallback_seeds(network);
            assert!(!expected.is_empty());
            assert_eq!(cfg.bootstrap_peers(network), expected);
            let resolved = cfg.resolve_bootstrap_peers_async(network).await;
            assert_eq!(resolved.peers, expected);
            assert_eq!(resolved.source, BootstrapSource::FallbackSeeds);
            assert_eq!(cfg.bootstrap_peers_async(network).await, expected);
        }
    }

    #[tokio::test]
    async fn test_configured_bootstrap_peers_unchanged_by_fallback_flag() {
        let peers = vec!["/ip4/10.0.0.1/tcp/17100".to_string()];
        for fallback in [true, false] {
            let cfg = NetworkConfig {
                bootstrap_peers: peers.clone(),
                fallback_seeds: fallback,
                ..NetworkConfig::default()
            };
            assert_eq!(cfg.bootstrap_peers(Network::Testnet), peers);
            let resolved = cfg.resolve_bootstrap_peers_async(Network::Testnet).await;
            assert_eq!(resolved.peers, peers);
            assert_eq!(resolved.source, BootstrapSource::Configured);
        }
    }

    /// The isolation recipe: `fallback_seeds = false`, DNS disabled, empty
    /// list -> both resolvers return nothing, so no hardcoded seed is dialed.
    #[tokio::test]
    async fn test_isolated_config_resolves_no_bootstrap_peers() {
        let cfg = network_from_toml(
            "bootstrap_peers = []\nfallback_seeds = false\n[dns_seeds]\nenabled = false\n",
        );
        for network in [Network::Testnet, Network::Mainnet] {
            assert!(cfg.bootstrap_peers(network).is_empty());
            assert_eq!(
                cfg.resolve_bootstrap_peers(network).source,
                BootstrapSource::None
            );
            let resolved = cfg.resolve_bootstrap_peers_async(network).await;
            assert!(resolved.peers.is_empty(), "got {:?}", resolved.peers);
            assert_eq!(resolved.source, BootstrapSource::None);
            assert!(cfg.bootstrap_peers_async(network).await.is_empty());
        }
    }

    /// DNS enabled with a private domain and `fallback_seeds = false`: the
    /// flag must reach `DnsSeedDiscovery` (`.with_fallback(..)`), so a DNS
    /// miss resolves to nothing instead of the hardcoded public seeds.
    ///
    /// Offline and deterministic: `.invalid` is an RFC 6761 special-use name,
    /// which hickory's caching client answers locally with NXDOMAIN without
    /// sending a query, so the lookup always misses and reaches the miss
    /// branch. The `fallback_seeds = true` half proves the miss branch is
    /// what is being exercised.
    #[tokio::test]
    async fn test_dns_private_domain_without_fallback_resolves_no_peers() {
        for network in [Network::Testnet, Network::Mainnet] {
            let isolated = network_from_toml(
                "bootstrap_peers = []\nfallback_seeds = false\n[dns_seeds]\nenabled = true\n\
                 domain = \"seeds.botho-test.invalid\"\n",
            );
            let resolved = isolated.resolve_bootstrap_peers_async(network).await;
            assert!(resolved.peers.is_empty(), "got {:?}", resolved.peers);
            assert_eq!(resolved.source, BootstrapSource::None);
            assert!(isolated.bootstrap_peers_async(network).await.is_empty());

            let public = network_from_toml(
                "bootstrap_peers = []\n[dns_seeds]\nenabled = true\n\
                 domain = \"seeds.botho-test.invalid\"\n",
            );
            let resolved = public.resolve_bootstrap_peers_async(network).await;
            assert_eq!(resolved.peers, crate::network::fallback_seeds(network));
            assert_eq!(resolved.source, BootstrapSource::FallbackSeeds);
        }
    }

    #[test]
    fn test_bootstrap_source_labels() {
        assert_eq!(BootstrapSource::Configured.as_str(), "configured");
        assert_eq!(BootstrapSource::Dns.as_str(), "dns");
        assert_eq!(BootstrapSource::FallbackSeeds.as_str(), "fallback_seeds");
        assert_eq!(BootstrapSource::None.as_str(), "none");
    }

    #[test]
    fn test_config_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let config = Config::new("word1 word2 word3".to_string(), Network::Testnet);
        config.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.mnemonic(), Some("word1 word2 word3"));
        assert_eq!(loaded.network_type(), Network::Testnet);
    }

    #[test]
    fn test_config_relay_mode() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let config = Config::new_relay(Network::Testnet);
        assert!(!config.has_wallet());
        config.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert!(!loaded.has_wallet());
        assert_eq!(loaded.mnemonic(), None);
    }

    #[test]
    fn test_network_specific_paths() {
        let testnet_dir = data_dir(Network::Testnet);
        let mainnet_dir = data_dir(Network::Mainnet);

        assert!(testnet_dir.ends_with("testnet"));
        assert!(mainnet_dir.ends_with("mainnet"));
        assert_ne!(testnet_dir, mainnet_dir);
    }

    #[test]
    fn test_network_specific_ports() {
        let config = NetworkConfig::default();

        // Testnet ports should be offset by 10000
        assert_eq!(config.gossip_port(Network::Testnet), 17100);
        assert_eq!(config.gossip_port(Network::Mainnet), 7100);
        assert_eq!(config.rpc_port(Network::Testnet), 17101);
        assert_eq!(config.rpc_port(Network::Mainnet), 7101);
    }

    #[test]
    fn test_validate_network_testnet() {
        // Testnet should always be valid
        assert!(validate_network(Network::Testnet).is_ok());
    }

    #[test]
    fn test_validate_network_mainnet() {
        // Mainnet should be invalid unless env var is set
        // (We can't easily test the enabled case without affecting other tests)
        if !is_mainnet_enabled() {
            assert!(validate_network(Network::Mainnet).is_err());
        }
    }

    #[test]
    fn test_quorum_config_default() {
        let quorum = QuorumConfig::default();
        assert_eq!(quorum.mode, QuorumMode::Recommended);
        assert_eq!(quorum.threshold, 2);
        assert_eq!(quorum.min_peers, 1);
        assert!(quorum.members.is_empty());
        // #651 promotion gate: cap defaults to 8 — comfortably above the
        // 5-node live testnet (self + 4 peers) so small clusters see zero
        // behavior change.
        assert_eq!(quorum.max_auto_members, 8);
    }

    #[test]
    fn test_quorum_max_auto_members_serde_default() {
        // Existing config files without the #651 gate key must keep parsing
        // and get the default cap.
        let quorum: QuorumConfig = toml::from_str("").unwrap();
        assert_eq!(quorum.max_auto_members, 8);

        // And an explicit value is honored.
        let quorum: QuorumConfig = toml::from_str("max_auto_members = 3").unwrap();
        assert_eq!(quorum.max_auto_members, 3);
    }

    #[test]
    fn test_quorum_explicit_mode() {
        let quorum = QuorumConfig {
            mode: QuorumMode::Explicit,
            fault_model: FaultModel::default(),
            threshold: 2,
            members: vec!["peer1".to_string(), "peer2".to_string()],
            min_peers: 1,
            max_auto_members: 8,
        };

        // No peers connected - can't reach quorum
        let (can_mine, size, thresh) = quorum.can_reach_quorum(&[]);
        assert!(!can_mine);
        assert_eq!(size, 1); // just self
        assert_eq!(thresh, 2);

        // One trusted peer connected - can reach 2-of-2
        let (can_mine, size, thresh) = quorum.can_reach_quorum(&["peer1".to_string()]);
        assert!(can_mine);
        assert_eq!(size, 2); // self + peer1
        assert_eq!(thresh, 2);

        // Untrusted peer connected - doesn't count
        let (can_mine, _, _) = quorum.can_reach_quorum(&["untrusted".to_string()]);
        assert!(!can_mine);
    }

    #[test]
    fn test_quorum_recommended_mode() {
        // Default fault model is crash (2f+1 simple majority).
        let quorum = QuorumConfig {
            mode: QuorumMode::Recommended,
            fault_model: FaultModel::Crash,
            threshold: 2,    // ignored in recommended mode
            members: vec![], // ignored in recommended mode
            min_peers: 1,
            max_auto_members: 8,
        };

        // No peers - can't mine
        let (can_mine, _, _) = quorum.can_reach_quorum(&[]);
        assert!(!can_mine);

        // One peer - can mine (2 nodes, threshold=2)
        let (can_mine, size, thresh) = quorum.can_reach_quorum(&["peer1".to_string()]);
        assert!(can_mine);
        assert_eq!(size, 2);
        assert_eq!(thresh, 2); // 2-of-2 (can't tolerate a fault at n=2)

        // Two peers - can mine (3 nodes, threshold=2 under crash 2f+1).
        // Crash with n=3: floor(3/2)+1 = 2 -> 2-of-3 (tolerates 1 crash/lag).
        let (can_mine, size, thresh) =
            quorum.can_reach_quorum(&["peer1".to_string(), "peer2".to_string()]);
        assert!(can_mine);
        assert_eq!(size, 3);
        assert_eq!(thresh, 2); // 2-of-3 under crash fault model
    }

    #[test]
    fn test_quorum_effective_threshold_crash() {
        // Crash fault model (DEFAULT): 2f+1 simple majority = floor(n/2) + 1.
        let quorum = QuorumConfig::default();
        assert_eq!(quorum.fault_model, FaultModel::Crash);

        // connected_count = n - 1 (peers; n includes self).
        assert_eq!(quorum.effective_threshold(0), 1); // n=1: 1-of-1
        assert_eq!(quorum.effective_threshold(1), 2); // n=2: 2-of-2
        assert_eq!(quorum.effective_threshold(2), 2); // n=3: 2-of-3
        assert_eq!(quorum.effective_threshold(3), 3); // n=4: 3-of-4
        assert_eq!(quorum.effective_threshold(4), 3); // n=5: 3-of-5
        assert_eq!(quorum.effective_threshold(5), 4); // n=6: 4-of-6
    }

    #[test]
    fn test_quorum_effective_threshold_bft() {
        // BFT fault model: 3f+1 quorum = n - floor((n-1)/3).
        let quorum = QuorumConfig {
            mode: QuorumMode::Recommended,
            fault_model: FaultModel::Bft,
            threshold: 2,
            members: vec![],
            min_peers: 1,
            max_auto_members: 8,
        };

        assert_eq!(quorum.effective_threshold(0), 1); // n=1: 1-of-1
        assert_eq!(quorum.effective_threshold(1), 2); // n=2: 2-of-2
        assert_eq!(quorum.effective_threshold(2), 3); // n=3: 3-of-3
        assert_eq!(quorum.effective_threshold(3), 3); // n=4: 3-of-4
        assert_eq!(quorum.effective_threshold(4), 4); // n=5: 4-of-5
        assert_eq!(quorum.effective_threshold(5), 5); // n=6: 5-of-6
    }

    #[test]
    fn test_quorum_degenerate_below_four_recommended() {
        // #1843: the flag follows the f of the auto-derived t-of-n set. Under
        // the default Crash majority (t = n/2 + 1) odd n has 2t - n = 1, so it
        // tolerates zero Byzantine faults; only even n >= 4 is BFT.
        let crash = QuorumConfig::default();
        assert_eq!(crash.mode, QuorumMode::Recommended);
        assert_eq!(crash.fault_model, FaultModel::Crash);
        let crash_table = [
            (1, false),
            (2, false),
            (3, false),
            (4, true),
            (5, false),
            (6, true),
            (7, false),
            (8, true),
        ];
        for (n, bft) in crash_table {
            assert_eq!(
                crash.is_bft_fault_tolerant(n, ""),
                bft,
                "Crash n={n}: expected is_bft_fault_tolerant={bft}"
            );
            assert_eq!(
                crash.is_degenerate_quorum(n, ""),
                !crash.is_bft_fault_tolerant(n, ""),
                "Crash n={n}: degenerate must be the inverse"
            );
        }

        // Under Bft (t = n - floor((n-1)/3)) every n >= 4 tolerates f >= 1.
        let bft = QuorumConfig {
            fault_model: FaultModel::Bft,
            ..QuorumConfig::default()
        };
        for n in 1..=12 {
            assert_eq!(
                bft.is_bft_fault_tolerant(n, ""),
                n >= 4,
                "Bft n={n}: expected is_bft_fault_tolerant={}",
                n >= 4
            );
            assert_eq!(
                bft.is_degenerate_quorum(n, ""),
                !bft.is_bft_fault_tolerant(n, ""),
                "Bft n={n}: degenerate must be the inverse"
            );
        }
    }

    /// #1843: in Recommended mode the flag is exactly "the auto-derived
    /// t-of-n set has f >= 1", for both fault models — the same formula
    /// behind `quorumByzantineTolerance`.
    #[test]
    fn recommended_flag_matches_byzantine_tolerance() {
        for fault_model in [FaultModel::Crash, FaultModel::Bft] {
            let cfg = QuorumConfig {
                fault_model,
                ..QuorumConfig::default()
            };
            for n in 1..=16usize {
                let t = cfg.effective_threshold(n - 1);
                assert_eq!(
                    cfg.is_bft_fault_tolerant(n, ""),
                    byzantine_tolerance(n, t) >= 1,
                    "{fault_model:?} n={n} t={t}"
                );
                assert_eq!(
                    cfg.is_degenerate_quorum(n, ""),
                    byzantine_tolerance(n, t) == 0,
                    "{fault_model:?} n={n} t={t}"
                );
            }
        }
    }

    /// #1843: the flag equals `byzantine_tolerance(n, t) >= 1` over every
    /// explicit t-of-n with n <= 13 (members excluding self = n - 1).
    #[test]
    fn explicit_flag_matches_byzantine_tolerance_all_thresholds() {
        for n in 1..=13usize {
            for t in 1..=n {
                let cfg = explicit(t as u32, n - 1);
                assert_eq!(
                    cfg.is_bft_fault_tolerant(0, ""),
                    byzantine_tolerance(n, t) >= 1,
                    "explicit {t}-of-{n}"
                );
                assert_eq!(
                    cfg.is_degenerate_quorum(0, ""),
                    !cfg.is_bft_fault_tolerant(0, ""),
                    "explicit {t}-of-{n}"
                );
            }
        }
    }

    #[test]
    fn test_quorum_degenerate_warning_fires_below_four() {
        let quorum = QuorumConfig::default();

        // n < 4 -> loud, honest warning naming the real t-of-n quorum.
        for (n, t) in [(2, 2), (3, 2)] {
            let warning = quorum
                .degenerate_quorum_warning(n, "")
                .unwrap_or_else(|| panic!("expected warning at n={n}"));
            assert!(warning.contains("NOT"), "warning must be loud: {warning}");
            assert!(
                warning.contains("Byzantine-fault-tolerant"),
                "warning must be honest about BFT: {warning}"
            );
            assert!(
                warning.contains("ZERO"),
                "warning must state zero fault tolerance: {warning}"
            );
            assert!(
                warning.contains(&format!("{t}-of-{n}")),
                "warning must name the real {t}-of-{n} quorum: {warning}"
            );
            assert!(
                warning.contains("4th independent operator"),
                "below 4 the remedy is a 4th operator: {warning}"
            );
        }

        // Even n >= 4 under Crash -> no warning (genuine BFT).
        for n in [4, 6, 8] {
            assert!(
                quorum.degenerate_quorum_warning(n, "").is_none(),
                "no warning expected at n={n}"
            );
        }

        // #1843: odd n >= 5 under Crash is a majority with f = 0 -> warning
        // naming the real t-of-n and the even-n / bft remedy.
        for (n, t) in [(5, 3), (7, 4), (9, 5)] {
            let warning = quorum
                .degenerate_quorum_warning(n, "")
                .unwrap_or_else(|| panic!("expected warning at Crash n={n}"));
            assert!(
                warning.contains(&format!("{t}-of-{n}")),
                "warning must name {t}-of-{n}: {warning}"
            );
            assert!(warning.contains("ZERO"), "{warning}");
            assert!(
                warning.contains("even member count") && warning.contains("bft"),
                "odd-n remedy must be even n or fault_model=bft: {warning}"
            );
            assert!(
                !warning.contains("4th independent operator"),
                "odd n >= 5 already has 4+ operators: {warning}"
            );
        }

        // n = 5 under Bft is 4-of-5 (f = 1) -> no warning.
        let bft = QuorumConfig {
            fault_model: FaultModel::Bft,
            ..QuorumConfig::default()
        };
        assert!(bft.degenerate_quorum_warning(5, "").is_none());
    }

    fn random_peer_id() -> String {
        libp2p::PeerId::random().to_base58()
    }

    fn explicit_with(threshold: u32, members: Vec<String>) -> QuorumConfig {
        QuorumConfig {
            mode: QuorumMode::Explicit,
            fault_model: FaultModel::default(),
            threshold,
            members,
            min_peers: 1,
            max_auto_members: 8,
        }
    }

    fn explicit(threshold: u32, members: usize) -> QuorumConfig {
        explicit_with(threshold, (0..members).map(|_| random_peer_id()).collect())
    }

    /// #1605: the shared f helper (used by `explicit_byzantine_tolerance` and
    /// the `quorumByzantineTolerance` status field).
    #[test]
    fn test_byzantine_tolerance_helper() {
        assert_eq!(byzantine_tolerance(5, 4), 1);
        assert_eq!(byzantine_tolerance(4, 4), 0);
        assert_eq!(byzantine_tolerance(5, 3), 0);
        assert_eq!(byzantine_tolerance(5, 5), 0);
        assert_eq!(byzantine_tolerance(4, 3), 1);
        assert_eq!(byzantine_tolerance(7, 5), 2);
        assert_eq!(byzantine_tolerance(10, 7), 3);
        assert_eq!(byzantine_tolerance(1, 1), 0);
        assert_eq!(byzantine_tolerance(0, 0), 0);
        assert_eq!(byzantine_tolerance(4, 9), 0, "saturates, never underflows");
    }

    #[test]
    fn test_quorum_explicit_tolerance_from_threshold() {
        // (threshold, other members, expected f) with n = members + self.
        for (t, m, f) in [
            (5, 4, 0), // 5-of-5: the w12 qualification fleet (#1546)
            (4, 4, 1), // 4-of-5
            (3, 4, 0), // 3-of-5: quorums need not intersect in an honest node
            (3, 3, 1), // 3-of-4
            (2, 2, 0), // 2-of-3
            (2, 0, 0), // threshold above n: unreachable
            (5, 6, 2), // 5-of-7
        ] {
            assert_eq!(
                explicit(t, m).explicit_byzantine_tolerance(""),
                f,
                "{t}-of-{}",
                m + 1
            );
        }
    }

    #[test]
    fn test_quorum_explicit_degenerate_follows_threshold() {
        // node_count is ignored in explicit mode: the threshold decides.
        let five_of_five = explicit(5, 4);
        let four_of_five = explicit(4, 4);
        for n in 1..=6 {
            assert!(five_of_five.is_degenerate_quorum(n, ""));
            assert!(!five_of_five.is_bft_fault_tolerant(n, ""));
            assert!(!four_of_five.is_degenerate_quorum(n, ""));
            assert!(four_of_five.is_bft_fault_tolerant(n, ""));
            assert!(four_of_five.degenerate_quorum_warning(n, "").is_none());
        }
        let warning = five_of_five.degenerate_quorum_warning(5, "").unwrap();
        assert!(warning.contains("5-of-5"), "{warning}");
        assert!(warning.contains("ZERO"), "{warning}");
    }

    #[test]
    fn test_quorum_explicit_size_matches_gate_filtering() {
        // A 5-node fleet where every node lists the full 5-ID roster (self
        // included) with threshold 5. The gate builds a 5-of-5 quorum set, so
        // f must be 0 -- not the f=1 a raw `members.len() + 1` count gives.
        let roster: Vec<String> = (0..5).map(|_| random_peer_id()).collect();
        let local = roster[0].clone();
        let mut members = roster.clone();
        members.push(roster[2].clone()); // duplicate
        members.push("not-a-peer-id".to_string()); // unparseable
        let quorum = explicit_with(5, members);

        assert_eq!(quorum.explicit_quorum_size(&local), 5);
        assert_eq!(quorum.explicit_byzantine_tolerance(&local), 0);
        assert!(quorum.is_degenerate_quorum(5, &local));
        assert!(!quorum.is_bft_fault_tolerant(5, &local));
        let warning = quorum.degenerate_quorum_warning(5, &local).unwrap();
        assert!(warning.contains("5-of-5"), "{warning}");

        // Same roster at threshold 4 is a real 4-of-5: f=1.
        let four = explicit_with(4, quorum.members.clone());
        assert_eq!(four.explicit_byzantine_tolerance(&local), 1);
        assert!(four.degenerate_quorum_warning(5, &local).is_none());
    }

    #[test]
    fn test_quorum_min_peers() {
        let quorum = QuorumConfig {
            mode: QuorumMode::Recommended,
            fault_model: FaultModel::Crash,
            threshold: 2,
            members: vec![],
            min_peers: 2, // Require at least 2 peers
            max_auto_members: 8,
        };

        // One peer - not enough
        let (can_mine, _, _) = quorum.can_reach_quorum(&["peer1".to_string()]);
        assert!(!can_mine);

        // Two peers - enough (3 nodes, threshold=2 under crash 2f+1).
        let (can_mine, size, thresh) =
            quorum.can_reach_quorum(&["peer1".to_string(), "peer2".to_string()]);
        assert!(can_mine);
        assert_eq!(size, 3);
        assert_eq!(thresh, 2); // crash: 2-of-3 for n=3
    }

    #[test]
    fn test_fault_model_parses_crash_and_bft() {
        // crash
        let q: QuorumConfig =
            toml::from_str("mode = \"recommended\"\nfault_model = \"crash\"\n").unwrap();
        assert_eq!(q.fault_model, FaultModel::Crash);
        assert_eq!(q.effective_threshold(2), 2); // n=3 -> 2-of-3

        // bft
        let q: QuorumConfig =
            toml::from_str("mode = \"recommended\"\nfault_model = \"bft\"\n").unwrap();
        assert_eq!(q.fault_model, FaultModel::Bft);
        assert_eq!(q.effective_threshold(2), 3); // n=3 -> 3-of-3
    }

    #[test]
    fn test_fault_model_defaults_to_crash_when_absent() {
        // Omitting fault_model defaults to crash.
        let q: QuorumConfig = toml::from_str("mode = \"recommended\"\n").unwrap();
        assert_eq!(q.fault_model, FaultModel::Crash);
    }

    #[test]
    fn test_fault_model_invalid_value_errors_clearly() {
        let err =
            toml::from_str::<QuorumConfig>("mode = \"recommended\"\nfault_model = \"paxos\"\n")
                .unwrap_err();
        let msg = err.to_string();
        // serde reports the unknown variant and the allowed set.
        assert!(
            msg.contains("crash") && msg.contains("bft"),
            "error should name valid fault models, got: {msg}"
        );
    }

    #[test]
    fn test_connection_limiting_defaults() {
        let config = NetworkConfig::default();
        assert_eq!(config.max_connections_per_ip, 10);
        assert!(config.connection_whitelist.is_empty());
    }

    #[test]
    fn test_parsed_connection_whitelist() {
        let mut config = NetworkConfig::default();
        config.connection_whitelist = vec![
            "127.0.0.1".to_string(),
            "192.168.1.1".to_string(),
            "::1".to_string(),
            "invalid".to_string(), // Should be skipped
        ];

        let parsed = config.parsed_connection_whitelist();
        assert_eq!(parsed.len(), 3);
        assert!(parsed.contains(&"127.0.0.1".parse().unwrap()));
        assert!(parsed.contains(&"192.168.1.1".parse().unwrap()));
        assert!(parsed.contains(&"::1".parse().unwrap()));
    }

    #[test]
    fn test_connection_whitelist_serialization() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut config = Config::new("test mnemonic".to_string(), Network::Testnet);
        config.network.max_connections_per_ip = 5;
        config.network.connection_whitelist = vec!["10.0.0.1".to_string(), "10.0.0.2".to_string()];
        config.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.network.max_connections_per_ip, 5);
        assert_eq!(loaded.network.connection_whitelist.len(), 2);
    }

    #[test]
    fn action_public_keys_absent_operator_section_yields_no_keys() {
        // No [rpc.operator] at all ⇒ fail-closed empty list (no write surface).
        let rpc = RpcConfig::default();
        assert!(rpc.operator_action_public_keys().is_empty());
    }

    #[test]
    fn action_public_keys_parse_and_filter_whitespace() {
        let toml = "[operator]\n\
             read_token_secret = \"s\"\n\
             action_public_keys = [\"aa\", \"  \", \"\", \" bb \"]\n";
        let rpc: RpcConfig = toml::from_str(toml).unwrap();
        // Whitespace-only and empty entries filtered; survivors trimmed.
        assert_eq!(rpc.operator_action_public_keys(), vec!["aa", "bb"]);
    }

    #[test]
    fn action_public_keys_empty_list_yields_no_keys() {
        // Present [rpc.operator] but an empty/all-whitespace key list still
        // fails closed to "no keys".
        let toml = "[operator]\n\
             read_token_secret = \"s\"\n\
             action_public_keys = [\"  \", \"\"]\n";
        let rpc: RpcConfig = toml::from_str(toml).unwrap();
        assert!(rpc.operator_action_public_keys().is_empty());
    }

    #[test]
    fn action_public_keys_absent_field_defaults_empty() {
        // [rpc.operator] present for the read token, but no action_public_keys
        // field ⇒ empty (serde default) ⇒ no write surface.
        let toml = "[operator]\nread_token_secret = \"s\"\n";
        let rpc: RpcConfig = toml::from_str(toml).unwrap();
        assert!(rpc.operator_action_public_keys().is_empty());
    }
}
