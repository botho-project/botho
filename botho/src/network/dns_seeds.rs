// Copyright (c) 2024 Botho Foundation

//! DNS-based seed node discovery for bootstrap.
//!
//! This module queries DNS TXT records to discover bootstrap peers dynamically.
//! Seeds can be updated without releasing new client versions.
//!
//! ## DNS Record Format
//!
//! TXT records are expected in the format:
//! ```text
//! PEER_ID@ADDRESS:PORT
//! ```
//!
//! Examples:
//! - `12D3KooWBrjT...@98.95.2.200:7100` (IP address)
//! - `12D3KooWBrjT...@eu.seed.botho.io:7100` (hostname)
//!
//! ## Caching
//!
//! Results are cached based on DNS TTL to reduce lookup frequency.
//! If DNS fails (or returns no records), falls back to the hardcoded seeds --
//! unless the fallback was disabled with [`DnsSeedDiscovery::with_fallback`]
//! (`network.fallback_seeds = false`, #1578), in which case the result is
//! empty and the node dials nothing it was not told to dial.

use bth_transaction_types::constants::Network;
use hickory_resolver::Resolver;
use parking_lot::RwLock;
use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};

/// Default DNS seed domain for mainnet
const MAINNET_DNS_SEED: &str = "seeds.botho.io";

/// Default DNS seed domain for testnet
const TESTNET_DNS_SEED: &str = "seeds.testnet.botho.io";

/// Return the default DNS-seed discovery domain for `network`.
///
/// This is the namespace queried for bootstrap peers (`seeds.botho.io` on
/// mainnet, `seeds.testnet.botho.io` on testnet). It is exposed so the node's
/// identity surface (`node_getIdentity`, #500) can advertise which DNS-seed
/// namespace it belongs to, letting a thin client cross-check the node against
/// the expected discovery domain for its network.
pub fn default_seed_domain(network: Network) -> &'static str {
    match network {
        Network::Mainnet => MAINNET_DNS_SEED,
        Network::Testnet => TESTNET_DNS_SEED,
    }
}

/// Minimum cache TTL (prevents hammering DNS)
const MIN_CACHE_TTL: Duration = Duration::from_secs(60);

/// Maximum cache TTL (ensures eventual refresh)
const MAX_CACHE_TTL: Duration = Duration::from_secs(3600);

/// Default TTL when DNS doesn't provide one
const DEFAULT_TTL: Duration = Duration::from_secs(300);

/// Upper bound on a single DNS seed lookup.
///
/// Keeps bootstrap responsive when the resolver awaits an unresponsive server;
/// on timeout the caller falls back to hardcoded seeds through
/// [`DnsSeedError::DnsQuery`]. Tokio cancellation occurs at await points and
/// cannot preempt synchronous CPU work.
///
/// Direct seed discovery and libp2p DNS/mDNS use Hickory 0.26 after the
/// #813 migration. The timeout is still useful for ordinary network stalls.
const DNS_QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Drive a DNS lookup future with a timeout at cooperative await points.
///
/// Production callers pass [`DNS_QUERY_TIMEOUT`]; the duration is a parameter
/// so tests can prove the bound with a tiny timeout instead of sleeping.
/// Maps both a timeout and an inner lookup failure into
/// [`DnsSeedError::DnsQuery`], which callers already handle by falling back to
/// hardcoded seeds.
async fn lookup_with_timeout<F, T, E>(timeout: Duration, fut: F) -> Result<T, DnsSeedError>
where
    F: std::future::Future<Output = Result<T, E>>,
    E: std::fmt::Display,
{
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(e)) => Err(DnsSeedError::DnsQuery(format!("DNS lookup failed: {}", e))),
        Err(_elapsed) => Err(DnsSeedError::DnsQuery(format!(
            "DNS lookup timed out after {:?}",
            timeout
        ))),
    }
}

/// Cached seed entries with expiration
#[derive(Debug, Clone)]
struct CachedSeeds {
    /// Bootstrap peer multiaddrs
    peers: Vec<String>,
    /// When this cache entry expires
    expires_at: Instant,
}

/// Where a [`DnsSeedDiscovery::discover_seeds_with_source`] result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsSeedSource {
    /// Seeds were returned by the DNS TXT query (fresh or cached).
    Dns,
    /// DNS failed or returned no records; the hardcoded public fallback seeds
    /// were returned instead.
    FallbackSeeds,
    /// DNS failed or returned no records and the hardcoded fallback is
    /// disabled, so the result is empty.
    None,
}

/// DNS seed discovery service
pub struct DnsSeedDiscovery {
    /// Cached seeds per network
    cache: Arc<RwLock<Option<CachedSeeds>>>,
    /// Network type
    network: Network,
    /// Custom DNS seed domain (overrides default)
    custom_domain: Option<String>,
    /// Whether to fall back to the hardcoded public seeds when DNS fails or
    /// returns no records (`network.fallback_seeds`, default `true`, #1578).
    fallback: bool,
}

impl DnsSeedDiscovery {
    /// Create a new DNS seed discovery service
    pub fn new(network: Network) -> Self {
        Self {
            cache: Arc::new(RwLock::new(None)),
            network,
            custom_domain: None,
            fallback: true,
        }
    }

    /// Enable or disable the hardcoded-seed fallback used when DNS fails or
    /// returns no records (#1578). Enabled by default.
    pub fn with_fallback(mut self, fallback: bool) -> Self {
        self.fallback = fallback;
        self
    }

    /// Decide what to return when the DNS query produced no usable seeds.
    ///
    /// Pure (no network), so the fallback decision is unit-testable.
    fn on_dns_miss(&self) -> (Vec<String>, DnsSeedSource) {
        if self.fallback {
            (self.hardcoded_seeds(), DnsSeedSource::FallbackSeeds)
        } else {
            (Vec::new(), DnsSeedSource::None)
        }
    }

    /// Create with a custom DNS seed domain
    pub fn with_domain(network: Network, domain: String) -> Self {
        let mut discovery = Self::new(network);
        discovery.custom_domain = Some(domain);
        discovery
    }

    /// Get the DNS seed domain for the current network
    fn seed_domain(&self) -> &str {
        self.custom_domain
            .as_deref()
            .unwrap_or_else(|| default_seed_domain(self.network))
    }

    /// Discover seeds via DNS, with caching and fallback
    ///
    /// Returns bootstrap peer addresses in multiaddr format.
    /// Falls back to hardcoded seeds if DNS fails, unless the fallback is
    /// disabled (see [`Self::with_fallback`]).
    pub async fn discover_seeds(&self) -> Vec<String> {
        self.discover_seeds_with_source().await.0
    }

    /// Like [`Self::discover_seeds`], but also reports where the peers came
    /// from so callers can log it honestly (#1578).
    pub async fn discover_seeds_with_source(&self) -> (Vec<String>, DnsSeedSource) {
        self.discover_with_refresh_time().await.0
    }

    /// Return the current result and the earliest time for its next lookup.
    pub(crate) async fn discover_with_refresh_time(
        &self,
    ) -> ((Vec<String>, DnsSeedSource), Instant) {
        // Check cache first
        {
            let cache = self.cache.read();
            if let Some(cached) = cache.as_ref() {
                if Instant::now() < cached.expires_at {
                    debug!(
                        "Using {} cached DNS seeds (expires in {:?})",
                        cached.peers.len(),
                        cached.expires_at.saturating_duration_since(Instant::now())
                    );
                    return (
                        (cached.peers.clone(), DnsSeedSource::Dns),
                        cached.expires_at,
                    );
                }
            }
        }

        // Cache miss or expired - query DNS
        match self.query_dns_seeds().await {
            Ok((peers, ttl)) if !peers.is_empty() => {
                info!("Discovered {} seeds via DNS (TTL: {:?})", peers.len(), ttl);
                let expires_at = Instant::now() + ttl;
                *self.cache.write() = Some(CachedSeeds {
                    peers: peers.clone(),
                    expires_at,
                });
                return ((peers, DnsSeedSource::Dns), expires_at);
            }
            Ok(_) => {
                if self.fallback {
                    warn!("DNS seed query returned no records, using hardcoded seeds");
                } else {
                    info!("DNS seed query returned no records; hardcoded fallback disabled (fallback_seeds = false), no seeds");
                }
            }
            Err(e) => {
                if self.fallback {
                    warn!("DNS seed discovery failed: {}, using hardcoded seeds", e);
                } else {
                    info!(
                        "DNS seed discovery failed: {}; hardcoded fallback disabled \
                         (fallback_seeds = false), no seeds",
                        e
                    );
                }
            }
        }
        (self.on_dns_miss(), Instant::now() + MIN_CACHE_TTL)
    }

    /// Query DNS TXT records for seeds
    async fn query_dns_seeds(&self) -> Result<(Vec<String>, Duration), DnsSeedError> {
        let domain = self.seed_domain();
        debug!("Querying DNS TXT records for {}", domain);

        // Use the operator's resolver for the seed directory as well as the
        // hostnames it returns, including private and split-DNS deployments.
        let resolver = Resolver::builder_tokio()
            .and_then(|builder| builder.build())
            .map_err(|e| DnsSeedError::DnsQuery(format!("DNS resolver setup failed: {}", e)))?;

        let response = lookup_with_timeout(DNS_QUERY_TIMEOUT, resolver.txt_lookup(domain)).await?;

        Ok(self.parse_dns_response(&response))
    }

    fn parse_dns_response(
        &self,
        response: &hickory_resolver::lookup::Lookup,
    ) -> (Vec<String>, Duration) {
        let mut peers = Vec::new();

        // Calculate TTL from valid_until
        let valid_until = response.valid_until();
        let ttl = if valid_until > Instant::now() {
            valid_until.duration_since(Instant::now())
        } else {
            DEFAULT_TTL
        }
        .max(MIN_CACHE_TTL)
        .min(MAX_CACHE_TTL);

        // Parse TXT records
        for record in response.answers() {
            let hickory_resolver::proto::rr::RData::TXT(txt) = &record.data else {
                continue;
            };
            for txt_data in &txt.txt_data {
                let txt_str = String::from_utf8_lossy(txt_data);
                match self.parse_seed_record(&txt_str) {
                    Ok(multiaddr) => {
                        debug!("Parsed DNS seed: {}", multiaddr);
                        peers.push(multiaddr);
                    }
                    Err(e) => {
                        warn!("Failed to parse DNS seed record '{}': {}", txt_str, e);
                    }
                }
            }
        }

        (peers, ttl)
    }

    /// Parse a seed record in format `PEER_ID@ADDRESS:PORT`
    fn parse_seed_record(&self, record: &str) -> Result<String, DnsSeedError> {
        let record = record.trim();

        // Split on @ to get peer_id and address:port
        let parts: Vec<&str> = record.splitn(2, '@').collect();
        if parts.len() != 2 {
            return Err(DnsSeedError::InvalidFormat(
                "Expected format: PEER_ID@ADDRESS:PORT".to_string(),
            ));
        }

        let peer_id = parts[0].trim();
        let addr_port = parts[1].trim();

        // Validate peer ID (should be base58 encoded)
        if !peer_id.starts_with("12D3Koo") && !peer_id.starts_with("Qm") {
            return Err(DnsSeedError::InvalidFormat(
                "Invalid peer ID format".to_string(),
            ));
        }

        // Split address:port
        let (address, port) = if let Some(idx) = addr_port.rfind(':') {
            let (addr, port_str) = addr_port.split_at(idx);
            let port: u16 = port_str[1..]
                .parse()
                .map_err(|_| DnsSeedError::InvalidFormat("Invalid port number".to_string()))?;
            (addr, port)
        } else {
            return Err(DnsSeedError::InvalidFormat(
                "Expected ADDRESS:PORT format".to_string(),
            ));
        };

        // Build multiaddr based on whether address is IP or hostname
        let multiaddr = if let Ok(ip) = address.parse::<IpAddr>() {
            match ip {
                IpAddr::V4(_) => format!("/ip4/{}/tcp/{}/p2p/{}", address, port, peer_id),
                IpAddr::V6(_) => format!("/ip6/{}/tcp/{}/p2p/{}", address, port, peer_id),
            }
        } else {
            // Assume hostname - use dns4
            format!("/dns4/{}/tcp/{}/p2p/{}", address, port, peer_id)
        };

        Ok(multiaddr)
    }

    /// Get hardcoded fallback seeds.
    ///
    /// Delegates to [`crate::network::seeds`] (the single source of truth) so
    /// the DNS-fallback list and the config-default list never drift apart.
    fn hardcoded_seeds(&self) -> Vec<String> {
        crate::network::seeds::fallback_seeds(self.network)
    }

    /// Invalidate the cache to force a fresh DNS lookup
    pub fn invalidate_cache(&self) {
        let mut cache = self.cache.write();
        *cache = None;
    }

    /// Check if the cache is valid (not expired)
    pub fn is_cache_valid(&self) -> bool {
        let cache = self.cache.read();
        cache
            .as_ref()
            .map(|c| Instant::now() < c.expires_at)
            .unwrap_or(false)
    }
}

/// Errors that can occur during DNS seed discovery
#[derive(Debug, thiserror::Error)]
pub enum DnsSeedError {
    #[error("DNS query failed: {0}")]
    DnsQuery(String),
    #[error("Invalid record format: {0}")]
    InvalidFormat(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bootstrap_refresh_keeps_the_original_cache_deadline() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);
        let expires_at = Instant::now() + Duration::from_secs(90);
        let peers = vec!["/ip4/127.0.0.1/tcp/17100".to_string()];
        *discovery.cache.write() = Some(CachedSeeds {
            peers: peers.clone(),
            expires_at,
        });
        let result = discovery.discover_with_refresh_time().await;
        assert_eq!(result, ((peers, DnsSeedSource::Dns), expires_at));
    }

    #[tokio::test]
    async fn bootstrap_refresh_backs_off_after_an_empty_directory() {
        let discovery = DnsSeedDiscovery::with_domain(Network::Testnet, "absent.invalid".into())
            .with_fallback(false);
        let before = Instant::now();
        let ((peers, source), deadline) = discovery.discover_with_refresh_time().await;
        assert!(peers.is_empty());
        assert_eq!(source, DnsSeedSource::None);
        assert!(deadline >= before + MIN_CACHE_TTL);
        assert!(deadline <= Instant::now() + MIN_CACHE_TTL);
    }

    #[test]
    fn test_hickory_answer_records_preserve_txt_seeds_and_ttl() {
        use hickory_resolver::{
            lookup::Lookup,
            proto::{
                op::Query,
                rr::{rdata::TXT, Name, RData, Record},
            },
        };

        let seed = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@98.95.2.200:7100";
        let name = Name::from_ascii("seeds.testnet.botho.io.").unwrap();
        let response = Lookup::new_with_deadline(
            Query::default(),
            [
                Record::from_rdata(
                    name.clone(),
                    7200,
                    RData::TXT(TXT::new(vec![seed.into(), "invalid".into()])),
                ),
                Record::from_rdata(name, 7200, RData::A("127.0.0.1".parse().unwrap())),
            ],
            Instant::now() + Duration::from_secs(7200),
        );
        let discovery = DnsSeedDiscovery::new(Network::Testnet);
        let (peers, ttl) = discovery.parse_dns_response(&response);
        assert_eq!(peers, vec![discovery.parse_seed_record(seed).unwrap()]);
        assert_eq!(ttl, MAX_CACHE_TTL);
    }

    #[test]
    fn test_parse_seed_record_ipv4() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@98.95.2.200:7100";
        let result = discovery.parse_seed_record(record).unwrap();

        assert_eq!(
            result,
            "/ip4/98.95.2.200/tcp/7100/p2p/12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ"
        );
    }

    #[test]
    fn test_parse_seed_record_ipv6() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@::1:7100";
        let result = discovery.parse_seed_record(record).unwrap();

        assert_eq!(
            result,
            "/ip6/::1/tcp/7100/p2p/12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ"
        );
    }

    #[test]
    fn test_parse_seed_record_hostname() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@eu.seed.botho.io:7100";
        let result = discovery.parse_seed_record(record).unwrap();

        assert_eq!(
            result,
            "/dns4/eu.seed.botho.io/tcp/7100/p2p/12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ"
        );
    }

    #[test]
    fn test_parse_seed_record_with_whitespace() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "  12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ @ 98.95.2.200:7100  ";
        let result = discovery.parse_seed_record(record).unwrap();

        assert!(result.contains("/ip4/98.95.2.200/tcp/7100/p2p/"));
    }

    #[test]
    fn test_parse_seed_record_invalid_no_at() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ:98.95.2.200:7100";
        let result = discovery.parse_seed_record(record);

        assert!(result.is_err());
    }

    #[test]
    fn test_parse_seed_record_invalid_no_port() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@98.95.2.200";
        let result = discovery.parse_seed_record(record);

        assert!(result.is_err());
    }

    #[test]
    fn test_parse_seed_record_invalid_port() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        let record = "12D3KooWBrjTYjNrEwi9MM3AKFenmymyWVXtXbQiSx7eDnDwv9qQ@98.95.2.200:abc";
        let result = discovery.parse_seed_record(record);

        assert!(result.is_err());
    }

    #[test]
    fn test_hardcoded_seeds_mainnet() {
        let discovery = DnsSeedDiscovery::new(Network::Mainnet);
        let seeds = discovery.hardcoded_seeds();

        assert!(!seeds.is_empty());
        assert!(seeds[0].contains("seed.botho.io"));
        assert!(seeds[0].contains("/tcp/7100/"));
    }

    #[test]
    fn test_hardcoded_seeds_testnet() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);
        let seeds = discovery.hardcoded_seeds();

        assert!(!seeds.is_empty());
        assert!(seeds[0].contains("seed.botho.io"));
        assert!(seeds[0].contains("/tcp/17100"));
    }

    #[test]
    fn test_dns_miss_falls_back_to_hardcoded_by_default() {
        // #1578: default behaviour is unchanged -- a failed/empty DNS query
        // yields the hardcoded public seeds.
        let discovery = DnsSeedDiscovery::new(Network::Testnet);
        let (peers, source) = discovery.on_dns_miss();
        assert_eq!(source, DnsSeedSource::FallbackSeeds);
        assert_eq!(
            peers,
            crate::network::seeds::fallback_seeds(Network::Testnet)
        );
        assert!(!peers.is_empty());
    }

    #[test]
    fn test_dns_miss_without_fallback_is_empty() {
        // #1578: with the fallback disabled, a failed or empty DNS query must
        // return nothing rather than the hardcoded live seeds -- including for
        // a private custom domain.
        for discovery in [
            DnsSeedDiscovery::new(Network::Testnet).with_fallback(false),
            DnsSeedDiscovery::new(Network::Mainnet).with_fallback(false),
            DnsSeedDiscovery::with_domain(Network::Testnet, "seeds.private.example".into())
                .with_fallback(false),
        ] {
            let (peers, source) = discovery.on_dns_miss();
            assert_eq!(source, DnsSeedSource::None);
            assert!(peers.is_empty(), "expected no seeds, got {peers:?}");
        }
    }

    #[tokio::test]
    async fn test_cached_seeds_report_dns_source_without_fallback() {
        // A valid cache entry is a DNS result regardless of the fallback flag.
        let discovery = DnsSeedDiscovery::new(Network::Testnet).with_fallback(false);
        {
            let mut cache = discovery.cache.write();
            *cache = Some(CachedSeeds {
                peers: vec!["/ip4/10.0.0.1/tcp/17100".to_string()],
                expires_at: Instant::now() + Duration::from_secs(3600),
            });
        }
        let (peers, source) = discovery.discover_seeds_with_source().await;
        assert_eq!(source, DnsSeedSource::Dns);
        assert_eq!(peers, vec!["/ip4/10.0.0.1/tcp/17100".to_string()]);
    }

    #[test]
    fn test_seed_domain_default() {
        let mainnet = DnsSeedDiscovery::new(Network::Mainnet);
        assert_eq!(mainnet.seed_domain(), MAINNET_DNS_SEED);

        let testnet = DnsSeedDiscovery::new(Network::Testnet);
        assert_eq!(testnet.seed_domain(), TESTNET_DNS_SEED);
    }

    #[test]
    fn test_default_seed_domain_matches_per_network_constants() {
        // #500: the public `default_seed_domain` helper (used by the node
        // identity surface) must agree with the per-network constants and with
        // the instance method's default-domain behaviour, so the advertised
        // DNS-seed namespace matches what discovery actually queries.
        assert_eq!(default_seed_domain(Network::Mainnet), MAINNET_DNS_SEED);
        assert_eq!(default_seed_domain(Network::Testnet), TESTNET_DNS_SEED);

        assert_eq!(
            DnsSeedDiscovery::new(Network::Mainnet).seed_domain(),
            default_seed_domain(Network::Mainnet)
        );
        assert_eq!(
            DnsSeedDiscovery::new(Network::Testnet).seed_domain(),
            default_seed_domain(Network::Testnet)
        );
    }

    #[test]
    fn test_seed_domain_custom() {
        let discovery =
            DnsSeedDiscovery::with_domain(Network::Mainnet, "custom.seeds.example.com".to_string());
        assert_eq!(discovery.seed_domain(), "custom.seeds.example.com");
    }

    #[test]
    fn test_cache_initially_invalid() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);
        assert!(!discovery.is_cache_valid());
    }

    #[test]
    fn test_invalidate_cache() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        // Manually set cache
        {
            let mut cache = discovery.cache.write();
            *cache = Some(CachedSeeds {
                peers: vec!["test".to_string()],
                expires_at: Instant::now() + Duration::from_secs(3600),
            });
        }

        assert!(discovery.is_cache_valid());

        discovery.invalidate_cache();

        assert!(!discovery.is_cache_valid());
    }

    /// A lookup that never resolves must error out at the timeout bound
    /// instead of hanging bootstrap (#659, RUSTSEC-2026-0118/-0119).
    ///
    /// Uses a tiny timeout (the helper is duration-parameterised; production
    /// passes `DNS_QUERY_TIMEOUT`) so the test completes in milliseconds
    /// without tokio's `test-util` feature.
    #[tokio::test]
    async fn test_lookup_with_timeout_bounds_hanging_lookup() {
        let bound = Duration::from_millis(25);
        let start = Instant::now();

        let result: Result<(), DnsSeedError> =
            lookup_with_timeout(bound, std::future::pending::<Result<(), std::io::Error>>()).await;

        match result {
            Err(DnsSeedError::DnsQuery(msg)) => {
                assert!(
                    msg.contains("timed out"),
                    "expected timeout message, got: {msg}"
                );
            }
            other => panic!("expected DnsQuery timeout error, got {other:?}"),
        }

        // The bound fired: a never-resolving lookup returned promptly rather
        // than hanging (generous ceiling to avoid CI-scheduling flakiness).
        assert!(start.elapsed() >= bound);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn test_lookup_with_timeout_passes_through_success() {
        let result =
            lookup_with_timeout(DNS_QUERY_TIMEOUT, async { Ok::<_, std::io::Error>(42u32) }).await;
        assert_eq!(result.unwrap(), 42);
    }

    #[tokio::test]
    async fn test_lookup_with_timeout_maps_inner_error() {
        let result: Result<u32, DnsSeedError> = lookup_with_timeout(DNS_QUERY_TIMEOUT, async {
            Err::<u32, _>(std::io::Error::other("resolver exploded"))
        })
        .await;

        match result {
            Err(DnsSeedError::DnsQuery(msg)) => {
                assert!(msg.contains("resolver exploded"), "got: {msg}");
            }
            other => panic!("expected DnsQuery error, got {other:?}"),
        }
    }

    #[test]
    fn test_cache_expiration() {
        let discovery = DnsSeedDiscovery::new(Network::Testnet);

        // Set expired cache
        {
            let mut cache = discovery.cache.write();
            *cache = Some(CachedSeeds {
                peers: vec!["test".to_string()],
                expires_at: Instant::now() - Duration::from_secs(1),
            });
        }

        assert!(!discovery.is_cache_valid());
    }
}
