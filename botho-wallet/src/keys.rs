//! Key Management
//!
//! Handles BIP39 mnemonic generation and SLIP-0010 key derivation
//! for Botho wallet keys.
//!
//! When the `pq` feature is enabled, this module also provides quantum-safe
//! keys derived from the same mnemonic, using ML-KEM-768 and ML-DSA-65.
//!
//! Security: Mnemonic phrases are stored in `Zeroizing<String>` wrappers that
//! automatically overwrite memory with zeros when dropped, preventing sensitive
//! recovery phrases from persisting in memory. Additionally, memory pages
//! containing mnemonics are locked using mlock()/VirtualLock() to prevent
//! swapping to disk.

use anyhow::{anyhow, Result};
use bip39::{Language, Mnemonic};
use bth_account_keys::{AccountKey, PublicAddress};
#[cfg(not(feature = "pq"))]
use bth_core::slip10::Slip10KeyGenerator;
use bth_crypto_keys::RistrettoSignature;
use zeroize::Zeroizing;

use crate::secmem::{lock_string, LockedRegion};

#[cfg(feature = "pq")]
use bth_account_keys::QuantumSafeAccountKey;

/// Known test mnemonics that must not be used in production
const TEST_MNEMONIC_PREFIXES: &[&str] = &[
    "abandon abandon abandon", // BIP39 test vector prefix
    "zoo zoo zoo",             // Common test pattern
];

/// Wallet keys derived from a BIP39 mnemonic.
///
/// Security: The mnemonic phrase is stored in a `Zeroizing<String>` wrapper
/// that automatically overwrites the memory with zeros when dropped,
/// preventing the sensitive recovery phrase from persisting in memory.
/// Additionally, the memory is locked using mlock()/VirtualLock() to prevent
/// the mnemonic from being swapped to disk.
pub struct WalletKeys {
    /// Memory lock for the mnemonic phrase. Must be dropped before
    /// mnemonic_phrase to ensure munlock is called while memory is still
    /// valid. Note: Fields are dropped in declaration order.
    _mnemonic_lock: Option<LockedRegion>,

    /// Mnemonic phrase wrapped in Zeroizing for secure memory cleanup on drop.
    mnemonic_phrase: Zeroizing<String>,

    #[cfg(not(feature = "pq"))]
    account_key: AccountKey,
    #[cfg(feature = "pq")]
    pq_account: QuantumSafeAccountKey,
    #[cfg(feature = "pq")]
    legacy_pq_classical: AccountKey,
}

impl Clone for WalletKeys {
    fn clone(&self) -> Self {
        let mnemonic_phrase = self.mnemonic_phrase.clone();
        // Create a new lock for the cloned mnemonic's memory
        // SAFETY: The mnemonic_phrase we just cloned is valid for the lifetime of Self
        let lock = unsafe { lock_string(&mnemonic_phrase) };
        Self {
            _mnemonic_lock: Some(lock),
            mnemonic_phrase,
            #[cfg(not(feature = "pq"))]
            account_key: self.account_key.clone(),
            #[cfg(feature = "pq")]
            pq_account: self.pq_account.clone(),
            #[cfg(feature = "pq")]
            legacy_pq_classical: self.legacy_pq_classical.clone(),
        }
    }
}

impl WalletKeys {
    /// Generate a new wallet with a random mnemonic
    pub fn generate() -> Result<Self> {
        // Generate 256 bits of entropy for a 24-word mnemonic
        let mnemonic = Mnemonic::new(bip39::MnemonicType::Words24, Language::English);
        Self::from_mnemonic_internal(mnemonic)
    }

    /// Restore a wallet from a mnemonic phrase
    pub fn from_mnemonic(phrase: &str) -> Result<Self> {
        Self::from_mnemonic_internal(parse_recovery_mnemonic(phrase)?)
    }

    /// Internal constructor from validated mnemonic
    fn from_mnemonic_internal(mnemonic: Mnemonic) -> Result<Self> {
        // Wrap in Zeroizing immediately to ensure secure cleanup
        let phrase = Zeroizing::new(mnemonic.phrase().to_string());

        // Lock the mnemonic memory to prevent swapping to disk
        // SAFETY: The phrase we just created is valid for the lifetime of Self
        let lock = unsafe { lock_string(&phrase) };

        Ok(Self {
            _mnemonic_lock: Some(lock),
            #[cfg(feature = "pq")]
            legacy_pq_classical: QuantumSafeAccountKey::legacy_classical_from_mnemonic(&phrase),
            #[cfg(feature = "pq")]
            pq_account: QuantumSafeAccountKey::from_bip39(mnemonic, ""),
            #[cfg(not(feature = "pq"))]
            account_key: AccountKey::from(mnemonic.derive_slip10_key(0)),
            mnemonic_phrase: phrase,
        })
    }

    /// Get the mnemonic phrase as a string
    pub fn mnemonic_phrase(&self) -> &str {
        &self.mnemonic_phrase
    }

    /// Get the mnemonic words as a vector
    pub fn mnemonic_words(&self) -> Vec<&str> {
        self.mnemonic_phrase.split_whitespace().collect()
    }

    /// Get the public address for receiving funds
    pub fn public_address(&self) -> PublicAddress {
        self.account_key().default_subaddress()
    }

    /// Get the account key (for transaction signing)
    pub fn account_key(&self) -> &AccountKey {
        #[cfg(not(feature = "pq"))]
        {
            &self.account_key
        }
        #[cfg(feature = "pq")]
        {
            self.pq_account.classical()
        }
    }

    #[cfg(feature = "pq")]
    pub(crate) fn legacy_pq_classical(&self) -> &AccountKey {
        &self.legacy_pq_classical
    }

    #[cfg(feature = "pq")]
    pub(crate) fn kem_keypair(&self) -> &bth_crypto_pq::MlKem768KeyPair {
        self.pq_account.pq_kem_keypair()
    }

    /// Get the view public key bytes
    pub fn view_public_key_bytes(&self) -> [u8; 32] {
        self.public_address().view_public_key().to_bytes()
    }

    /// Get the spend public key bytes
    pub fn spend_public_key_bytes(&self) -> [u8; 32] {
        self.public_address().spend_public_key().to_bytes()
    }

    /// Format the address as a short human-readable abbreviation (`cad:` form).
    ///
    /// This is a display abbreviation only — use
    /// [`Self::public_address_string`] for the full, shareable
    /// `botho://2/…` address string.
    pub fn address_string(&self) -> String {
        let addr = self.public_address();
        format!(
            "cad:{}:{}",
            hex::encode(&addr.view_public_key().to_bytes()[..16]),
            hex::encode(&addr.spend_public_key().to_bytes()[..16])
        )
    }

    /// Format the full, shareable v2 address string
    /// (`botho://2/…` / `tbotho://2/…`) via the shared [`bth_address_codec`]
    /// (ADR 0008 D5), so the wallet cannot drift from the node/wasm/mobile
    /// encoders. Fails if the derived address does not carry post-quantum keys.
    pub fn public_address_string(&self, network: bth_address_codec::Network) -> Result<String> {
        bth_address_codec::encode_address(&self.public_address(), network)
            .map_err(|e| anyhow!("failed to encode address: {e}"))
    }

    /// Sign a message with the spend private key
    pub fn sign(&self, context: &[u8], message: &[u8]) -> Vec<u8> {
        let spend_private = self.account_key().default_subaddress_spend_private();
        let signature: RistrettoSignature = spend_private.sign_schnorrkel(context, message);
        let sig_bytes: &[u8] = signature.as_ref();
        sig_bytes.to_vec()
    }

    /// Check if a transaction output belongs to this wallet
    ///
    /// Compares the output's spend key against our spend public key.
    pub fn owns_output(&self, spend_key_bytes: &[u8; 32]) -> bool {
        &self.spend_public_key_bytes() == spend_key_bytes
    }

    /// Check if this mnemonic is a known test phrase.
    ///
    /// In release builds, this returns an error for test mnemonics to prevent
    /// accidental use of insecure keys in production.
    #[cfg(not(debug_assertions))]
    pub fn validate_not_test_mnemonic(&self) -> Result<()> {
        let phrase = self.mnemonic_phrase();
        for test_prefix in TEST_MNEMONIC_PREFIXES {
            if phrase.starts_with(test_prefix) {
                return Err(anyhow!("Test mnemonic detected in production build"));
            }
        }
        Ok(())
    }

    /// Check if this mnemonic is a known test phrase.
    ///
    /// In debug builds, this always succeeds to allow testing with test
    /// mnemonics.
    #[cfg(debug_assertions)]
    pub fn validate_not_test_mnemonic(&self) -> Result<()> {
        Ok(())
    }

    /// Returns true if this is a known test mnemonic.
    pub fn is_test_mnemonic(&self) -> bool {
        let phrase = self.mnemonic_phrase();
        TEST_MNEMONIC_PREFIXES
            .iter()
            .any(|prefix| phrase.starts_with(prefix))
    }

    /// Returns true if the mnemonic memory is locked (protected from swapping).
    ///
    /// Memory locking may fail if the process lacks permissions or if the
    /// system's memory lock limit has been reached. In such cases, the wallet
    /// continues to function but with reduced protection against swap attacks.
    pub fn is_memory_locked(&self) -> bool {
        self._mnemonic_lock
            .as_ref()
            .is_some_and(|lock: &LockedRegion| lock.is_locked())
    }

    // ===== Post-Quantum Key Methods (pq feature) =====

    /// Get the quantum-safe account key
    ///
    /// This derives post-quantum keys (ML-KEM-768, ML-DSA-65) from the same
    /// mnemonic. No additional backup is required - the mnemonic fully
    /// determines both classical and quantum-safe keys.
    #[cfg(feature = "pq")]
    pub fn pq_account_key(&self) -> QuantumSafeAccountKey {
        self.pq_account.clone()
    }

    /// Get the quantum-safe public address for receiving funds
    ///
    /// Returns the unified [`PublicAddress`] (address format v2, ADR 0008),
    /// which carries both classical Ristretto keys and the post-quantum
    /// ML-KEM-768 / ML-DSA-65 public keys, allowing senders to create
    /// quantum-resistant outputs.
    #[cfg(feature = "pq")]
    pub fn pq_public_address(&self) -> PublicAddress {
        self.public_address()
    }
}

/// Validate a mnemonic phrase without creating keys
pub fn validate_mnemonic(phrase: &str) -> Result<()> {
    parse_recovery_mnemonic(phrase).map(|_| ())
}

fn parse_recovery_mnemonic(phrase: &str) -> Result<Mnemonic> {
    let word_count = phrase.split_whitespace().count();
    if !matches!(word_count, 12 | 24) {
        return Err(anyhow!("Expected 12 or 24 words, got {}", word_count));
    }
    Mnemonic::from_phrase(phrase, Language::English)
        .map_err(|e| anyhow!("Invalid mnemonic phrase: {}", e))
}

/// Check if a word is a valid BIP39 word
pub fn is_valid_word(word: &str) -> bool {
    // A word is valid if it's in the English wordlist
    // We can check by trying to parse a mnemonic containing just that word repeated
    // This is a simple approximation - for full validation, use validate_mnemonic
    !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase())
}

/// Suggest completions for a partial word (simplified - returns empty for now)
pub fn suggest_completions(_partial: &str) -> Vec<&'static str> {
    // For simplicity, we don't implement autocomplete
    // A full implementation would need access to the BIP39 wordlist
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Standard BIP39 test vector (24 words)
    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    #[test]
    fn test_generate_wallet() {
        let keys = WalletKeys::generate().unwrap();

        // Should generate 24 words
        assert_eq!(keys.mnemonic_words().len(), 24);

        // Should produce valid address
        let addr = keys.public_address();
        assert!(!addr.view_public_key().to_bytes().iter().all(|b| *b == 0));
    }

    #[test]
    fn test_restore_wallet() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

        assert_eq!(keys.mnemonic_phrase(), TEST_MNEMONIC);
        assert_eq!(keys.mnemonic_words().len(), 24);
    }

    #[test]
    fn test_deterministic_derivation() {
        // Same mnemonic should produce same keys
        let keys1 = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let keys2 = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

        assert_eq!(keys1.view_public_key_bytes(), keys2.view_public_key_bytes());
        assert_eq!(
            keys1.spend_public_key_bytes(),
            keys2.spend_public_key_bytes()
        );
    }

    #[test]
    fn test_invalid_mnemonic() {
        // Wrong word count
        assert!(WalletKeys::from_mnemonic("abandon abandon abandon").is_err());

        // Invalid word
        assert!(WalletKeys::from_mnemonic("invalid word mnemonic here").is_err());
    }

    #[test]
    fn test_validate_mnemonic() {
        assert!(validate_mnemonic(TEST_MNEMONIC).is_ok());
        assert!(validate_mnemonic("abandon").is_err());
        assert!(validate_mnemonic("invalid words here").is_err());
    }

    #[test]
    fn restore_browser_phrase_checks_length_and_checksum() {
        let short = Mnemonic::from_entropy(&[0; 16], Language::English).unwrap();
        assert!(validate_mnemonic(short.phrase()).is_ok());
        let restored = WalletKeys::from_mnemonic(short.phrase()).unwrap();
        assert_eq!(restored.mnemonic_phrase(), short.phrase());

        let bad_checksum = vec!["abandon"; 12].join(" ");
        let unsupported = Mnemonic::from_entropy(&[0; 20], Language::English).unwrap();
        for phrase in [&bad_checksum[..], unsupported.phrase()] {
            assert!(validate_mnemonic(phrase).is_err());
            assert!(WalletKeys::from_mnemonic(phrase).is_err());
        }
    }

    #[test]
    fn test_is_valid_word() {
        // Our simplified check just validates it's lowercase ascii
        assert!(is_valid_word("abandon"));
        assert!(is_valid_word("zoo"));
        assert!(is_valid_word("test")); // any lowercase word passes
        assert!(!is_valid_word("")); // empty fails
        assert!(!is_valid_word("ABC")); // uppercase fails
    }

    #[test]
    fn test_suggest_completions() {
        // Our simplified implementation returns empty
        let suggestions = suggest_completions("ab");
        assert!(suggestions.is_empty());
    }

    #[test]
    fn test_sign() {
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let signature = keys.sign(b"test-context", b"test-message");

        // Schnorrkel signatures are 64 bytes
        assert_eq!(signature.len(), 64);
    }

    #[test]
    fn test_is_test_mnemonic() {
        // The standard test mnemonic should be detected
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        assert!(keys.is_test_mnemonic());

        // A randomly generated wallet should not be a test mnemonic
        let random_keys = WalletKeys::generate().unwrap();
        assert!(!random_keys.is_test_mnemonic());
    }

    #[test]
    fn test_known_recovery_phrases_are_rejected_for_release_use() {
        let short = Mnemonic::from_entropy(&[0; 16], Language::English).unwrap();
        for phrase in [short.phrase(), TEST_MNEMONIC] {
            let keys = WalletKeys::from_mnemonic(phrase).unwrap();
            assert_eq!(
                keys.validate_not_test_mnemonic().is_ok(),
                cfg!(debug_assertions)
            );
        }
    }

    #[test]
    fn test_memory_locking_generate() {
        // Test that memory locking is attempted for generated wallets
        let keys = WalletKeys::generate().unwrap();

        // Note: is_memory_locked() may return false if the process lacks
        // permissions or if RLIMIT_MEMLOCK is exceeded. The test verifies
        // the mechanism works without requiring elevated permissions.
        let _ = keys.is_memory_locked();

        // Wallet should still function regardless of lock status
        assert_eq!(keys.mnemonic_words().len(), 24);
    }

    #[test]
    fn test_memory_locking_restore() {
        // Test that memory locking is attempted for restored wallets
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

        let _ = keys.is_memory_locked();
        assert_eq!(keys.mnemonic_phrase(), TEST_MNEMONIC);
    }

    #[test]
    fn test_memory_locking_clone() {
        // Test that cloned wallets also have memory locking
        let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
        let cloned = keys.clone();

        // Clone should have its own lock
        let _ = cloned.is_memory_locked();
        assert_eq!(cloned.mnemonic_phrase(), TEST_MNEMONIC);

        // Original should still work
        assert_eq!(keys.mnemonic_phrase(), TEST_MNEMONIC);
    }

    #[cfg(feature = "pq")]
    mod pq_tests {
        use super::*;

        #[test]
        fn test_pq_account_key() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

            // Should be able to derive PQ keys
            let pq_account = keys.pq_account_key();

            // Verify we can access the keypairs
            assert_eq!(
                pq_account.pq_kem_keypair().public_key().as_bytes().len(),
                1184 // ML-KEM-768 public key size
            );
            assert_eq!(
                pq_account.pq_sig_keypair().public_key().as_bytes().len(),
                1952 // ML-DSA-65 public key size
            );
        }

        #[test]
        fn test_pq_keys_deterministic() {
            // Same mnemonic should produce identical PQ keys
            let keys1 = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let keys2 = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

            let pq1 = keys1.pq_account_key();
            let pq2 = keys2.pq_account_key();

            // KEM keys should be identical
            assert_eq!(
                pq1.pq_kem_keypair().public_key().as_bytes(),
                pq2.pq_kem_keypair().public_key().as_bytes(),
                "ML-KEM public keys should be deterministic from mnemonic"
            );

            // Signature keys should be identical
            assert_eq!(
                pq1.pq_sig_keypair().public_key().as_bytes(),
                pq2.pq_sig_keypair().public_key().as_bytes(),
                "ML-DSA public keys should be deterministic from mnemonic"
            );
        }

        #[test]
        fn test_pq_public_address_carries_pq_keys() {
            use bth_account_keys::{ML_DSA_65_PUBLIC_KEY_LEN, ML_KEM_768_PUBLIC_KEY_LEN};

            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let addr = keys.pq_public_address();

            // The unified v2 address carries both PQ keys at their raw lengths.
            assert_eq!(addr.kem_public_key().len(), ML_KEM_768_PUBLIC_KEY_LEN);
            assert_eq!(addr.dsa_public_key().len(), ML_DSA_65_PUBLIC_KEY_LEN);
            assert!(addr.has_pq_keys());
        }

        #[test]
        fn test_plain_public_address_carries_derived_pq_keys() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();
            let plain = keys.public_address();
            assert!(plain.has_pq_keys());
            assert_eq!(plain, keys.pq_public_address());
            let pq = QuantumSafeAccountKey::from_mnemonic(TEST_MNEMONIC);
            assert_eq!(plain, pq.default_subaddress());
            assert_eq!(keys.account_key().subaddress(7), pq.subaddress(7));
            let encoded = keys
                .public_address_string(bth_address_codec::Network::Testnet)
                .unwrap();
            assert_eq!(
                plain,
                bth_address_codec::decode_address(&encoded).unwrap().0
            );
            assert_ne!(
                plain.spend_public_key(),
                keys.legacy_pq_classical()
                    .default_subaddress()
                    .spend_public_key()
            );
        }

        // End-to-end (issue #963 acceptance): a derived wallet address encodes
        // to `botho://2/…`, decodes back to a `PublicAddress`, and the recovered
        // post-quantum keys still decapsulate / verify against the wallet's
        // derived secret keypairs.
        #[test]
        fn derived_wallet_address_v2_round_trips_and_pq_still_works() {
            let keys = WalletKeys::from_mnemonic(TEST_MNEMONIC).unwrap();

            // Encode via the shared codec, decode it back.
            let s = keys
                .public_address_string(bth_address_codec::Network::Testnet)
                .expect("encode v2 wallet address");
            assert!(s.starts_with("tbotho://2/"));
            let (decoded, net) =
                bth_address_codec::decode_address(&s).expect("decode v2 wallet address");
            assert_eq!(net, bth_address_codec::Network::Testnet);

            // Decoded PQ keys match the wallet's derived account-wide keys.
            let pq_account = keys.pq_account_key();
            assert_eq!(
                decoded.kem_public_key(),
                pq_account.pq_kem_keypair().public_key().as_bytes()
            );
            assert_eq!(
                decoded.dsa_public_key(),
                pq_account.pq_sig_keypair().public_key().as_bytes()
            );

            // The decoded KEM key encapsulates to a secret the wallet's derived
            // KEM keypair decapsulates.
            let decoded_kem =
                bth_crypto_pq::MlKem768PublicKey::from_bytes(decoded.kem_public_key())
                    .expect("decoded KEM key is well formed");
            let (ciphertext, sender_secret) = decoded_kem.encapsulate();
            let recipient_secret = pq_account
                .pq_kem_keypair()
                .decapsulate(&ciphertext)
                .expect("decapsulation with wallet secret");
            assert_eq!(sender_secret.as_bytes(), recipient_secret.as_bytes());

            // The decoded DSA key verifies a signature from the wallet's derived
            // signing keypair.
            let msg = b"botho wallet address v2 round trip";
            let signature = pq_account.pq_sig_keypair().sign(msg);
            let decoded_dsa = bth_crypto_pq::MlDsa65PublicKey::from_bytes(decoded.dsa_public_key())
                .expect("decoded DSA key is well formed");
            assert!(decoded_dsa.verify(msg, &signature).is_ok());
        }
    }
}
