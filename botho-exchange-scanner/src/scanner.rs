//! Exchange scanner with precomputed subaddress lookup.
//!
//! This module provides efficient output scanning by precomputing all
//! subaddress spend public keys at initialization time, enabling O(1) ownership
//! detection.

use std::collections::HashMap;

use bth_account_keys::ViewAccountKey;
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_crypto_pq::{MlKem768Ciphertext, MlKem768KeyPair};
use bth_crypto_ring_signature::onetime_keys::{
    recover_public_subaddress_spend_key, recover_public_subaddress_spend_key_hybrid,
};
use bth_transaction_clsag::lottery_v2::OutputDerivation;

use crate::{config::ScannerConfig, deposit::DetectedDeposit};

/// Account material for deriving deposit addresses and recognizing their
/// outputs.
pub struct ScannerKeys {
    account: ViewAccountKey,
    network: Option<bth_address_codec::Network>,
    kem: Option<MlKem768KeyPair>,
}

impl ScannerKeys {
    pub fn from_config(config: &ScannerConfig) -> anyhow::Result<Self> {
        let mut view_private_bytes = zeroize::Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(&config.view_private_key, view_private_bytes.as_mut_slice())
            .map_err(|_| anyhow::anyhow!("view_private_key must encode 32 bytes"))?;
        let view_private_key = RistrettoPrivate::try_from(&view_private_bytes[..])
            .map_err(|e| anyhow::anyhow!("Invalid view private key: {:?}", e))?;

        // Parse spend public key
        let spend_public_bytes: [u8; 32] = hex::decode(&config.spend_public_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("spend_public_key must be 32 bytes"))?;

        let spend_public_key = RistrettoPublic::try_from(&spend_public_bytes[..])
            .map_err(|e| anyhow::anyhow!("Invalid spend public key: {:?}", e))?;

        let account = ViewAccountKey::new(view_private_key, spend_public_key);
        let Some(hybrid) = &config.hybrid else {
            return Ok(Self {
                account,
                network: None,
                kem: None,
            });
        };
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(&hybrid.kem_seed, seed.as_mut_slice())
            .map_err(|_| anyhow::anyhow!("hybrid.kem_seed must encode 32 bytes"))?;
        let kem = MlKem768KeyPair::from_seed(&seed);
        let (address, network) = bth_address_codec::decode_address(&hybrid.account_address)?;
        anyhow::ensure!(
            address.kem_public_key() == kem.public_key().as_bytes(),
            "ML-KEM key differs from account_address"
        );
        let account = account.with_pq_public_keys(
            address.kem_public_key().to_vec(),
            address.dsa_public_key().to_vec(),
        );
        anyhow::ensure!(
            account.default_subaddress() == address,
            "classical scan keys differ from account_address"
        );
        Ok(Self {
            account,
            network: Some(network),
            kem: Some(kem),
        })
    }

    pub fn address(&self, index: u64) -> anyhow::Result<crate::subaddress::DerivedSubaddress> {
        let mut derived =
            crate::subaddress::DerivedSubaddress::new(index, self.account.subaddress(index));
        if let Some(network) = self.network {
            derived.address_string = bth_address_codec::encode_address(&derived.address, network)?;
        }
        Ok(derived)
    }
}

/// Exchange scanner with precomputed subaddress lookup table.
///
/// The scanner precomputes spend public keys for all subaddresses in the
/// configured range, enabling O(1) ownership detection for each output.
pub struct ExchangeScanner {
    /// View account key for the exchange
    view_account_key: ViewAccountKey,

    /// Precomputed subaddress spend public keys for fast lookup
    /// Key: spend_public_key bytes, Value: subaddress index
    spend_key_lookup: HashMap<[u8; 32], u64>,

    /// Minimum subaddress index being scanned
    subaddress_min: u64,

    /// Maximum subaddress index being scanned
    subaddress_max: u64,

    /// Optional ML-KEM-768 secret keypair (issue #970). Required to detect
    /// *hybrid* outputs, whose one-time key folds in an ML-KEM shared secret
    /// recoverable only by decapsulation. A view-only scanner (no keypair)
    /// cannot see hybrid deposits and warns rather than silently missing them.
    kem_keypair: Option<MlKem768KeyPair>,
    network: Option<bth_address_codec::Network>,
}

impl ExchangeScanner {
    /// Create a new scanner from configuration.
    ///
    /// This will precompute all subaddress spend keys, which may take a moment
    /// for large ranges.
    pub fn from_config(config: &ScannerConfig) -> anyhow::Result<Self> {
        Self::from_keys(
            ScannerKeys::from_config(config)?,
            config.subaddress_min,
            config.subaddress_max,
        )
    }

    /// Create a classical view-only scanner over the given range.
    pub fn new(
        view_private_key: RistrettoPrivate,
        spend_public_key: RistrettoPublic,
        min_index: u64,
        max_index: u64,
    ) -> anyhow::Result<Self> {
        let keys = ScannerKeys {
            account: ViewAccountKey::new(view_private_key, spend_public_key),
            network: None,
            kem: None,
        };
        Self::from_keys(keys, min_index, max_index)
    }

    fn from_keys(keys: ScannerKeys, min_index: u64, max_index: u64) -> anyhow::Result<Self> {
        let range_size = max_index
            .checked_sub(min_index)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| anyhow::anyhow!("invalid subaddress range"))?;
        let view_account_key = keys.account;
        // Precompute all subaddress spend keys for O(1) lookup
        let mut spend_key_lookup = HashMap::with_capacity(range_size as usize);

        let start = std::time::Instant::now();
        for index in min_index..=max_index {
            let spend_bytes = view_account_key.subaddress_spend_public(index).to_bytes();
            spend_key_lookup.insert(spend_bytes, index);

            // Log progress for large ranges
            if range_size > 10_000 && (index - min_index + 1).is_multiple_of(10_000) {
                tracing::debug!(
                    "Precomputed {}/{} subaddress keys",
                    index - min_index + 1,
                    range_size
                );
            }
        }
        let elapsed = start.elapsed();

        tracing::info!(
            "Precomputed {} subaddress keys in {:?} ({:.2} keys/ms)",
            range_size,
            elapsed,
            range_size as f64 / elapsed.as_millis().max(1) as f64
        );

        Ok(Self {
            view_account_key,
            spend_key_lookup,
            subaddress_min: min_index,
            subaddress_max: max_index,
            kem_keypair: keys.kem,
            network: keys.network,
        })
    }

    /// Attach an ML-KEM-768 secret keypair so the scanner can detect hybrid
    /// outputs (issue #970). Without it, hybrid outputs are warned about rather
    /// than silently missed.
    pub fn with_kem_keypair(mut self, kem_keypair: MlKem768KeyPair) -> Self {
        self.kem_keypair = Some(kem_keypair);
        self
    }

    pub fn network(&self) -> Option<bth_address_codec::Network> {
        self.network
    }

    pub(crate) fn can_scan_hybrid(&self) -> bool {
        self.kem_keypair.is_some()
    }

    /// Get the view account key.
    pub fn view_account_key(&self) -> &ViewAccountKey {
        &self.view_account_key
    }

    /// Get the subaddress range being scanned.
    pub fn subaddress_range(&self) -> (u64, u64) {
        (self.subaddress_min, self.subaddress_max)
    }

    /// Get the number of subaddresses being scanned.
    pub fn subaddress_count(&self) -> u64 {
        self.subaddress_max - self.subaddress_min + 1
    }

    /// Check if an output belongs to any of our subaddresses.
    ///
    /// Returns `Some(subaddress_index)` if owned, `None` otherwise.
    ///
    /// This uses the precomputed lookup table for O(1) detection.
    pub fn check_ownership(&self, target_key: &[u8; 32], public_key: &[u8; 32]) -> Option<u64> {
        // Parse keys
        let public_key_point = RistrettoPublic::try_from(&public_key[..]).ok()?;
        let target_key_point = RistrettoPublic::try_from(&target_key[..]).ok()?;

        // Recover the spend public key that would correspond to this output
        let recovered_spend_key = recover_public_subaddress_spend_key(
            self.view_account_key.view_private_key(),
            &target_key_point,
            &public_key_point,
        );

        // Look up in precomputed table
        let recovered_bytes = recovered_spend_key.to_bytes();
        self.spend_key_lookup.get(&recovered_bytes).copied()
    }

    /// Check ownership of a *hybrid* output (issue #970): decapsulate the
    /// ML-KEM ciphertext with the scanner's KEM secret, fold the shared secret
    /// into the stealth spend-key recovery, and look up the result in the same
    /// precomputed subaddress table. Returns `None` if the scanner has no KEM
    /// secret or the ciphertext is malformed / not addressed to us.
    fn check_ownership_hybrid(
        &self,
        target_key: &[u8; 32],
        public_key: &[u8; 32],
        kem_ciphertext: &[u8],
        output_index: u32,
    ) -> Option<u64> {
        let kem_keypair = self.kem_keypair.as_ref()?;
        let ciphertext = MlKem768Ciphertext::from_bytes(kem_ciphertext).ok()?;
        let kem_secret = kem_keypair.decapsulate(&ciphertext).ok()?;

        let public_key_point = RistrettoPublic::try_from(&public_key[..]).ok()?;
        let target_key_point = RistrettoPublic::try_from(&target_key[..]).ok()?;

        let recovered_spend_key = recover_public_subaddress_spend_key_hybrid(
            self.view_account_key.view_private_key(),
            &target_key_point,
            &public_key_point,
            kem_secret.as_bytes(),
            output_index,
        );
        self.spend_key_lookup
            .get(&recovered_spend_key.to_bytes())
            .copied()
    }

    /// Scan a batch of outputs and return detected deposits.
    ///
    /// # Arguments
    /// * `outputs` - List of outputs to scan
    /// * `chain_height` - Current chain height (for calculating confirmations)
    pub fn scan_outputs(&self, outputs: &[RpcOutput], chain_height: u64) -> Vec<DetectedDeposit> {
        let mut deposits = Vec::new();

        for output in outputs {
            // Parse target_key
            let target_key = match parse_key_32(&output.target_key) {
                Some(k) => k,
                None => continue,
            };

            // Parse public_key
            let public_key = match parse_key_32(&output.public_key) {
                Some(k) => k,
                None => continue,
            };

            // Unified hybrid scan path (issue #970): a hybrid output (KEM
            // ciphertext present) is detected by ML-KEM decapsulation; a
            // classical output uses the pure view-key check. A hybrid output
            // seen without a configured KEM secret is warned about, never
            // silently missed.
            let (scan_target, scan_index) = match &output.derivation {
                OutputDerivation::LotteryV2 { context } => {
                    match bth_transaction_clsag::lottery_v2::base_target(&target_key, context) {
                        Ok(base) => (base, context.base_index),
                        Err(_) => continue,
                    }
                }
                OutputDerivation::Direct { index } => (target_key, *index),
            };
            let ownership = match output
                .kem_ciphertext
                .as_ref()
                .and_then(|s| hex::decode(s).ok())
            {
                Some(ct) => {
                    if self.kem_keypair.is_none() {
                        tracing::warn!(
                            tx_hash = %output.tx_hash,
                            output_index = output.output_index,
                            "hybrid (ML-KEM) output seen but scanner has no ML-KEM \
                             secret configured; cannot detect it — configure the \
                             KEM secret to scan hybrid deposits"
                        );
                    }
                    self.check_ownership_hybrid(&scan_target, &public_key, &ct, scan_index)
                }
                None => self.check_ownership(&scan_target, &public_key),
            };

            // Check ownership
            if let Some(subaddress_index) = ownership {
                let tx_hash = match parse_key_32(&output.tx_hash) {
                    Some(h) => h,
                    None => continue,
                };

                let confirmations = chain_height.saturating_sub(output.block_height) + 1;

                let mut deposit = DetectedDeposit::new(
                    tx_hash,
                    output.output_index,
                    subaddress_index,
                    output.amount,
                    output.block_height,
                    confirmations,
                    target_key,
                    public_key,
                );
                deposit.lottery_payout =
                    matches!(output.derivation, OutputDerivation::LotteryV2 { .. });
                deposits.push(deposit);
            }
        }

        deposits
    }

    /// Expand the subaddress range (adds new entries to lookup table).
    ///
    /// This is useful if you need to add more customer subaddresses without
    /// restarting the scanner.
    pub fn expand_range(&mut self, new_max: u64) {
        if new_max <= self.subaddress_max {
            return;
        }

        let new_count = new_max - self.subaddress_max;
        tracing::info!(
            "Expanding subaddress range: {} -> {} (+{} addresses)",
            self.subaddress_max,
            new_max,
            new_count
        );

        let start = std::time::Instant::now();
        for index in (self.subaddress_max + 1)..=new_max {
            let subaddress = self.view_account_key.subaddress(index);
            let spend_bytes = subaddress.spend_public_key().to_bytes();
            self.spend_key_lookup.insert(spend_bytes, index);
        }
        let elapsed = start.elapsed();

        tracing::info!("Added {} subaddress keys in {:?}", new_count, elapsed);

        self.subaddress_max = new_max;
    }

    /// Get the public address for a specific subaddress index.
    ///
    /// Returns `None` if the index is outside the configured range.
    pub fn get_subaddress(&self, index: u64) -> Option<bth_account_keys::PublicAddress> {
        if index < self.subaddress_min || index > self.subaddress_max {
            return None;
        }
        Some(self.view_account_key.subaddress(index))
    }
}

/// Output data from RPC response.
#[derive(Debug, Clone)]
pub struct RpcOutput {
    /// Transaction hash (hex)
    pub tx_hash: String,
    /// Output index within transaction
    pub output_index: u32,
    /// One-time target key (hex)
    pub target_key: String,
    /// Ephemeral public key (hex)
    pub public_key: String,
    /// Amount in picocredits
    pub amount: u64,
    /// Block height containing this output
    pub block_height: u64,
    /// Hex-encoded unified ML-KEM-768 ciphertext (1088 bytes) for a hybrid
    /// output, else `None` (classical). Emitted by the node as `kemCiphertext`
    /// (issue #970); required to detect hybrid deposits.
    pub kem_ciphertext: Option<String>,
    /// Ownership derivation, separate from the outpoint reported to the
    /// exchange.
    pub derivation: OutputDerivation,
}

/// Parse a 32-byte key from hex string.
fn parse_key_32(hex_str: &str) -> Option<[u8; 32]> {
    let bytes = hex::decode(hex_str).ok()?;
    if bytes.len() >= 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes[..32]);
        Some(key)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_crypto_keys::RistrettoPrivate;
    use bth_util_from_random::FromRandom;
    use rand_core::SeedableRng;

    fn create_test_scanner() -> ExchangeScanner {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let view_private = RistrettoPrivate::from_random(&mut rng);
        let spend_private = RistrettoPrivate::from_random(&mut rng);
        let spend_public = RistrettoPublic::from(&spend_private);

        ExchangeScanner::new(view_private, spend_public, 0, 100).unwrap()
    }

    #[test]
    fn test_scanner_creation() {
        let scanner = create_test_scanner();
        assert_eq!(scanner.subaddress_count(), 101);
        assert_eq!(scanner.subaddress_range(), (0, 100));
    }

    #[test]
    fn test_expand_range() {
        let mut scanner = create_test_scanner();
        assert_eq!(scanner.subaddress_count(), 101);

        scanner.expand_range(200);
        assert_eq!(scanner.subaddress_count(), 201);
        assert_eq!(scanner.subaddress_range(), (0, 200));
    }

    #[test]
    fn test_get_subaddress() {
        let scanner = create_test_scanner();

        assert!(scanner.get_subaddress(0).is_some());
        assert!(scanner.get_subaddress(100).is_some());
        assert!(scanner.get_subaddress(101).is_none());
    }

    #[test]
    fn configured_keys_match_wallet_subaddresses_and_network() {
        use bth_account_keys::AccountKey;
        use bth_address_codec::{encode_address, Network};
        use bth_crypto_pq::{derive_pq_keys_from_seed, derive_scan_kem_seed};
        let mut rng = rand::rngs::StdRng::seed_from_u64(971);
        let account = AccountKey::random(&mut rng);
        let seed = [1; bth_crypto_pq::BIP39_SEED_SIZE];
        let material = derive_pq_keys_from_seed(&seed);
        let account = account.with_pq_public_keys(
            material.kem_public_key_bytes().to_vec(),
            material.sig_public_key_bytes().to_vec(),
        );
        for network in [Network::Testnet, Network::Mainnet] {
            let mut config = ScannerConfig {
                view_private_key: hex::encode(account.view_private_key().to_bytes()),
                spend_public_key: hex::encode(
                    RistrettoPublic::from(account.spend_private_key()).to_bytes(),
                ),
                hybrid: Some(crate::config::HybridScanConfig {
                    account_address: encode_address(&account.default_subaddress(), network)
                        .unwrap(),
                    kem_seed: hex::encode(derive_scan_kem_seed(&seed).as_slice()),
                }),
                ..Default::default()
            };
            assert_eq!(config.expected_network().unwrap(), network);
            let other = if network == Network::Mainnet {
                Network::Testnet
            } else {
                Network::Mainnet
            };
            config.network = Some(other.chain_id().to_owned());
            assert!(config.validate().is_err());
            config.network = Some(network.chain_id().to_owned());
            config.validate().unwrap();
            let keys = ScannerKeys::from_config(&config).unwrap();
            for i in [0, 3] {
                assert_eq!(
                    keys.address(i).unwrap().address_string,
                    encode_address(&account.subaddress(i), network).unwrap()
                );
            }
            config.hybrid.as_mut().unwrap().kem_seed = "00".repeat(32);
            assert!(ScannerKeys::from_config(&config).is_err());
        }
    }

    /// A hybrid (ML-KEM) deposit is detected only when the scanner holds the
    /// matching ML-KEM secret; a view-only scanner (no secret) does not detect
    /// it (issue #970). This proves the exchange scanner does not silently miss
    /// hybrid funds when the secret is configured.
    #[test]
    fn detects_hybrid_output_with_kem_secret() {
        use bth_account_keys::AccountKey;
        use bth_transaction_clsag::TxOutput;

        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let account = AccountKey::random(&mut rng);
        let kem = MlKem768KeyPair::from_seed(&[0x21u8; 32]);

        let view_private = *account.view_private_key();
        let spend_public = RistrettoPublic::from(account.spend_private_key());

        let idx = 2u64;
        let output_index = 0u32;
        // Send path: a hybrid output paying subaddress `idx` of the account.
        let recipient = account.subaddress(idx);
        let out = TxOutput::new_hybrid(
            1_000_000,
            &recipient,
            kem.public_key(),
            output_index,
            None,
            Default::default(),
        );
        let rpc = RpcOutput {
            tx_hash: hex::encode([1u8; 32]),
            output_index,
            target_key: hex::encode(out.target_key),
            public_key: hex::encode(out.public_key),
            amount: 1_000_000,
            block_height: 10,
            derivation: OutputDerivation::Direct {
                index: output_index,
            },
            kem_ciphertext: out.kem_ciphertext.as_ref().map(hex::encode),
        };

        // View-only scanner (no KEM secret) cannot see the hybrid deposit.
        let view_only = ExchangeScanner::new(view_private, spend_public, 0, 5).unwrap();
        assert!(
            view_only
                .scan_outputs(std::slice::from_ref(&rpc), 12)
                .is_empty(),
            "hybrid output must be invisible without the ML-KEM secret",
        );

        // With the KEM secret the deposit is detected at the right subaddress.
        let scanner = ExchangeScanner::new(view_private, spend_public, 0, 5)
            .unwrap()
            .with_kem_keypair(kem);
        let deposits = scanner.scan_outputs(&[rpc], 12);
        assert_eq!(deposits.len(), 1, "scanner must detect the hybrid deposit");
        assert_eq!(deposits[0].subaddress_index, idx);
    }
}
