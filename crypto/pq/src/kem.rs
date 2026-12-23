//! ML-KEM-768 (FIPS 203) Key Encapsulation Mechanism
//!
//! ML-KEM is a lattice-based key encapsulation mechanism standardized by NIST
//! in FIPS 203. It provides IND-CCA2 security against both classical and
//! quantum adversaries.
//!
//! We use the ML-KEM-768 parameter set which provides approximately 192-bit
//! security against classical attacks and ~128-bit security against quantum.
//!
//! # Implementation & Verified Backend Envelope (ADR 0013)
//!
//! This module wraps Cryspen's `libcrux-ml-kem` (`=0.0.11`) and stays inside
//! its hax/F\*-verified backend envelope (see
//! `docs/decisions/0013-libcrux-pq-evaluation.md` and `#1825`):
//!
//! - On `target_arch = "x86_64"`, operations dispatch through
//!   `libcrux_ml_kem::mlkem768::*`, which selects the verified AVX2 backend at
//!   runtime and falls back to the verified portable backend if AVX2 is
//!   unavailable.
//! - On every other architecture (`aarch64`, `wasm32`, iOS/Android mobile
//!   targets, etc.), operations explicitly call
//!   `libcrux_ml_kem::mlkem768::portable::*`. This avoids libcrux's unverified
//!   NEON backend (`1/40` modules proven as of `0.0.11`, which
//!   `libcrux_ml_kem::mlkem768::*` would otherwise select on `aarch64`);
//!   revisit when `libcrux-ml-kem/proofs/verification_status.md` covers NEON.
//!
//! # Input Validation (FIPS 203 §7.2 / §7.3)
//!
//! - [`MlKem768PublicKey::from_bytes`] enforces the FIPS 203 §7.2 modulus check
//!   (`validate_public_key`: every 12-bit coefficient `< q = 3329`).
//! - [`MlKem768SecretKey::from_bytes`] enforces the FIPS 203 §7.3 hash check
//!   (`validate_private_key_only`: `H(ek) == dk[2336..2368]`).
//! - [`MlKem768Ciphertext::from_bytes`] remains a pure byte-length check so
//!   consensus `check_kem_ciphertext` stays length-only and malformed
//!   ciphertexts follow FIPS 203 deterministic implicit rejection (`J(z ||
//!   c)`).
//!
//! # Usage in Botho
//!
//! ML-KEM is used for quantum-safe stealth address key derivation:
//!
//! 1. Recipient publishes their ML-KEM public key as part of their v2 address
//! 2. Sender encapsulates a shared secret to this public key
//! 3. The ciphertext is included in the transaction output
//! 4. Recipient decapsulates to recover the shared secret
//! 5. Shared secret is used to derive the one-time output keys

use crate::error::PqError;
#[cfg(not(target_arch = "x86_64"))]
use libcrux_ml_kem::mlkem768::portable::{
    decapsulate as backend_decapsulate, encapsulate as backend_encapsulate,
    generate_key_pair as backend_generate_key_pair,
    validate_public_key as backend_validate_public_key,
};
#[cfg(target_arch = "x86_64")]
use libcrux_ml_kem::mlkem768::{
    decapsulate as backend_decapsulate, encapsulate as backend_encapsulate,
    generate_key_pair as backend_generate_key_pair,
    validate_public_key as backend_validate_public_key,
};
use libcrux_ml_kem::mlkem768::{
    portable::validate_private_key_only as backend_validate_private_key_only,
    MlKem768Ciphertext as LibcruxCiphertext, MlKem768PrivateKey as LibcruxPrivateKey,
    MlKem768PublicKey as LibcruxPublicKey,
};
// Keep rand_chacha 0.3 (rand_core 0.6) so MlKem768KeyPair::from_seed produces
// the exact ChaCha20 byte stream consumed prior to the libcrux migration.
use rand_chacha::ChaCha20Rng;
use rand_core::{OsRng, RngCore, SeedableRng};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// ML-KEM-768 public key size in bytes
pub const ML_KEM_768_PUBLIC_KEY_BYTES: usize = 1184;

/// ML-KEM-768 secret key size in bytes
pub const ML_KEM_768_SECRET_KEY_BYTES: usize = 2400;

/// ML-KEM-768 ciphertext size in bytes
pub const ML_KEM_768_CIPHERTEXT_BYTES: usize = 1088;

/// ML-KEM-768 shared secret size in bytes
pub const ML_KEM_768_SHARED_SECRET_BYTES: usize = 32;

/// ML-KEM-768 public key for key encapsulation
#[derive(Clone, PartialEq, Eq)]
pub struct MlKem768PublicKey {
    bytes: [u8; ML_KEM_768_PUBLIC_KEY_BYTES],
}

impl Serialize for MlKem768PublicKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.bytes)
    }
}

impl<'de> Deserialize<'de> for MlKem768PublicKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bytes: Vec<u8> = Deserialize::deserialize(deserializer)?;
        Self::from_bytes(&bytes).map_err(serde::de::Error::custom)
    }
}

impl MlKem768PublicKey {
    /// Create from raw bytes, enforcing both the 1,184-byte length and the
    /// FIPS 203 §7.2 encapsulation-key modulus check (`every 12-bit
    /// coefficient < q = 3329`).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PqError> {
        if bytes.len() != ML_KEM_768_PUBLIC_KEY_BYTES {
            return Err(PqError::InvalidPublicKey(format!(
                "expected {} bytes, got {}",
                ML_KEM_768_PUBLIC_KEY_BYTES,
                bytes.len()
            )));
        }
        let mut arr = [0u8; ML_KEM_768_PUBLIC_KEY_BYTES];
        arr.copy_from_slice(bytes);
        let pk = LibcruxPublicKey::from(&arr);
        if !backend_validate_public_key(&pk) {
            return Err(PqError::InvalidPublicKey(
                "failed FIPS 203 encapsulation key modulus check".into(),
            ));
        }
        Ok(Self { bytes: arr })
    }

    /// Get the raw bytes
    pub fn as_bytes(&self) -> &[u8; ML_KEM_768_PUBLIC_KEY_BYTES] {
        &self.bytes
    }

    /// Encapsulate a shared secret to this public key
    ///
    /// Returns `(ciphertext, shared_secret)` where:
    /// - `ciphertext` should be included in the transaction output
    /// - `shared_secret` is used to derive one-time keys
    pub fn encapsulate(&self) -> (MlKem768Ciphertext, MlKem768SharedSecret) {
        let pk = LibcruxPublicKey::from(&self.bytes);

        let mut m = [0u8; 32];
        OsRng.fill_bytes(&mut m);
        let (ct, ss) = backend_encapsulate(&pk, m);
        m.zeroize();

        let mut ct_bytes = [0u8; ML_KEM_768_CIPHERTEXT_BYTES];
        ct_bytes.copy_from_slice(ct.as_slice());

        (
            MlKem768Ciphertext { bytes: ct_bytes },
            MlKem768SharedSecret { bytes: ss },
        )
    }
}

impl std::fmt::Debug for MlKem768PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MlKem768PublicKey({:02x?}...)", &self.bytes[..8])
    }
}

/// ML-KEM-768 secret key for decapsulation
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MlKem768SecretKey {
    bytes: [u8; ML_KEM_768_SECRET_KEY_BYTES],
}

impl MlKem768SecretKey {
    /// Create from raw bytes, enforcing both the 2,400-byte length and the
    /// FIPS 203 §7.3 decapsulation-key hash check (`H(ek) == dk[2336..2368]`).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PqError> {
        if bytes.len() != ML_KEM_768_SECRET_KEY_BYTES {
            return Err(PqError::InvalidSecretKey(format!(
                "expected {} bytes, got {}",
                ML_KEM_768_SECRET_KEY_BYTES,
                bytes.len()
            )));
        }
        let mut arr = [0u8; ML_KEM_768_SECRET_KEY_BYTES];
        arr.copy_from_slice(bytes);
        let sk = LibcruxPrivateKey::from(&arr);
        if !backend_validate_private_key_only(&sk) {
            arr.zeroize();
            return Err(PqError::InvalidSecretKey(
                "failed FIPS 203 decapsulation key hash check".into(),
            ));
        }
        Ok(Self { bytes: arr })
    }

    /// Get the raw bytes (be careful with secret material!)
    pub fn as_bytes(&self) -> &[u8; ML_KEM_768_SECRET_KEY_BYTES] {
        &self.bytes
    }
}

impl std::fmt::Debug for MlKem768SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MlKem768SecretKey([REDACTED])")
    }
}

/// ML-KEM-768 ciphertext (encapsulated shared secret)
#[derive(Clone, PartialEq, Eq)]
pub struct MlKem768Ciphertext {
    bytes: [u8; ML_KEM_768_CIPHERTEXT_BYTES],
}

impl Serialize for MlKem768Ciphertext {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.bytes)
    }
}

impl<'de> Deserialize<'de> for MlKem768Ciphertext {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bytes: Vec<u8> = Deserialize::deserialize(deserializer)?;
        Self::from_bytes(&bytes).map_err(serde::de::Error::custom)
    }
}

impl MlKem768Ciphertext {
    /// Create from raw bytes (pure length check; FIPS 203 ciphertexts use
    /// implicit rejection on decapsulation rather than structural rejection).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PqError> {
        if bytes.len() != ML_KEM_768_CIPHERTEXT_BYTES {
            return Err(PqError::InvalidCiphertext(format!(
                "expected {} bytes, got {}",
                ML_KEM_768_CIPHERTEXT_BYTES,
                bytes.len()
            )));
        }
        let mut arr = [0u8; ML_KEM_768_CIPHERTEXT_BYTES];
        arr.copy_from_slice(bytes);
        Ok(Self { bytes: arr })
    }

    /// Get the raw bytes
    pub fn as_bytes(&self) -> &[u8; ML_KEM_768_CIPHERTEXT_BYTES] {
        &self.bytes
    }
}

impl std::fmt::Debug for MlKem768Ciphertext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MlKem768Ciphertext({:02x?}...)", &self.bytes[..8])
    }
}

/// ML-KEM-768 shared secret (result of encapsulation/decapsulation)
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MlKem768SharedSecret {
    bytes: [u8; ML_KEM_768_SHARED_SECRET_BYTES],
}

impl MlKem768SharedSecret {
    /// Get the raw bytes (be careful with secret material!)
    pub fn as_bytes(&self) -> &[u8; ML_KEM_768_SHARED_SECRET_BYTES] {
        &self.bytes
    }
}

impl std::fmt::Debug for MlKem768SharedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MlKem768SharedSecret([REDACTED])")
    }
}

/// ML-KEM-768 keypair for key encapsulation/decapsulation
#[derive(Clone)]
pub struct MlKem768KeyPair {
    public_key: MlKem768PublicKey,
    secret_key: MlKem768SecretKey,
}

impl MlKem768KeyPair {
    /// Generate a new random keypair
    pub fn generate() -> Self {
        let mut dz = [0u8; 64];
        OsRng.fill_bytes(&mut dz);
        let kp = Self::from_dz(dz);
        dz.zeroize();
        kp
    }

    /// Generate a keypair deterministically from a 32-byte seed
    ///
    /// Draws `d` (32 bytes) then `z` (32 bytes) from
    /// `ChaCha20Rng::from_seed(*seed)` (`rand_chacha` 0.3) and passes `d || z`
    /// to FIPS 203 `ML-KEM.KeyGen_internal(d, z)`. This reproduces the exact
    /// stream consumed by RustCrypto `ml-kem` 0.2.3 so existing wallet seeds
    /// and v2 addresses remain byte-identical.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        let mut rng = ChaCha20Rng::from_seed(*seed);
        let mut d = [0u8; 32];
        let mut z = [0u8; 32];
        rng.fill_bytes(&mut d);
        rng.fill_bytes(&mut z);

        let mut dz = [0u8; 64];
        dz[..32].copy_from_slice(&d);
        dz[32..].copy_from_slice(&z);
        d.zeroize();
        z.zeroize();

        let kp = Self::from_dz(dz);
        dz.zeroize();
        kp
    }

    fn from_dz(dz: [u8; 64]) -> Self {
        let kp = backend_generate_key_pair(dz);
        Self {
            public_key: MlKem768PublicKey { bytes: *kp.pk() },
            secret_key: MlKem768SecretKey { bytes: *kp.sk() },
        }
    }

    /// Get the public key
    pub fn public_key(&self) -> &MlKem768PublicKey {
        &self.public_key
    }

    /// Get the secret key
    pub fn secret_key(&self) -> &MlKem768SecretKey {
        &self.secret_key
    }

    /// Decapsulate a ciphertext to recover the shared secret
    pub fn decapsulate(
        &self,
        ciphertext: &MlKem768Ciphertext,
    ) -> Result<MlKem768SharedSecret, PqError> {
        let sk = LibcruxPrivateKey::from(&self.secret_key.bytes);
        let ct = LibcruxCiphertext::from(&ciphertext.bytes);
        let ss = backend_decapsulate(&sk, &ct);
        Ok(MlKem768SharedSecret { bytes: ss })
    }
}

impl std::fmt::Debug for MlKem768KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MlKem768KeyPair")
            .field("public_key", &self.public_key)
            .field("secret_key", &self.secret_key)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_key_sizes() {
        let keypair = MlKem768KeyPair::generate();
        assert_eq!(
            keypair.public_key().as_bytes().len(),
            ML_KEM_768_PUBLIC_KEY_BYTES
        );
        assert_eq!(
            keypair.secret_key().as_bytes().len(),
            ML_KEM_768_SECRET_KEY_BYTES
        );
    }

    #[test]
    fn test_encapsulate_decapsulate() {
        let keypair = MlKem768KeyPair::generate();

        let (ciphertext, shared_secret) = keypair.public_key().encapsulate();
        assert_eq!(ciphertext.as_bytes().len(), ML_KEM_768_CIPHERTEXT_BYTES);
        assert_eq!(
            shared_secret.as_bytes().len(),
            ML_KEM_768_SHARED_SECRET_BYTES
        );

        let decapsulated = keypair.decapsulate(&ciphertext).unwrap();
        assert_eq!(shared_secret.as_bytes(), decapsulated.as_bytes());
    }

    #[test]
    fn test_deterministic_keygen() {
        let seed = [42u8; 32];

        let keypair1 = MlKem768KeyPair::from_seed(&seed);
        let keypair2 = MlKem768KeyPair::from_seed(&seed);

        // Same seed should produce same keys
        assert_eq!(
            keypair1.public_key().as_bytes(),
            keypair2.public_key().as_bytes()
        );
        assert_eq!(
            keypair1.secret_key().as_bytes(),
            keypair2.secret_key().as_bytes()
        );

        // Different seed should produce different keys
        let keypair3 = MlKem768KeyPair::from_seed(&[43u8; 32]);
        assert_ne!(
            keypair1.public_key().as_bytes(),
            keypair3.public_key().as_bytes()
        );
    }

    #[test]
    fn test_wrong_keypair_decapsulation() {
        let keypair1 = MlKem768KeyPair::generate();
        let keypair2 = MlKem768KeyPair::generate();

        let (ciphertext, shared_secret) = keypair1.public_key().encapsulate();

        // Decapsulating with wrong key should produce different shared secret
        // (ML-KEM is IND-CCA2, so decapsulation always "succeeds" but with wrong value)
        let wrong_decap = keypair2.decapsulate(&ciphertext).unwrap();
        assert_ne!(shared_secret.as_bytes(), wrong_decap.as_bytes());
    }

    #[test]
    fn test_public_key_serialization() {
        let keypair = MlKem768KeyPair::generate();
        let bytes = keypair.public_key().as_bytes();
        let restored = MlKem768PublicKey::from_bytes(bytes).unwrap();
        assert_eq!(keypair.public_key().as_bytes(), restored.as_bytes());
    }

    #[test]
    fn test_secret_key_serialization() {
        let keypair = MlKem768KeyPair::generate();
        let bytes = keypair.secret_key().as_bytes();
        let restored = MlKem768SecretKey::from_bytes(bytes).unwrap();
        assert_eq!(keypair.secret_key().as_bytes(), restored.as_bytes());
    }

    #[test]
    fn test_invalid_public_key_length() {
        let result = MlKem768PublicKey::from_bytes(&[0u8; 100]);
        assert!(matches!(result, Err(PqError::InvalidPublicKey(_))));
    }

    #[test]
    fn test_noncanonical_public_key_modulus_rejected() {
        let keypair = MlKem768KeyPair::from_seed(&[42u8; 32]);
        let mut pk_bytes = *keypair.public_key().as_bytes();

        // FIPS 203 ByteEncode_12 packs the first 12-bit coefficient into
        // pk_bytes[0] (low 8 bits) and pk_bytes[1] & 0x0f (high 4 bits).
        // q - 1 = 3328 = 0x0d00 must be accepted.
        pk_bytes[0] = 0x00;
        pk_bytes[1] = (pk_bytes[1] & 0xf0) | 0x0d;
        assert!(MlKem768PublicKey::from_bytes(&pk_bytes).is_ok());

        // q = 3329 = 0x0d01 must be rejected.
        pk_bytes[0] = 0x01;
        pk_bytes[1] = (pk_bytes[1] & 0xf0) | 0x0d;
        assert!(matches!(
            MlKem768PublicKey::from_bytes(&pk_bytes),
            Err(PqError::InvalidPublicKey(_))
        ));

        // 0x0fff = 4095 >= q must be rejected.
        pk_bytes[0] = 0xff;
        pk_bytes[1] |= 0x0f;
        assert!(matches!(
            MlKem768PublicKey::from_bytes(&pk_bytes),
            Err(PqError::InvalidPublicKey(_))
        ));
    }

    #[test]
    fn test_invalid_secret_key_length_and_hash_rejected() {
        assert!(matches!(
            MlKem768SecretKey::from_bytes(&[0u8; 100]),
            Err(PqError::InvalidSecretKey(_))
        ));

        let keypair = MlKem768KeyPair::from_seed(&[42u8; 32]);
        let mut sk_bytes = *keypair.secret_key().as_bytes();
        // Flip a bit in H(ek) (bytes 2336..2368 of FIPS 203 dk).
        sk_bytes[2336] ^= 0x01;
        assert!(matches!(
            MlKem768SecretKey::from_bytes(&sk_bytes),
            Err(PqError::InvalidSecretKey(_))
        ));
    }

    #[test]
    fn test_invalid_ciphertext_length() {
        let result = MlKem768Ciphertext::from_bytes(&[0u8; 100]);
        assert!(matches!(result, Err(PqError::InvalidCiphertext(_))));
    }
}
