//! Configuration for the exchange scanner.

use bth_address_codec::Network;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Output mode for detected deposits.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    /// Print deposits to stdout as JSON lines
    #[default]
    Stdout,
    /// POST deposits to a webhook URL
    Webhook,
    /// Write deposits to a database (placeholder)
    Database,
}

/// Delegated hybrid scan material exported by the standalone wallet.
#[derive(Clone, Serialize, Deserialize)]
pub struct HybridScanConfig {
    pub account_address: String,
    pub kem_seed: String,
}

impl std::fmt::Debug for HybridScanConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HybridScanConfig([redacted])")
    }
}

impl Drop for HybridScanConfig {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.kem_seed);
    }
}

/// Scanner configuration.
#[derive(Clone, Serialize, Deserialize)]
pub struct ScannerConfig {
    /// Canonical chain ID. New scans use mainnet when this is omitted.
    pub network: Option<String>,

    /// View private key (64-character hex string, 32 bytes)
    pub view_private_key: String,

    /// Matching v2 address and dedicated ML-KEM subkey, for hybrid deposits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hybrid: Option<HybridScanConfig>,

    /// Spend public key (64-character hex string, 32 bytes)
    pub spend_public_key: String,

    /// RPC endpoints to connect to (with failover support)
    #[serde(default = "default_rpc_endpoints")]
    pub rpc_endpoints: Vec<String>,

    /// Minimum subaddress index to scan (inclusive)
    #[serde(default)]
    pub subaddress_min: u64,

    /// Maximum subaddress index to scan (inclusive)
    #[serde(default = "default_subaddress_max")]
    pub subaddress_max: u64,

    /// Minimum confirmations before reporting a deposit
    #[serde(default = "default_min_confirmations")]
    pub min_confirmations: u64,

    /// State file for persisting sync progress
    #[serde(default = "default_state_file")]
    pub state_file: PathBuf,

    /// Output mode for detected deposits
    #[serde(default)]
    pub output_mode: OutputMode,

    /// Webhook URL (required if output_mode = webhook)
    pub webhook_url: Option<String>,

    /// Database connection string (required if output_mode = database)
    pub database_url: Option<String>,

    /// Polling interval in seconds
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,

    /// Number of blocks to scan per batch. Values above
    /// [`MAX_GET_OUTPUTS_BLOCKS`] are capped (see
    /// [`Self::effective_batch_size`]).
    #[serde(default = "default_batch_size")]
    pub batch_size: u64,
}

impl std::fmt::Debug for ScannerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScannerConfig")
            .field("subaddress_min", &self.subaddress_min)
            .field("subaddress_max", &self.subaddress_max)
            .finish_non_exhaustive()
    }
}

fn default_rpc_endpoints() -> Vec<String> {
    vec!["http://localhost:7101".to_string()]
}

fn default_subaddress_max() -> u64 {
    bth_account_keys::DEFAULT_CUSTOMER_SUBADDRESS_MAX
}

fn default_min_confirmations() -> u64 {
    10
}

fn default_state_file() -> PathBuf {
    PathBuf::from("scanner_state.json")
}

fn default_poll_interval() -> u64 {
    5
}

/// The node's per-call `chain_getOutputs` block cap (#1656,
/// `botho::rpc::MAX_GET_OUTPUTS_BLOCKS`). The node clamps a longer request to
/// this many blocks, so a batch must never exceed it: the scanner advances its
/// checkpoint to the batch's requested end, and a clamped batch would skip
/// the unserved blocks' deposits.
pub const MAX_GET_OUTPUTS_BLOCKS: u64 = 1000;

fn default_batch_size() -> u64 {
    100
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            network: None,
            view_private_key: String::new(),
            hybrid: None,
            spend_public_key: String::new(),
            rpc_endpoints: default_rpc_endpoints(),
            subaddress_min: 0,
            subaddress_max: default_subaddress_max(),
            min_confirmations: default_min_confirmations(),
            state_file: default_state_file(),
            output_mode: OutputMode::default(),
            webhook_url: None,
            database_url: None,
            poll_interval_secs: default_poll_interval(),
            batch_size: default_batch_size(),
        }
    }
}

impl ScannerConfig {
    /// The chain selected by the operator, independent of RPC responses.
    pub fn expected_network(&self) -> anyhow::Result<Network> {
        let configured = self
            .network
            .as_deref()
            .map(|id| {
                Network::from_chain_id(id)
                    .ok_or_else(|| anyhow::anyhow!("Unknown scanner network {id}"))
            })
            .transpose()?;
        let address_network = self
            .hybrid
            .as_ref()
            .map(|keys| {
                bth_address_codec::decode_address(&keys.account_address).map(|(_, network)| network)
            })
            .transpose()?;
        if let (Some(selected), Some(encoded)) = (configured, address_network) {
            anyhow::ensure!(
                selected == encoded,
                "Configured network differs from scanner account address"
            );
        }
        Ok(configured.or(address_network).unwrap_or(Network::Mainnet))
    }

    /// Keep each receipt stream's progress even when both use the same
    /// configuration.
    pub fn checkpoint_path(&self, payouts_only: bool) -> PathBuf {
        if payouts_only {
            self.state_file.with_added_extension("lottery-v2")
        } else {
            self.state_file.clone()
        }
    }

    /// The batch size actually requested per `chain_getOutputs` call:
    /// `batch_size` bounded to `1..=MAX_GET_OUTPUTS_BLOCKS` (#1656).
    pub fn effective_batch_size(&self) -> u64 {
        self.batch_size.clamp(1, MAX_GET_OUTPUTS_BLOCKS)
    }

    /// Load configuration from a TOML file.
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        let content = zeroize::Zeroizing::new(std::fs::read_to_string(path)?);
        // TOML errors include source snippets, which may contain scan credentials.
        let config: ScannerConfig = toml::from_str(&content).map_err(|e: toml::de::Error| {
            let offset = e.span().map(|s| s.start).unwrap_or(0);
            let line = 1 + content.as_bytes()[..offset.min(content.len())]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
            anyhow::anyhow!("Invalid scanner configuration near line {line}")
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Validate the configuration.
    pub fn validate(&self) -> anyhow::Result<()> {
        self.expected_network()?;
        // Check view private key format
        if self.view_private_key.len() != 64 {
            anyhow::bail!(
                "view_private_key must be 64 hex characters (32 bytes), got {}",
                self.view_private_key.len()
            );
        }
        hex::decode(&self.view_private_key)
            .map_err(|e| anyhow::anyhow!("view_private_key is not valid hex: {}", e))?;

        // Check spend public key format
        if self.spend_public_key.len() != 64 {
            anyhow::bail!(
                "spend_public_key must be 64 hex characters (32 bytes), got {}",
                self.spend_public_key.len()
            );
        }
        hex::decode(&self.spend_public_key)
            .map_err(|e| anyhow::anyhow!("spend_public_key is not valid hex: {}", e))?;

        // Check subaddress range
        if self.subaddress_max < self.subaddress_min {
            anyhow::bail!("subaddress_max must be >= subaddress_min");
        }

        // Warn about large ranges
        let range_size = (self.subaddress_max - self.subaddress_min)
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("subaddress range is too large"))?;
        if range_size > 1_000_000 {
            tracing::warn!(
                "Large subaddress range ({} addresses) may use significant memory",
                range_size
            );
        }

        // Check RPC endpoints
        if self.rpc_endpoints.is_empty() {
            anyhow::bail!("At least one RPC endpoint must be specified");
        }

        // Check output mode requirements
        match self.output_mode {
            OutputMode::Webhook => {
                if self.webhook_url.is_none() {
                    anyhow::bail!("webhook_url is required when output_mode = webhook");
                }
            }
            OutputMode::Database => {
                if self.database_url.is_none() {
                    anyhow::bail!("database_url is required when output_mode = database");
                }
            }
            OutputMode::Stdout => {}
        }

        Ok(())
    }

    /// Get the subaddress range size.
    pub fn subaddress_count(&self) -> u64 {
        self.subaddress_max - self.subaddress_min + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_size_is_capped_at_the_node_range_limit() {
        let mut config = ScannerConfig::default();
        assert_eq!(config.effective_batch_size(), 100);
        config.batch_size = 5_000;
        assert_eq!(config.effective_batch_size(), MAX_GET_OUTPUTS_BLOCKS);
        config.batch_size = 0;
        assert_eq!(config.effective_batch_size(), 1);
    }

    #[test]
    fn test_default_config() {
        let config = ScannerConfig::default();
        assert_eq!(config.subaddress_min, 0);
        assert_eq!(config.subaddress_max, 10_000);
        assert_eq!(config.min_confirmations, 10);
        assert_eq!(config.output_mode, OutputMode::Stdout);
    }

    #[test]
    fn test_validate_missing_view_key() {
        let config = ScannerConfig {
            view_private_key: "abc".to_string(),
            spend_public_key: "0".repeat(64),
            ..Default::default()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_invalid_range() {
        let config = ScannerConfig {
            view_private_key: "0".repeat(64),
            spend_public_key: "0".repeat(64),
            subaddress_min: 100,
            subaddress_max: 50,
            ..Default::default()
        };
        assert!(config.validate().is_err());
    }
}
