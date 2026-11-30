// Copyright (c) 2024 Botho Foundation

//! Transaction types for value transfers with CryptoNote-style stealth
//! addresses and ring signatures for sender privacy.
//!
//! # Privacy Model
//!
//! Botho provides privacy by default:
//!
//! ## Recipient Privacy (All Transactions)
//! - Each output has a unique one-time public key (unlinkable)
//! - Only the recipient can detect outputs sent to them (using view key)
//! - Only the recipient can spend outputs (using spend key)
//! - PQ-safe key derivation using ML-KEM-768
//!
//! ## Sender Privacy (All Transactions)
//! - All transactions use CLSAG ring signatures with 20 decoys
//! - Key images prevent double-spending without revealing which output was
//!   spent
//! - Classical cryptography (compact ~700 bytes/input)
//!
//! # Stealth Address Protocol
//!
//! For a recipient with subaddress (C, D) where C is the view public key and
//! D is the spend public key:
//!
//! **Sender creates:**
//! - Random ephemeral key `r`
//! - Target key: `P = Hs(r * C) * G + D` (one-time spend public key)
//! - Public key: `R = r * D` (ephemeral DH public key)
//!
//! **Recipient scans:**
//! - Computes `D' = P - Hs(a * R) * G` where `a` is view private key
//! - If `D' == D` (their spend public key), they own the output
//!
//! **Recipient spends:**
//! - Recovers private key: `x = Hs(a * R) + d` where `d` is spend private key
//!
//! # Ring Signature Protocol (CLSAG)
//!
//! When spending an output:
//! 1. Select N-1 decoy outputs from the UTXO set (ring members)
//! 2. Include the real output at a random position in the ring
//! 3. Compute key image: `I = x * Hp(P)` where x is one-time private key
//! 4. Sign using CLSAG over all ring members
//!
//! Verification:
//! - Verify the CLSAG signature against all ring members
//! - Check key image hasn't been used before (prevents double-spend)
//! - Cannot determine which ring member is the real input

pub mod lottery_v2;

use aes::{
    cipher::{KeyIvInit, StreamCipher},
    Aes256,
};
use bth_account_keys::{AccountKey, PublicAddress};
use bth_crypto_keys::{
    CompressedRistrettoPublic, RistrettoPrivate, RistrettoPublic, RistrettoSignature,
};
use bth_crypto_ring_signature::{
    generators,
    onetime_keys::{
        create_shared_secret, create_tx_out_public_key, create_tx_out_target_key,
        recover_onetime_private_key, recover_public_subaddress_spend_key,
    },
    Clsag, CompressedCommitment, CurveScalar, KeyImage, ReducedTxOut, Scalar,
};
use bth_transaction_types::ClusterTagVector;
use bth_util_from_random::FromRandom;

#[cfg(feature = "pq")]
use bth_crypto_pq::{MlKem768Ciphertext, MlKem768KeyPair, MlKem768PublicKey};
#[cfg(feature = "pq")]
use bth_crypto_ring_signature::onetime_keys::{
    create_tx_out_target_key_hybrid, recover_onetime_private_key_hybrid,
    recover_public_subaddress_spend_key_hybrid,
};
use bth_util_from_random::OsRng;
use ctr::Ctr64BE;
use hkdf::Hkdf;
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::collections::HashSet;

/// Minimum transaction fee in picocredits (0.0001 credits = 100_000_000
/// picocredits).
///
/// Relay/mempool policy, NOT a consensus rule (ADR 0014, #1684): checked by
/// [`Transaction::is_valid_structure`] at mempool admission only. The
/// consensus fee rule is the size-based `consensus_fee_floor` in the node's
/// ledger.
pub const MIN_TX_FEE: u64 = 100_000_000;

// ============================================================================
// Transaction Structure Errors
// ============================================================================

/// Errors that can occur during transaction structure validation.
///
/// These are checked by `Transaction::is_valid_structure()` before any
/// cryptographic signature verification or UTXO lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransactionStructureError {
    /// Transaction has no inputs
    NoInputs,
    /// Transaction has no outputs
    NoOutputs,
    /// Transaction has more than [`bth_transaction_types::MAX_OUTPUTS`]
    /// outputs.
    ///
    /// A consensus rule since protocol 10.0.0 (#1684, #1772 Part B): checked
    /// by [`Transaction::check_consensus_structure`], which SCP value
    /// validation and block application both call. Before 10.0.0 it was
    /// mempool policy only (#1772 Part A).
    TooManyOutputs {
        /// Number of outputs the transaction carries.
        count: usize,
        /// The per-transaction output limit.
        max: u64,
    },
    /// One or more outputs have zero amount
    ZeroAmountOutput,
    /// One or more outputs are below the dust threshold
    DustOutput,
    /// Transaction fee is below the minimum required
    FeeBelowMinimum,
    /// Ring size is below the minimum required for privacy
    InsufficientRingSize,
    /// Two or more inputs use the same key image (within-tx double-spend
    /// attempt)
    DuplicateKeyImage,
}

impl std::fmt::Display for TransactionStructureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoInputs => write!(f, "Transaction has no inputs"),
            Self::NoOutputs => write!(f, "Transaction has no outputs"),
            Self::TooManyOutputs { count, max } => write!(
                f,
                "Transaction has {count} outputs, exceeding the maximum of {max} per transaction"
            ),
            Self::ZeroAmountOutput => write!(f, "Transaction has zero-amount output"),
            Self::DustOutput => write!(f, "Transaction has output below dust threshold"),
            Self::FeeBelowMinimum => write!(f, "Transaction fee below minimum"),
            Self::InsufficientRingSize => write!(f, "Ring size below minimum required"),
            Self::DuplicateKeyImage => write!(f, "Transaction has duplicate key images"),
        }
    }
}

impl std::error::Error for TransactionStructureError {}

/// Error returned when a value-transfer output cannot be built as a hybrid
/// post-quantum stealth output because the destination address does not
/// publish a well-formed ML-KEM-768 public key.
///
/// Under the protocol 6.0.0 output format every address is v2 and publishes a
/// 1,184-byte ML-KEM-768 key (issue #958, whitepaper §4.2), so the
/// value-transfer send path fails loudly rather than emit a KEM-less output
/// that consensus enforcement (issue #958 sub-issue 7) would reject. There is
/// no silent classical fallback on a `pq`-enabled node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridOutputError {
    /// The destination address does not carry a valid ML-KEM-768 public key
    /// (the published key is absent or not exactly
    /// `bth_account_keys::ML_KEM_768_PUBLIC_KEY_LEN` bytes).
    MissingKemPublicKey,
}

impl std::fmt::Display for HybridOutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingKemPublicKey => write!(
                f,
                "destination address does not publish a valid ML-KEM-768 public key \
                 (required for the protocol 6.0.0 hybrid stealth output format)"
            ),
        }
    }
}

impl std::error::Error for HybridOutputError {}

/// Picocredits per credit (10^12)
pub const PICOCREDITS_PER_CREDIT: u64 = 1_000_000_000_000;

/// Dust threshold - minimum output amount in picocredits.
/// Outputs below this value are rejected to prevent dust attacks.
/// Set to 1 microcredit (0.000001 credits = 1_000_000 picocredits).
pub const DUST_THRESHOLD: u64 = 1_000_000;

/// Size of an encrypted memo in bytes (2-byte type + 64-byte payload)
pub const ENCRYPTED_MEMO_SIZE: usize = 66;

// ============================================================================
// Encrypted Memo Types
// ============================================================================

/// An encrypted memo attached to a transaction output.
///
/// Memos are 66 bytes: 2-byte type identifier + 64-byte encrypted payload.
/// They are encrypted using AES-256-CTR with a key derived from the TxOut's
/// shared secret (HKDF-SHA512).
///
/// Only the recipient (who has the view private key) can decrypt the memo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedMemo {
    /// The encrypted memo bytes (always 66 bytes)
    pub ciphertext: Vec<u8>,
}

impl EncryptedMemo {
    /// Create an encrypted memo from raw bytes
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != ENCRYPTED_MEMO_SIZE {
            return None;
        }
        Some(Self {
            ciphertext: bytes.to_vec(),
        })
    }

    /// Get the raw bytes
    pub fn as_bytes(&self) -> &[u8] {
        &self.ciphertext
    }

    /// Decrypt this memo using the TxOut's shared secret.
    ///
    /// The shared_secret is computed as: tx_private_key * view_public_key
    /// which equals view_private_key * tx_public_key (by DH symmetry).
    pub fn decrypt(&self, shared_secret: &RistrettoPublic) -> Option<MemoPayload> {
        if self.ciphertext.len() != ENCRYPTED_MEMO_SIZE {
            return None;
        }
        let mut plaintext = [0u8; ENCRYPTED_MEMO_SIZE];
        plaintext.copy_from_slice(&self.ciphertext);
        apply_memo_keystream(&mut plaintext, shared_secret);
        Some(MemoPayload { data: plaintext })
    }
}

/// A plaintext memo payload (66 bytes: 2-byte type + 64-byte data).
///
/// Known memo types:
/// - `[0x00, 0x00]`: Unused/empty memo
/// - `[0x01, 0x00]`: Authenticated sender memo (includes sender address hash)
/// - `[0x02, 0x00]`: Destination memo (payment ID or reference)
/// - `[0x03, 0x00]`: Gift code memo
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoPayload {
    /// The plaintext memo data (66 bytes)
    pub data: [u8; ENCRYPTED_MEMO_SIZE],
}

impl MemoPayload {
    /// Create an empty/unused memo
    pub fn unused() -> Self {
        Self {
            data: [0u8; ENCRYPTED_MEMO_SIZE],
        }
    }

    /// Create a destination memo with a text message (up to 64 bytes).
    ///
    /// The message is stored in the 64-byte data portion.
    /// Longer messages are truncated, shorter ones are zero-padded.
    pub fn destination(message: &str) -> Self {
        let mut data = [0u8; ENCRYPTED_MEMO_SIZE];
        // Type: 0x0200 = Destination memo
        data[0] = 0x02;
        data[1] = 0x00;
        // Copy message bytes (up to 64 bytes)
        let msg_bytes = message.as_bytes();
        let copy_len = msg_bytes.len().min(64);
        data[2..2 + copy_len].copy_from_slice(&msg_bytes[..copy_len]);
        Self { data }
    }

    /// Create a destination memo carrying raw 64-byte binary data.
    ///
    /// Unlike [`MemoPayload::destination`] (which takes a UTF-8 `&str` and
    /// truncates/pads it), this preserves an arbitrary 64-byte payload exactly.
    /// It is used to embed a bridge deposit's **order memo** — a 64-byte value
    /// whose first 16 bytes are the mint-order UUID
    /// (`BridgeOrder::generate_memo` in `bridge/core`) — because those
    /// bytes are raw binary (a UUID), not UTF-8. The memo `type` is set to
    /// `[0x02, 0x00]` (Destination) so the output is not treated as
    /// "unused" ([`MemoPayload::is_unused`]), and
    /// [`MemoPayload::memo_data`] returns the 64 bytes byte-for-byte — exactly
    /// what the bridge watcher reads before recovering the order UUID
    /// (`bridge/service/src/bth_scan.rs`).
    pub fn destination_bytes(data: &[u8; 64]) -> Self {
        let mut buf = [0u8; ENCRYPTED_MEMO_SIZE];
        // Type: 0x0200 = Destination memo (non-zero => not "unused").
        buf[0] = 0x02;
        buf[1] = 0x00;
        buf[2..ENCRYPTED_MEMO_SIZE].copy_from_slice(data);
        Self { data: buf }
    }

    /// Get the memo type bytes (first 2 bytes)
    pub fn memo_type(&self) -> [u8; 2] {
        [self.data[0], self.data[1]]
    }

    /// Get the memo data (remaining 64 bytes)
    pub fn memo_data(&self) -> &[u8; 64] {
        self.data[2..66]
            .try_into()
            .expect("slice is exactly 64 bytes")
    }

    /// Check if this is an unused/empty memo
    pub fn is_unused(&self) -> bool {
        self.memo_type() == [0x00, 0x00]
    }

    /// Try to interpret the memo data as a UTF-8 string.
    /// Returns None if the data is not valid UTF-8 or is empty.
    pub fn as_text(&self) -> Option<&str> {
        let data = self.memo_data();
        // Find the first null byte or end of data
        let end = data.iter().position(|&b| b == 0).unwrap_or(64);
        if end == 0 {
            return None;
        }
        std::str::from_utf8(&data[..end]).ok()
    }

    /// Encrypt this memo using the TxOut's shared secret.
    pub fn encrypt(&self, shared_secret: &RistrettoPublic) -> EncryptedMemo {
        let mut ciphertext = self.data;
        apply_memo_keystream(&mut ciphertext, shared_secret);
        EncryptedMemo {
            ciphertext: ciphertext.to_vec(),
        }
    }
}

/// Apply AES-256-CTR keystream to memo data for encryption/decryption.
///
/// Uses HKDF-SHA512 to derive the AES key and nonce from the shared secret.
fn apply_memo_keystream(data: &mut [u8; ENCRYPTED_MEMO_SIZE], shared_secret: &RistrettoPublic) {
    // Derive key material using HKDF
    let shared_secret_compressed = CompressedRistrettoPublic::from(shared_secret);
    let hkdf = Hkdf::<Sha512>::new(Some(b"mc-memo-okm"), shared_secret_compressed.as_ref());

    // Get 48 bytes: 32 for AES key + 16 for nonce
    let mut okm = [0u8; 48];
    hkdf.expand(b"", &mut okm)
        .expect("48 bytes is valid for SHA512");

    let key: [u8; 32] = okm[0..32].try_into().unwrap();
    let nonce: [u8; 16] = okm[32..48].try_into().unwrap();

    // Apply AES-256-CTR keystream
    type Aes256Ctr = Ctr64BE<Aes256>;
    let mut cipher = Aes256Ctr::new((&key).into(), (&nonce).into());
    cipher.apply_keystream(data);
}

// ============================================================================
// Transaction Output
// ============================================================================

/// A transaction output (UTXO) with stealth addressing.
///
/// # Stealth Addressing
///
/// Uses CryptoNote-style one-time keys for recipient privacy:
/// - `target_key`: One-time public key that only the recipient can identify and
///   spend
/// - `public_key`: Ephemeral DH public key for recipient to derive shared
///   secret
/// - `e_memo`: Optional encrypted memo (66 bytes) readable only by recipient
/// - `cluster_tags`: Cluster ancestry for progressive fee tracking
///
/// The recipient's actual address is not stored in the output, making outputs
/// unlinkable even for the same recipient.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TxOutput {
    /// Amount in picocredits
    pub amount: u64,

    /// One-time target key: `Hs(r * C) * G + D`
    /// This is the stealth spend public key that only the recipient can
    /// identify.
    pub target_key: [u8; 32],

    /// Ephemeral public key: `r * D`
    /// Used by recipient to derive the shared secret for detecting ownership.
    pub public_key: [u8; 32],

    /// Optional encrypted memo (66 bytes).
    /// Contains payment notes, reference IDs, or sender information.
    /// Only the recipient can decrypt this using their view key.
    #[serde(default)]
    pub e_memo: Option<EncryptedMemo>,

    /// Cluster ancestry tags for progressive fee computation.
    /// Tracks what fraction of this output's value traces to each cluster
    /// origin. Used by the cluster-tax system to apply higher fees to
    /// concentrated wealth.
    #[serde(default)]
    pub cluster_tags: ClusterTagVector,

    /// ML-KEM-768 encapsulation ciphertext (1,088 bytes) for the universal
    /// post-quantum stealth envelope (issue #954, whitepaper §4.2).
    ///
    /// When present, the sender encapsulated a shared secret `K` against the
    /// recipient's ML-KEM-768 public key and folded `K` — together with the
    /// classical DH shared secret — into the one-time `target_key` (see
    /// [`TxOutput::new_hybrid`]). The recipient decapsulates this ciphertext to
    /// recover `K` and re-derive the one-time key. Recovering `K` requires
    /// breaking a lattice problem believed hard for quantum adversaries, which
    /// closes the "harvest now, decrypt later" exposure of classical stealth
    /// addresses.
    ///
    /// `None` on classical (pre-6.0.0-format) outputs. Under the protocol
    /// 6.0.0 output format every value-transfer output carries a ciphertext.
    #[serde(default)]
    pub kem_ciphertext: Option<Vec<u8>>,
}

impl TxOutput {
    /// Create a new stealth output for a recipient (no memo).
    ///
    /// Generates a random ephemeral key and computes:
    /// - `target_key = Hs(r * C) * G + D` (one-time spend key)
    /// - `public_key = r * D` (ephemeral DH key)
    ///
    /// Only the recipient with view key `a` (where `C = a * D`) can detect
    /// this output belongs to them by checking if `P - Hs(a * R) * G == D`.
    pub fn new(amount: u64, recipient: &PublicAddress) -> Self {
        Self::new_with_memo(amount, recipient, None)
    }

    /// Create a new stealth output with an optional memo.
    ///
    /// The memo is encrypted using a shared secret derived from the ephemeral
    /// key, so only the recipient can read it.
    pub fn new_with_memo(
        amount: u64,
        recipient: &PublicAddress,
        memo: Option<MemoPayload>,
    ) -> Self {
        // Generate random ephemeral private key
        let tx_private_key = RistrettoPrivate::from_random(&mut OsRng);

        // Create stealth output keys
        let target_key = create_tx_out_target_key(&tx_private_key, recipient);
        let public_key = create_tx_out_public_key(&tx_private_key, recipient.spend_public_key());

        // Encrypt memo if provided
        let e_memo = memo.map(|m| {
            // Compute shared secret: tx_private_key * view_public_key
            // The recipient can compute the same secret as: view_private_key * public_key
            let shared_secret = create_shared_secret(recipient.view_public_key(), &tx_private_key);
            m.encrypt(&shared_secret)
        });

        Self {
            amount,
            target_key: target_key.to_bytes(),
            public_key: public_key.to_bytes(),
            e_memo,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: None,
        }
    }

    /// Create a new stealth output with cluster tags for progressive fees.
    ///
    /// This is the primary constructor for transactions that properly inherit
    /// cluster ancestry from their inputs.
    pub fn new_with_cluster_tags(
        amount: u64,
        recipient: &PublicAddress,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Self {
        // Generate random ephemeral private key
        let tx_private_key = RistrettoPrivate::from_random(&mut OsRng);

        // Create stealth output keys
        let target_key = create_tx_out_target_key(&tx_private_key, recipient);
        let public_key = create_tx_out_public_key(&tx_private_key, recipient.spend_public_key());

        // Encrypt memo if provided
        let e_memo = memo.map(|m| {
            let shared_secret = create_shared_secret(recipient.view_public_key(), &tx_private_key);
            m.encrypt(&shared_secret)
        });

        Self {
            amount,
            target_key: target_key.to_bytes(),
            public_key: public_key.to_bytes(),
            e_memo,
            cluster_tags,
            kem_ciphertext: None,
        }
    }

    /// Create a stealth output with a specific ephemeral key (for testing).
    pub fn new_with_key(
        amount: u64,
        recipient: &PublicAddress,
        tx_private_key: &RistrettoPrivate,
    ) -> Self {
        let target_key = create_tx_out_target_key(tx_private_key, recipient);
        let public_key = create_tx_out_public_key(tx_private_key, recipient.spend_public_key());

        Self {
            amount,
            target_key: target_key.to_bytes(),
            public_key: public_key.to_bytes(),
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: None,
        }
    }

    /// Check if this output has an encrypted memo.
    pub fn has_memo(&self) -> bool {
        self.e_memo.is_some()
    }

    /// Decrypt the memo using the recipient's view private key.
    ///
    /// Returns None if there's no memo or decryption fails.
    pub fn decrypt_memo(&self, account: &AccountKey) -> Option<MemoPayload> {
        let e_memo = self.e_memo.as_ref()?;

        // Parse the public key (ephemeral DH key from sender)
        let public_key = RistrettoPublic::try_from(&self.public_key[..]).ok()?;

        // Compute shared secret: view_private_key * public_key
        // This equals: tx_private_key * view_public_key (by DH symmetry)
        let shared_secret = create_shared_secret(&public_key, account.view_private_key());

        e_memo.decrypt(&shared_secret)
    }

    /// Compute a unique identifier for this output.
    ///
    /// When present, the ML-KEM-768 ciphertext is bound into the identifier so
    /// that two outputs sharing the same one-time keys but different
    /// encapsulations (which cannot both be valid) do not collide. Classical
    /// outputs (`kem_ciphertext == None`) hash exactly as before, preserving
    /// existing identifiers.
    pub fn id(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(self.amount.to_le_bytes());
        hasher.update(self.target_key);
        hasher.update(self.public_key);
        if let Some(ct) = &self.kem_ciphertext {
            hasher.update(ct);
        }
        hasher.finalize().into()
    }

    /// Recover the candidate recipient's public subaddress spend key for a
    /// classical output.
    pub fn classical_recipient_spend_public(
        &self,
        view: &RistrettoPrivate,
    ) -> Option<RistrettoPublic> {
        let public = RistrettoPublic::try_from(&self.public_key[..]).ok()?;
        let target = RistrettoPublic::try_from(&self.target_key[..]).ok()?;
        Some(recover_public_subaddress_spend_key(view, &target, &public))
    }

    /// Check if this stealth output belongs to an account.
    ///
    /// Uses the view private key to compute the expected spend public key
    /// and compares with the account's known subaddresses.
    ///
    /// Returns `Some(subaddress_index)` if the output belongs to this account,
    /// or `None` if it doesn't.
    pub fn belongs_to(&self, account: &AccountKey) -> Option<u64> {
        let recovered_spend_key =
            self.classical_recipient_spend_public(account.view_private_key())?;

        // Check against default subaddress (index 0)
        let default_subaddr = account.default_subaddress();
        let default_spend = default_subaddr.spend_public_key();
        if recovered_spend_key.to_bytes() == default_spend.to_bytes() {
            return Some(0);
        }

        // Check against the change subaddress. Report its real subaddress
        // index (`CHANGE_SUBADDRESS_INDEX`, u64::MAX - 1), not a label: every
        // caller passes this value to `recover_spend_key`, which derives the
        // subaddress spend key from it (#1674).
        let change_subaddr = account.change_subaddress();
        let change_spend = change_subaddr.spend_public_key();
        if recovered_spend_key.to_bytes() == change_spend.to_bytes() {
            return Some(bth_account_keys::CHANGE_SUBADDRESS_INDEX);
        }

        // Could extend to check more subaddresses if needed
        None
    }

    /// Recover the one-time private key needed to spend this output.
    ///
    /// This should only be called after verifying `belongs_to` returns Some.
    ///
    /// # Arguments
    /// * `account` - The account that owns this output
    /// * `subaddress_index` - The subaddress index (from `belongs_to`)
    pub fn recover_spend_key(
        &self,
        account: &AccountKey,
        subaddress_index: u64,
    ) -> Option<RistrettoPrivate> {
        let public_key = RistrettoPublic::try_from(&self.public_key[..]).ok()?;
        let view_private = account.view_private_key();
        let subaddress_spend_private = account.subaddress_spend_private(subaddress_index);

        Some(recover_onetime_private_key(
            &public_key,
            view_private,
            &subaddress_spend_private,
        ))
    }
}

// ============================================================================
// Universal ML-KEM-768 hybrid stealth envelope (issue #954, whitepaper §4.2)
// ============================================================================

/// Subaddress indices scanned by the hybrid detector: the default subaddress
/// and the change subaddress.
///
/// Like the classical [`TxOutput::belongs_to`] (#1674), the hybrid detector
/// returns the *actual* subaddress index so that
/// [`TxOutput::recover_spend_key_hybrid`] derives the correct spend key.
#[cfg(feature = "pq")]
const HYBRID_SCAN_SUBADDRESSES: [u64; 2] = [
    bth_account_keys::DEFAULT_SUBADDRESS_INDEX,
    bth_account_keys::CHANGE_SUBADDRESS_INDEX,
];

#[cfg(feature = "pq")]
impl TxOutput {
    /// Create a hybrid post-quantum stealth output for a recipient.
    ///
    /// Combines the classical CryptoNote stealth handshake with an ML-KEM-768
    /// encapsulation (whitepaper §4.2). The sender:
    ///
    /// 1. Generates a fresh ephemeral key `r` and publishes `R = r * D`.
    /// 2. Encapsulates a shared secret `K` against the recipient's ML-KEM-768
    ///    public key (obtained from the recipient's address) and attaches the
    ///    1,088-byte ciphertext.
    /// 3. Derives the one-time `target_key` from BOTH the classical DH secret
    ///    `r * C` and the ML-KEM secret `K` (see
    ///    [`create_tx_out_target_key_hybrid`]).
    ///
    /// An adversary must break the classical curve problem *and* the ML-KEM
    /// lattice problem to link or spend the output.
    ///
    /// # Arguments
    /// * `amount` - Output value in picocredits.
    /// * `recipient` - The recipient's classical subaddress `(C, D)`.
    /// * `recipient_kem_public_key` - The recipient's ML-KEM-768 public key.
    /// * `output_index` - The output's index within its transaction.
    /// * `memo` - Optional encrypted memo.
    /// * `cluster_tags` - Cluster ancestry tags for progressive fees.
    pub fn new_hybrid(
        amount: u64,
        recipient: &PublicAddress,
        recipient_kem_public_key: &MlKem768PublicKey,
        output_index: u32,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Self {
        let tx_private_key = RistrettoPrivate::from_random(&mut OsRng);
        let (ciphertext, kem_secret) = recipient_kem_public_key.encapsulate();

        Self::assemble_hybrid(
            amount,
            recipient,
            &tx_private_key,
            ciphertext.as_bytes(),
            kem_secret.as_bytes(),
            output_index,
            memo,
            cluster_tags,
        )
    }

    /// Deterministic hybrid constructor used by tests and callers that supply
    /// their own ephemeral key and pre-encapsulated `(ciphertext, secret)`
    /// pair. Production code should use [`TxOutput::new_hybrid`], which draws a
    /// fresh ephemeral key and encapsulation from the OS RNG.
    #[allow(clippy::too_many_arguments)]
    pub fn new_hybrid_with_parts(
        amount: u64,
        recipient: &PublicAddress,
        tx_private_key: &RistrettoPrivate,
        kem_ciphertext: &[u8; bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES],
        kem_shared_secret: &[u8; 32],
        output_index: u32,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Self {
        Self::assemble_hybrid(
            amount,
            recipient,
            tx_private_key,
            kem_ciphertext,
            kem_shared_secret,
            output_index,
            memo,
            cluster_tags,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_hybrid(
        amount: u64,
        recipient: &PublicAddress,
        tx_private_key: &RistrettoPrivate,
        kem_ciphertext: &[u8; bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES],
        kem_shared_secret: &[u8; 32],
        output_index: u32,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Self {
        let target_key = create_tx_out_target_key_hybrid(
            tx_private_key,
            recipient,
            kem_shared_secret,
            output_index,
        );
        let public_key = create_tx_out_public_key(tx_private_key, recipient.spend_public_key());

        let e_memo = memo.map(|m| {
            let shared_secret = create_shared_secret(recipient.view_public_key(), tx_private_key);
            m.encrypt(&shared_secret)
        });

        Self {
            amount,
            target_key: target_key.to_bytes(),
            public_key: public_key.to_bytes(),
            e_memo,
            cluster_tags,
            kem_ciphertext: Some(kem_ciphertext.to_vec()),
        }
    }

    /// Decapsulate this output's ML-KEM ciphertext with the account's ML-KEM
    /// keypair, returning the 32-byte shared secret `K`.
    ///
    /// Returns `None` if the output carries no ciphertext or the ciphertext is
    /// malformed. Note: ML-KEM decapsulation is IND-CCA2 and never "fails" for
    /// a well-formed ciphertext — a ciphertext not intended for this key simply
    /// yields a different (useless) secret, which the subsequent stealth check
    /// rejects.
    fn hybrid_kem_secret(&self, kem_keypair: &MlKem768KeyPair) -> Option<[u8; 32]> {
        let ct_bytes = self.kem_ciphertext.as_ref()?;
        let ciphertext = MlKem768Ciphertext::from_bytes(ct_bytes).ok()?;
        let secret = kem_keypair.decapsulate(&ciphertext).ok()?;
        Some(*secret.as_bytes())
    }

    /// Decapsulate once and recover the candidate recipient's public subaddress
    /// spend key.
    pub fn hybrid_recipient_spend_public(
        &self,
        view_private: &RistrettoPrivate,
        kem_keypair: &MlKem768KeyPair,
        output_index: u32,
    ) -> Option<RistrettoPublic> {
        let [public] = self.hybrid_recipient_spend_public_for_views(
            [view_private],
            kem_keypair,
            output_index,
        )?;
        Some(public)
    }

    /// Scan multiple classical view keys backed by one account-wide ML-KEM
    /// keypair.
    pub fn hybrid_recipient_spend_public_for_views<const N: usize>(
        &self,
        views: [&RistrettoPrivate; N],
        kem_keypair: &MlKem768KeyPair,
        output_index: u32,
    ) -> Option<[RistrettoPublic; N]> {
        let kem_secret = self.hybrid_kem_secret(kem_keypair)?;
        let public_key = RistrettoPublic::try_from(&self.public_key[..]).ok()?;
        let target_key = RistrettoPublic::try_from(&self.target_key[..]).ok()?;
        Some(views.map(|view| {
            recover_public_subaddress_spend_key_hybrid(
                view,
                &target_key,
                &public_key,
                &kem_secret,
                output_index,
            )
        }))
    }

    /// Detect whether this hybrid output belongs to `account`.
    ///
    /// Recovers the ML-KEM secret `K` by decapsulating the output's ciphertext
    /// with `kem_keypair`, then checks the hybrid one-time key against the
    /// account's default (0) and change (1) subaddresses.
    ///
    /// Returns `Some(subaddress_index)` on a match, else `None`. Both the
    /// classical view key (in `account`) and the ML-KEM secret key (in
    /// `kem_keypair`) are required: neither alone suffices.
    pub fn belongs_to_hybrid(
        &self,
        account: &AccountKey,
        kem_keypair: &MlKem768KeyPair,
        output_index: u32,
    ) -> Option<u64> {
        let recovered_spend_key = self.hybrid_recipient_spend_public(
            account.view_private_key(),
            kem_keypair,
            output_index,
        )?;
        let recovered_bytes = recovered_spend_key.to_bytes();

        for index in HYBRID_SCAN_SUBADDRESSES {
            let subaddr = account.subaddress(index);
            if recovered_bytes == subaddr.spend_public_key().to_bytes() {
                return Some(index);
            }
        }
        None
    }

    /// Recover the one-time private key needed to spend this hybrid output.
    ///
    /// Call only after [`TxOutput::belongs_to_hybrid`] returns `Some`.
    pub fn recover_spend_key_hybrid(
        &self,
        account: &AccountKey,
        kem_keypair: &MlKem768KeyPair,
        subaddress_index: u64,
        output_index: u32,
    ) -> Option<RistrettoPrivate> {
        let kem_secret = self.hybrid_kem_secret(kem_keypair)?;
        let public_key = RistrettoPublic::try_from(&self.public_key[..]).ok()?;
        let view_private = account.view_private_key();
        let subaddress_spend_private = account.subaddress_spend_private(subaddress_index);

        Some(recover_onetime_private_key_hybrid(
            &public_key,
            view_private,
            &subaddress_spend_private,
            &kem_secret,
            output_index,
        ))
    }

    /// Unified ownership check across the single hybrid scan path (issue #970).
    ///
    /// Under protocol 6.0.0 every producer emits hybrid outputs, so this is the
    /// one detector the live scan/spend paths call. It dispatches on the
    /// presence of an ML-KEM ciphertext:
    ///
    /// * ciphertext present → [`TxOutput::belongs_to_hybrid`] (classical DH ⊕
    ///   ML-KEM decapsulation), the universal 6.0.0 case.
    /// * ciphertext absent  → classical [`TxOutput::belongs_to`], preserving
    ///   back-compat for any legacy/`--no-default-features` classical output.
    ///
    /// Returns `Some(subaddress_index)` on a match. `output_index` is only
    /// consulted on the hybrid branch (it is bound into the one-time key).
    pub fn belongs_to_account(
        &self,
        account: &AccountKey,
        kem_keypair: &MlKem768KeyPair,
        output_index: u32,
    ) -> Option<u64> {
        if self.kem_ciphertext.is_some() {
            self.belongs_to_hybrid(account, kem_keypair, output_index)
        } else {
            self.belongs_to(account)
        }
    }

    /// Unified one-time-key recovery matching [`TxOutput::belongs_to_account`].
    ///
    /// Dispatches to [`TxOutput::recover_spend_key_hybrid`] when the output
    /// carries an ML-KEM ciphertext, else the classical
    /// [`TxOutput::recover_spend_key`]. Call only after `belongs_to_account`
    /// returns `Some(subaddress_index)`.
    pub fn recover_spend_key_for(
        &self,
        account: &AccountKey,
        kem_keypair: &MlKem768KeyPair,
        subaddress_index: u64,
        output_index: u32,
    ) -> Option<RistrettoPrivate> {
        if self.kem_ciphertext.is_some() {
            self.recover_spend_key_hybrid(account, kem_keypair, subaddress_index, output_index)
        } else {
            self.recover_spend_key(account, subaddress_index)
        }
    }

    /// Build a hybrid post-quantum stealth output addressed to `recipient`,
    /// reading the ML-KEM-768 public key published in the recipient's address.
    ///
    /// This is the value-transfer **send-path** constructor: it looks up the
    /// recipient's published ML-KEM-768 key (address format v2, ADR 0008),
    /// encapsulates a shared secret against it, attaches the resulting
    /// 1,088-byte ciphertext, and folds the secret into the one-time
    /// `target_key` (see [`TxOutput::new_hybrid`]).
    ///
    /// `output_index` is the output's position within its transaction and is
    /// bound into the one-time-key derivation, so the recipient (and, for
    /// change/self-send, the sender) must scan with the same index.
    ///
    /// # Errors
    /// Returns [`HybridOutputError::MissingKemPublicKey`] if `recipient` does
    /// not publish a well-formed ML-KEM-768 key. Under protocol 6.0.0 every
    /// address is v2, so a missing key is a hard error rather than a silent
    /// classical fallback (which would emit a KEM-less output that consensus
    /// enforcement rejects).
    pub fn new_hybrid_to_address(
        amount: u64,
        recipient: &PublicAddress,
        output_index: u32,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Result<Self, HybridOutputError> {
        let kem_public_key = MlKem768PublicKey::from_bytes(recipient.kem_public_key())
            .map_err(|_| HybridOutputError::MissingKemPublicKey)?;
        Ok(Self::new_hybrid(
            amount,
            recipient,
            &kem_public_key,
            output_index,
            memo,
            cluster_tags,
        ))
    }
}

/// Classical fallback for builds without the `pq` feature.
///
/// The protocol 6.0.0 node builds with `pq` enabled by default; this branch
/// exists solely so the `--no-default-features` build keeps compiling. It emits
/// a classical stealth output with `kem_ciphertext == None`.
#[cfg(not(feature = "pq"))]
impl TxOutput {
    /// Classical fallback: constructs a classical stealth output (no ML-KEM
    /// ciphertext). `output_index` is unused in the classical derivation.
    pub fn new_hybrid_to_address(
        amount: u64,
        recipient: &PublicAddress,
        _output_index: u32,
        memo: Option<MemoPayload>,
        cluster_tags: ClusterTagVector,
    ) -> Result<Self, HybridOutputError> {
        Ok(Self::new_with_cluster_tags(
            amount,
            recipient,
            memo,
            cluster_tags,
        ))
    }
}

/// A reference to a previous output being spent
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TxInput {
    /// Hash of the transaction containing the output
    pub tx_hash: [u8; 32],

    /// Index of the output in that transaction
    pub output_index: u32,

    /// Signature proving ownership (64 bytes for Schnorrkel)
    pub signature: Vec<u8>,
}

impl TxInput {
    /// Verify the signature for this input.
    ///
    /// # Arguments
    /// * `signing_hash` - The transaction's signing hash (from
    ///   `Transaction::signing_hash()`)
    /// * `target_key` - The one-time public key from the UTXO being spent
    ///
    /// # Returns
    /// `true` if the signature is valid, `false` otherwise.
    pub fn verify_signature(&self, signing_hash: &[u8; 32], target_key: &[u8; 32]) -> bool {
        // Signature must be exactly 64 bytes
        if self.signature.len() != 64 {
            return false;
        }

        // Parse the target key as a RistrettoPublic
        let public_key = match RistrettoPublic::try_from(&target_key[..]) {
            Ok(pk) => pk,
            Err(_) => return false,
        };

        // Parse the signature
        let signature = match RistrettoSignature::try_from(self.signature.as_slice()) {
            Ok(sig) => sig,
            Err(_) => return false,
        };

        // Verify using Schnorrkel with the same domain separator used for signing
        public_key
            .verify_schnorrkel(b"botho-tx-v1", signing_hash, &signature)
            .is_ok()
    }
}

// ============================================================================
// Ring Signature Types (Version 2 Transactions)
// ============================================================================

/// Default ring size for CLSAG ring signatures.
/// Ring size 20 provides strong anonymity (larger than Monero's 16).
pub const DEFAULT_RING_SIZE: usize = 20;

/// Minimum ring size for CLSAG transactions.
/// Ring size 20 provides strong anonymity set with efficient ~700B signatures.
pub const MIN_RING_SIZE: usize = 20;

/// A member of a ring (either the real input or a decoy).
///
/// Ring members are indistinguishable from each other - verifiers cannot
/// determine which member is the real input being spent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RingMember {
    /// One-time target key from the output
    pub target_key: [u8; 32],

    /// Ephemeral public key from the output (for DH)
    pub public_key: [u8; 32],

    /// Amount commitment (for RingCT - trivial commitment if amounts are
    /// public)
    pub commitment: [u8; 32],
}

impl RingMember {
    /// Create a ring member from a TxOutput.
    ///
    /// Uses a trivial commitment (zero blinding) since amounts are public.
    pub fn from_output(output: &TxOutput) -> Self {
        // Create trivial Pedersen commitment: C = amount * H + 0 * G
        // This is transparent (anyone can verify amount) but compatible with MLSAG
        let generator = generators(0); // token_id = 0
        let commitment = generator.commit(Scalar::from(output.amount), Scalar::ZERO);

        Self {
            target_key: output.target_key,
            public_key: output.public_key,
            commitment: commitment.compress().to_bytes(),
        }
    }

    /// Convert to ReducedTxOut for MLSAG operations.
    pub fn to_reduced_tx_out(&self) -> Result<ReducedTxOut, &'static str> {
        let target_key = CompressedRistrettoPublic::try_from(&self.target_key[..])
            .map_err(|_| "invalid target_key")?;
        let public_key = CompressedRistrettoPublic::try_from(&self.public_key[..])
            .map_err(|_| "invalid public_key")?;
        let commitment = CompressedCommitment::try_from(&self.commitment[..])
            .map_err(|_| "invalid commitment")?;

        Ok(ReducedTxOut {
            target_key,
            public_key,
            commitment,
        })
    }
}

/// A CLSAG ring signature input (Standard-Private).
///
/// Uses CLSAG ring signatures to hide which output is actually being spent.
/// The key image prevents double-spending without revealing the real input.
/// CLSAG is more compact than MLSAG (~50% smaller) and is the standard tier.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClsagRingInput {
    /// Ring of potential inputs (one real, rest are decoys).
    /// The real input's position is hidden by the ring signature.
    pub ring: Vec<RingMember>,

    /// Key image: `I = x * Hp(P)` where x is one-time private key.
    /// Unique per output, used to prevent double-spending.
    pub key_image: [u8; 32],

    /// Commitment key image (auxiliary): `D = z * Hp(P)` for balance proof.
    pub commitment_key_image: [u8; 32],

    /// CLSAG ring signature proving ownership of one ring member.
    /// Serialized as: c_zero (32) || responses (32 * ring_size) || key_image
    /// (32) || commitment_key_image (32)
    pub clsag_signature: Vec<u8>,

    /// Per-input "pseudo-output amount": the value of the real UTXO spent by
    /// this input.
    ///
    /// In the current transparent-amount model (trivial zero-blinding Pedersen
    /// commitments), each input's CLSAG balance proof asserts that the real
    /// ring member's committed amount equals this value. The transaction-level
    /// balance check then requires `sum(pseudo_output_amount) == outputs +
    /// fee`.
    ///
    /// This replaces the previous (broken) model where every input was checked
    /// against the *full* output total, which made any honest multi-input
    /// transaction fail. See audit finding I4 (cycle 6).
    ///
    /// Consensus-critical and consensus-breaking: this field is part of the
    /// transaction wire format and is bound to the resolved UTXO at block
    /// acceptance.
    pub pseudo_output_amount: u64,
}

impl ClsagRingInput {
    /// Create a new CLSAG ring signature input.
    ///
    /// # Arguments
    /// * `ring` - Ring of outputs (real + decoys), with real at `real_index`
    /// * `real_index` - Position of the real input in the ring
    /// * `onetime_private_key` - Private key for the real input
    /// * `amount` - Amount of the real input being spent. This becomes the
    ///   input's `pseudo_output_amount`: the CLSAG balance proof binds the real
    ///   ring member's committed amount to this value, and the
    ///   transaction-level balance check sums these across all inputs.
    /// * `message` - Message to sign (typically transaction signing hash)
    /// * `rng` - Random number generator
    ///
    /// Note: the per-input balance proof asserts `real_input_amount == amount`.
    /// The transaction balance equation `sum(amount) == outputs + fee` is
    /// enforced separately in [`Transaction::verify_ring_signatures`].
    pub fn new<R: CryptoRng>(
        ring: Vec<RingMember>,
        real_index: usize,
        onetime_private_key: &RistrettoPrivate,
        amount: u64,
        message: &[u8; 32],
        rng: &mut R,
    ) -> Result<Self, String> {
        if ring.len() < MIN_RING_SIZE {
            return Err(format!(
                "ring size {} is less than minimum {}",
                ring.len(),
                MIN_RING_SIZE
            ));
        }

        if real_index >= ring.len() {
            return Err("real_index out of bounds".to_string());
        }

        // Convert ring members to ReducedTxOut
        let reduced_ring: Result<Vec<ReducedTxOut>, _> =
            ring.iter().map(|m| m.to_reduced_tx_out()).collect();
        let reduced_ring = reduced_ring.map_err(|e| e.to_string())?;

        // Use trivial blinding (zero) since amounts are public
        let blinding = Scalar::ZERO;
        let output_blinding = Scalar::ZERO;

        // Sign with CLSAG
        let generator = generators(0);
        let clsag = Clsag::sign(
            message,
            &reduced_ring,
            real_index,
            onetime_private_key,
            amount,
            &blinding,
            &output_blinding,
            &generator,
            rng,
        )
        .map_err(|e| format!("CLSAG signing failed: {:?}", e))?;

        // Extract key images
        let key_image = *clsag.key_image.as_bytes();
        let commitment_key_image = *clsag.commitment_key_image.as_bytes();

        // Serialize the CLSAG signature (excluding key images, stored separately)
        let clsag_signature = Self::serialize_clsag(&clsag);

        Ok(Self {
            ring,
            key_image,
            commitment_key_image,
            clsag_signature,
            pseudo_output_amount: amount,
        })
    }

    /// Verify this CLSAG ring signature input against its own pseudo-output
    /// amount.
    ///
    /// The balance proof asserts that the real ring member's committed amount
    /// equals `self.pseudo_output_amount`. This does NOT check the
    /// transaction-level balance equation (`sum == outputs + fee`); that is
    /// enforced in [`Transaction::verify_ring_signatures`]. Nor does it bind
    /// the amount to a real UTXO; that binding is enforced at block acceptance
    /// (see `LedgerStore::verify_ring_members`).
    ///
    /// # Arguments
    /// * `message` - The message that was signed (transaction signing hash)
    ///
    /// # Returns
    /// `true` if the signature is valid, `false` otherwise.
    pub fn verify(&self, message: &[u8; 32]) -> bool {
        let pseudo_output_amount = self.pseudo_output_amount;
        // Parse key images
        let key_image = match KeyImage::try_from(&self.key_image[..]) {
            Ok(ki) => ki,
            Err(_) => return false,
        };
        let commitment_key_image = match KeyImage::try_from(&self.commitment_key_image[..]) {
            Ok(ki) => ki,
            Err(_) => return false,
        };

        // Deserialize the CLSAG signature
        let clsag = match Self::deserialize_clsag(
            &self.clsag_signature,
            self.ring.len(),
            key_image,
            commitment_key_image,
        ) {
            Some(c) => c,
            None => return false,
        };

        // Convert ring to ReducedTxOut
        let reduced_ring: Result<Vec<ReducedTxOut>, _> =
            self.ring.iter().map(|m| m.to_reduced_tx_out()).collect();
        let reduced_ring = match reduced_ring {
            Ok(r) => r,
            Err(_) => return false,
        };

        // Create output commitment (trivial - zero blinding) for THIS input's
        // own pseudo-output amount. The CLSAG proves the real ring member's
        // committed amount equals this value.
        let generator = generators(0);
        let output_commitment = generator.commit(Scalar::from(pseudo_output_amount), Scalar::ZERO);

        // Verify the CLSAG
        clsag
            .verify(message, &reduced_ring, &output_commitment.compress().into())
            .is_ok()
    }

    /// Get the key image bytes.
    pub fn key_image(&self) -> &[u8; 32] {
        &self.key_image
    }

    /// Get the commitment key image bytes.
    pub fn commitment_key_image(&self) -> &[u8; 32] {
        &self.commitment_key_image
    }

    /// Serialize CLSAG to bytes (excluding key images, stored separately).
    ///
    /// Format: c_zero (32 bytes) || responses (32 bytes * ring_size)
    fn serialize_clsag(clsag: &Clsag) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(32 + 32 * clsag.responses.len());

        // c_zero (32 bytes)
        bytes.extend_from_slice(clsag.c_zero.as_ref());

        // responses (32 bytes each) - CLSAG has 1 response per member (vs 2 for MLSAG)
        for response in &clsag.responses {
            bytes.extend_from_slice(response.as_ref());
        }

        bytes
    }

    /// Deserialize CLSAG from bytes.
    fn deserialize_clsag(
        bytes: &[u8],
        ring_size: usize,
        key_image: KeyImage,
        commitment_key_image: KeyImage,
    ) -> Option<Clsag> {
        // Expected size: 32 (c_zero) + 32 * ring_size (responses)
        // CLSAG has 1 response per member (vs 2 for MLSAG)
        let expected_size = 32 + 32 * ring_size;
        if bytes.len() != expected_size {
            return None;
        }

        // Parse c_zero
        let c_zero_bytes: [u8; 32] = bytes[0..32].try_into().ok()?;
        let c_zero = CurveScalar::try_from(&c_zero_bytes[..]).ok()?;

        // Parse responses
        let mut responses = Vec::with_capacity(ring_size);
        for i in 0..ring_size {
            let start = 32 + i * 32;
            let end = start + 32;
            let resp_bytes: [u8; 32] = bytes[start..end].try_into().ok()?;
            let resp = CurveScalar::try_from(&resp_bytes[..]).ok()?;
            responses.push(resp);
        }

        Some(Clsag {
            c_zero,
            responses,
            key_image,
            commitment_key_image,
        })
    }
}

// ============================================================================
// Transaction Inputs
// ============================================================================

/// Transaction inputs authorized with CLSAG ring signatures.
///
/// All transactions use CLSAG ring signatures for sender privacy.
/// CLSAG provides compact signatures (~700 bytes/input) with ring size 20.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxInputs(pub Vec<ClsagRingInput>);

impl TxInputs {
    /// Create new transaction inputs from CLSAG ring inputs.
    pub fn new(inputs: Vec<ClsagRingInput>) -> Self {
        Self(inputs)
    }

    /// Get the CLSAG inputs.
    pub fn clsag(&self) -> &[ClsagRingInput] {
        &self.0
    }

    /// Get the number of inputs.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Check if there are no inputs.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Get all key images (32-byte).
    pub fn key_images(&self) -> Vec<[u8; 32]> {
        self.0.iter().map(|ri| ri.key_image).collect()
    }
}

// ============================================================================
// Transaction
// ============================================================================

/// Marks a transaction as an explicit **demurrage-settlement** operation
/// (#831).
///
/// A settlement is the sanctioned — and only — wrap on-ramp for a
/// wealthy-cluster coin: it reclassifies the spent value down to
/// factor-1/background in exchange for **wrap eligibility** (the bridge, #822 /
/// #825), and in return pays the capitalized future demurrage the shed cluster
/// mass would otherwise owe (`bth_cluster_tax::demurrage_settlement_charge`
/// over `SETTLEMENT_HORIZON_BLOCKS`), folded into `fee` so it flows to the
/// redistribution lottery pool through the existing split (no new sink).
///
/// Consensus requires, when this is present, that every output of the
/// transaction carries a background (`ClusterTagVector::empty()`) tag and that
/// `settled_value == Σ output amounts`. The flag — not merely background output
/// tags — is what the bridge's `wrap_eligible` predicate binds to: a normal
/// spend-to-background is trivially tagged and is NOT wrap-eligible, so a
/// wealthy holder cannot bypass the capitalized charge by an ordinary spend.
///
/// The field is covered by both [`Transaction::hash`] and
/// [`Transaction::signing_hash`], so a settlement flag can neither be added nor
/// stripped without invalidating the signature.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettlementInfo {
    /// The reclassified value the settlement certifies as background. Equals
    /// the sum of the (all-background) output amounts; carried explicitly
    /// so it is covered by the tx digest + signature.
    pub settled_value: u64,
}

/// A transfer transaction (user-initiated, spending existing UTXOs).
///
/// This is the main transaction type for value transfers. Minting/coinbase
/// transactions are handled separately by `MintingTx` in block.rs.
///
/// # Privacy Model
///
/// All transactions are private by default:
/// - **Outputs**: Always use stealth addresses (recipient privacy)
/// - **Inputs**: Always use CLSAG ring signatures (sender privacy)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    /// Inputs being spent (CLSAG ring signatures)
    pub inputs: TxInputs,

    /// Outputs being created (always stealth-addressed)
    pub outputs: Vec<TxOutput>,

    /// Transaction fee in picocredits
    pub fee: u64,

    /// Block height when this tx was created (for replay protection)
    pub created_at_height: u64,

    /// Present iff this is an explicit demurrage-settlement transaction (#831),
    /// the bridge wrap on-ramp. `None` for an ordinary transfer. Covered by the
    /// tx hash and signing hash (cannot be added/stripped post-signature).
    #[serde(default)]
    pub settlement: Option<SettlementInfo>,
}

impl Transaction {
    /// Prepare a fee quote without exposing spend authorization or input key
    /// images. The encoded size, ordered rings and payment outputs are used
    /// by node pricing.
    pub fn into_fee_quote(mut self) -> Self {
        for input in &mut self.inputs.0 {
            input.key_image = [0; 32];
            input.commitment_key_image = [0; 32];
            input.clsag_signature.fill(0);
        }
        self
    }

    /// Create a new transaction with CLSAG ring signatures.
    ///
    /// Uses classical CLSAG ring signatures with ~700 bytes per input.
    pub fn new(
        inputs: Vec<ClsagRingInput>,
        outputs: Vec<TxOutput>,
        fee: u64,
        created_at_height: u64,
    ) -> Self {
        Self {
            inputs: TxInputs::new(inputs),
            outputs,
            fee,
            created_at_height,
            settlement: None,
        }
    }

    /// Create a demurrage-settlement transaction (#831): an explicit,
    /// consensus-recognized reclassification of the spent wealthy-cluster value
    /// to factor-1/background for wrap eligibility. `settled_value` MUST equal
    /// the sum of the (all-background) output amounts; consensus rejects a
    /// settlement whose outputs are not all background or whose `settled_value`
    /// disagrees with them. See [`SettlementInfo`].
    pub fn new_settlement(
        inputs: Vec<ClsagRingInput>,
        outputs: Vec<TxOutput>,
        fee: u64,
        created_at_height: u64,
        settled_value: u64,
    ) -> Self {
        Self {
            inputs: TxInputs::new(inputs),
            outputs,
            fee,
            created_at_height,
            settlement: Some(SettlementInfo { settled_value }),
        }
    }

    /// True iff this transaction is an explicit demurrage-settlement (#831).
    pub fn is_settlement(&self) -> bool {
        self.settlement.is_some()
    }

    /// Alias for new() for backward compatibility.
    pub fn new_clsag(
        inputs: Vec<ClsagRingInput>,
        outputs: Vec<TxOutput>,
        fee: u64,
        created_at_height: u64,
    ) -> Self {
        Self::new(inputs, outputs, fee, created_at_height)
    }

    /// Get all key images from ring inputs (for double-spend checking)
    pub fn key_images(&self) -> Vec<[u8; 32]> {
        self.inputs.key_images()
    }

    /// Estimate the size of this transaction in bytes.
    ///
    /// Uses typical sizes for each component:
    /// - CLSAG input: ~700 bytes (ring of 20 × 32-byte keys + signature)
    /// - Output: ~120 bytes (amount, target_key, public_key, optional memo)
    /// - Header: ~50 bytes (fee, created_at_height, etc.)
    pub fn estimate_size(&self) -> usize {
        const CLSAG_INPUT_SIZE: usize = 700;
        const OUTPUT_SIZE: usize = 120;
        const OUTPUT_MEMO_SIZE: usize = 66;
        const HEADER_SIZE: usize = 50;

        let input_size = self.inputs.len() * CLSAG_INPUT_SIZE;

        let output_size: usize = self
            .outputs
            .iter()
            .map(|o| OUTPUT_SIZE + if o.has_memo() { OUTPUT_MEMO_SIZE } else { 0 })
            .sum();

        HEADER_SIZE + input_size + output_size
    }

    /// Compute the transaction hash (transaction ID).
    ///
    /// Commits to every input key image and to **every field of every output**
    /// (#1638 / #1286 D0): amount, stealth keys, encrypted memo, cluster tags
    /// (entries and decay state) and the ML-KEM ciphertext, plus the fee,
    /// creation height and settlement marker. Ring signatures are not
    /// included. Before #1638 the ID omitted `e_memo`, `cluster_tags` and
    /// `kem_ciphertext`; there is no legacy mode — protocol-7.0.0 chains start
    /// from genesis under this single rule.
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();

        hasher.update(TX_HASH_DOMAIN);
        let inputs = self.inputs.clsag();
        hasher.update((inputs.len() as u64).to_le_bytes());
        for input in inputs {
            hasher.update(input.key_image);
        }
        self.hash_body(&mut hasher);
        hasher.finalize().into()
    }

    /// Compute the signing hash (excludes signatures for deterministic signing)
    ///
    /// This is the message every CLSAG input signs and every verifier checks.
    /// It commits to **every field of every output** (#1638 / #1286 D0) —
    /// amount, stealth keys, encrypted memo, cluster tags and ML-KEM
    /// ciphertext — plus the fee, creation height and settlement marker, so
    /// none of those can be altered without invalidating the signatures.
    /// There is deliberately no legacy/selectable rule: every producer (node
    /// wallet, botho-wallet and its stress signer, wasm-signer/web, mobile
    /// bridge, bridge service) signs through this one function.
    pub fn signing_hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(TX_SIGNING_DOMAIN);
        self.hash_body(&mut hasher);
        hasher.finalize().into()
    }

    /// Shared, self-delimiting transcript of the signed transaction body:
    /// output count, each complete output, fee, creation height, settlement.
    fn hash_body(&self, hasher: &mut Sha256) {
        hasher.update((self.outputs.len() as u64).to_le_bytes());
        for output in &self.outputs {
            hash_complete_output(hasher, output);
        }
        hasher.update(self.fee.to_le_bytes());
        hasher.update(self.created_at_height.to_le_bytes());
        // #831: bind the settlement marker + certified value so it cannot be
        // added/stripped without changing the hash. A `1` tag byte plus the
        // value distinguishes `Some(0)` from `None` unambiguously.
        match &self.settlement {
            Some(s) => {
                hasher.update([1u8]);
                hasher.update(s.settled_value.to_le_bytes());
            }
            None => hasher.update([0u8]),
        }
    }

    /// Get total output amount (excluding fee).
    ///
    /// Saturates to `u64::MAX` on overflow rather than wrapping — release
    /// builds set `overflow-checks = false`, so a plain `.sum()` would wrap
    /// silently. Consensus balance verification does NOT rely on this; it
    /// accumulates outputs with checked arithmetic in `verify_ring_signatures`
    /// and rejects overflowing transactions (audit #340). This accessor is for
    /// display/estimation callers, where saturation is the safe failure mode.
    pub fn total_output(&self) -> u64 {
        self.outputs
            .iter()
            .fold(0u64, |acc, o| acc.saturating_add(o.amount))
    }

    /// The structural rules that are CONSENSUS rules (protocol 10.0.0, #1684 /
    /// #1772, ADR 0014): at least one input, every ring at least
    /// [`MIN_RING_SIZE`] members, at least one and at most
    /// [`bth_transaction_types::MAX_OUTPUTS`] outputs, and no output below
    /// [`DUST_THRESHOLD`] (zero included).
    ///
    /// This one predicate is shared by mempool admission (through
    /// [`Self::is_valid_structure`]), SCP value validation
    /// (`TransactionValidator::validate_transfer_tx`) and block application
    /// (`validate_ordinary_body` / `verify_transfer_for_block`), so relay and
    /// consensus cannot drift. It is a pure function of the transaction, so it
    /// holds SCP's no-fork (tip-agnostic) invariant.
    ///
    /// `MIN_TX_FEE` is deliberately NOT checked here: it is relay policy, and
    /// the consensus fee rule is the size-based `consensus_fee_floor` (ADR
    /// 0014).
    pub fn check_consensus_structure(&self) -> Result<(), TransactionStructureError> {
        self.check_input_structure()?;
        self.check_output_structure()
    }

    /// Input half of [`Self::check_consensus_structure`]: non-empty inputs and
    /// every ring at least [`MIN_RING_SIZE`] members.
    fn check_input_structure(&self) -> Result<(), TransactionStructureError> {
        if self.inputs.is_empty() {
            return Err(TransactionStructureError::NoInputs);
        }
        for input in self.inputs.clsag() {
            if input.ring.len() < MIN_RING_SIZE {
                return Err(TransactionStructureError::InsufficientRingSize);
            }
        }
        Ok(())
    }

    /// Output half of [`Self::check_consensus_structure`]: between one and
    /// [`bth_transaction_types::MAX_OUTPUTS`] outputs, none zero or below
    /// [`DUST_THRESHOLD`].
    fn check_output_structure(&self) -> Result<(), TransactionStructureError> {
        if self.outputs.is_empty() {
            return Err(TransactionStructureError::NoOutputs);
        }
        // Per-transaction output cap (#1772). Mempool policy since Part A,
        // consensus since protocol 10.0.0 (#1684, Part B).
        if self.outputs.len() as u64 > bth_transaction_types::MAX_OUTPUTS {
            return Err(TransactionStructureError::TooManyOutputs {
                count: self.outputs.len(),
                max: bth_transaction_types::MAX_OUTPUTS,
            });
        }
        if self.outputs.iter().any(|o| o.amount == 0) {
            return Err(TransactionStructureError::ZeroAmountOutput);
        }
        // Check for dust outputs (below minimum threshold)
        if self.outputs.iter().any(|o| o.amount < DUST_THRESHOLD) {
            return Err(TransactionStructureError::DustOutput);
        }
        Ok(())
    }

    /// Check basic transaction validity for mempool admission (structure
    /// only, not signatures or UTXO existence).
    ///
    /// This is [`Self::check_consensus_structure`] plus two checks that are
    /// not part of it: duplicate key images within the transaction (enforced
    /// at block application by key-image recording) and the relay fee policy
    /// `fee >= MIN_TX_FEE` (relay policy only, ADR 0014). The error order is
    /// unchanged from before the split.
    pub fn is_valid_structure(&self) -> Result<(), TransactionStructureError> {
        self.check_input_structure()?;

        // Check for duplicate key images within this transaction
        // (double-spend attempt within a single tx)
        let key_images = self.key_images();
        let unique_count = key_images.iter().collect::<HashSet<_>>().len();
        if unique_count != key_images.len() {
            return Err(TransactionStructureError::DuplicateKeyImage);
        }

        self.check_output_structure()?;
        // Relay/mempool policy (ADR 0014): not a consensus rule. Block
        // validity prices fees with `consensus_fee_floor`.
        if self.fee < MIN_TX_FEE {
            return Err(TransactionStructureError::FeeBelowMinimum);
        }
        Ok(())
    }

    /// Verify all ring signatures in this transaction and the transaction-level
    /// balance equation.
    ///
    /// Two distinct checks are performed:
    ///
    /// 1. **Per-input CLSAG verification**: each input's ring signature is
    ///    verified against its own `pseudo_output_amount` (the value of the
    ///    real UTXO it spends). This proves ownership of one ring member and
    ///    binds that member's committed amount to the claimed pseudo-output
    ///    amount.
    /// 2. **Balance equation**: the sum of all per-input pseudo-output amounts
    ///    must equal `outputs + fee`. All arithmetic is exact integer (checked)
    ///    — there are no floating-point operations in this path, and any
    ///    overflow is treated as invalid.
    ///
    /// This replaces the previous (broken) model where every input was checked
    /// against the full `outputs + fee` total, which made any honest
    /// multi-input transaction fail (audit finding I4). Single-input
    /// transactions remain valid: the lone input's pseudo-output amount equals
    /// `outputs + fee`.
    ///
    /// Note: this does NOT bind a claimed pseudo-output amount to a real UTXO
    /// in the ledger — a producer could claim an inflated amount that still
    /// balances against fabricated outputs. That binding is enforced at block
    /// acceptance (`LedgerStore::verify_ring_members`), which requires each
    /// input's pseudo-output amount to match a resolved ring member's UTXO.
    pub fn verify_ring_signatures(&self) -> Result<(), &'static str> {
        let signing_hash = self.signing_hash();

        // 1. Per-input CLSAG verification against each input's own amount, and
        //    accumulate the input total with checked (exact integer) arithmetic.
        let mut input_total: u64 = 0;
        for input in self.inputs.clsag() {
            if !input.verify(&signing_hash) {
                return Err("Invalid CLSAG signature");
            }
            input_total = input_total
                .checked_add(input.pseudo_output_amount)
                .ok_or("Input amount sum overflow")?;
        }

        // 2. Balance equation: sum(inputs) == sum(outputs) + fee (exact). Accumulate
        //    the output sum with checked arithmetic — do NOT route through
        //    `total_output()`, whose internal sum would wrap silently in release
        //    (overflow-checks = false). An overflowing output sum must REJECT the
        //    transaction, never wrap: a wrapped output total could equal a small honest
        //    input total and let a tx mint outputs far exceeding its inputs
        //    (inflation). See audit finding #340.
        let mut output_total: u64 = 0;
        for output in &self.outputs {
            output_total = output_total
                .checked_add(output.amount)
                .ok_or("Output amount sum overflow")?;
        }
        output_total = output_total
            .checked_add(self.fee)
            .ok_or("Output amount sum overflow")?;

        if input_total != output_total {
            return Err("Transaction inputs do not balance outputs plus fee");
        }

        Ok(())
    }
}

/// Identifier for a UTXO (transaction hash + output index)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UtxoId {
    pub tx_hash: [u8; 32],
    pub output_index: u32,
}

impl UtxoId {
    pub fn new(tx_hash: [u8; 32], output_index: u32) -> Self {
        Self {
            tx_hash,
            output_index,
        }
    }

    /// Convert to bytes for storage
    pub fn to_bytes(&self) -> [u8; 36] {
        let mut bytes = [0u8; 36];
        bytes[0..32].copy_from_slice(&self.tx_hash);
        bytes[32..36].copy_from_slice(&self.output_index.to_le_bytes());
        bytes
    }

    /// Parse from bytes
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 36 {
            return None;
        }
        let tx_hash: [u8; 32] = bytes[0..32].try_into().ok()?;
        let output_index = u32::from_le_bytes(bytes[32..36].try_into().ok()?);
        Some(Self {
            tx_hash,
            output_index,
        })
    }
}

/// A stored UTXO with its output data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Utxo {
    pub id: UtxoId,
    pub output: TxOutput,
    /// Block height where this UTXO was created
    pub created_at: u64,
}

#[cfg(any(test, feature = "test-utils"))]
impl Transaction {
    /// Create a stub transaction for testing with a given fee.
    ///
    /// This creates an empty transaction (no inputs/outputs) with the specified
    /// fee. Used for testing fee-related logic like lottery validation.
    pub fn new_stub_with_fee(fee: u64) -> Self {
        Self {
            inputs: TxInputs::new(vec![]),
            outputs: vec![],
            fee,
            created_at_height: 0,
            settlement: None,
        }
    }
}

/// Domain separator for [`Transaction::hash`] (complete-output rule, #1638).
const TX_HASH_DOMAIN: &[u8] = b"botho-txid-complete-outputs-v2\0";
/// Domain separator for [`Transaction::signing_hash`] (complete-output rule,
/// #1638).
const TX_SIGNING_DOMAIN: &[u8] = b"botho-tx-clsag-complete-outputs-v2\0";

/// Stream every `TxOutput` field in declaration order with fixed-width LE
/// integers, raw fixed-size keys, a one-byte 0/1 tag for each `Option` and a
/// `u64` length prefix for every variable-length field, so the transcript is
/// unambiguous (no two distinct outputs share an encoding).
fn hash_complete_output(hasher: &mut Sha256, output: &TxOutput) {
    hasher.update(output.amount.to_le_bytes());
    hasher.update(output.target_key);
    hasher.update(output.public_key);
    hash_optional_bytes(
        hasher,
        output.e_memo.as_ref().map(|m| m.ciphertext.as_slice()),
    );
    hasher.update((output.cluster_tags.entries.len() as u64).to_le_bytes());
    for entry in &output.cluster_tags.entries {
        hasher.update(entry.cluster_id.0.to_le_bytes());
        hasher.update(entry.weight.to_le_bytes());
    }
    match &output.cluster_tags.decay_state {
        None => hasher.update([0u8]),
        Some(decay) => {
            hasher.update([1u8]);
            hasher.update(decay.last_decay_block.to_le_bytes());
            hasher.update(decay.decays_this_epoch.to_le_bytes());
            hasher.update(decay.epoch_start_block.to_le_bytes());
        }
    }
    hash_optional_bytes(hasher, output.kem_ciphertext.as_deref());
}

fn hash_optional_bytes(hasher: &mut Sha256, value: Option<&[u8]>) {
    match value {
        None => hasher.update([0u8]),
        Some(bytes) => {
            hasher.update([1u8]);
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
    }
}

#[cfg(test)]
mod complete_output_hash_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to create a test output with raw bytes (for structure tests)
    fn test_output(amount: u64, target: [u8; 32], public: [u8; 32]) -> TxOutput {
        TxOutput {
            amount,
            target_key: target,
            public_key: public,
            e_memo: None,
            cluster_tags: ClusterTagVector::empty(),
            kem_ciphertext: None,
        }
    }

    /// Default test amount that's above the dust threshold
    pub(crate) const TEST_AMOUNT: u64 = DUST_THRESHOLD * 10;

    /// #1674: the classical detector reports the change subaddress by its real
    /// index (`CHANGE_SUBADDRESS_INDEX`, u64::MAX - 1), so feeding that value
    /// straight into `recover_spend_key` yields the one-time key x with
    /// x·G = P and a stable key image. The old label `1` derived the key of
    /// subaddress 1, which fails x·G = P.
    #[test]
    fn classical_change_output_round_trips_to_a_spendable_key() {
        use bth_account_keys::{AccountKey, CHANGE_SUBADDRESS_INDEX};
        use rand::{rngs::StdRng, SeedableRng};

        let mut rng = StdRng::from_seed([74u8; 32]);
        let account = AccountKey::random(&mut rng);
        let stranger = AccountKey::random(&mut rng);

        for (subaddress, expect_index) in [
            (account.change_subaddress(), CHANGE_SUBADDRESS_INDEX),
            (account.default_subaddress(), 0),
        ] {
            let out = TxOutput::new(TEST_AMOUNT, &subaddress);
            assert!(out.kem_ciphertext.is_none(), "classical output");
            let index = out.belongs_to(&account).expect("owner detects output");
            assert_eq!(index, expect_index);
            assert_eq!(out.belongs_to(&stranger), None);

            let key = out
                .recover_spend_key(&account, index)
                .expect("owner recovers the one-time key");
            assert_eq!(
                RistrettoPublic::from(&key).to_bytes(),
                out.target_key,
                "x·G must equal the output target key"
            );
            // The key image is a function of x alone, so recovering twice
            // (as scan and spend do) yields the same image.
            let again = out.recover_spend_key(&account, index).unwrap();
            assert_eq!(KeyImage::from(&key), KeyImage::from(&again));
        }

        // The pre-#1674 label: subaddress 1 is not the change subaddress, so
        // its derived key does not open a change output.
        let change = TxOutput::new(TEST_AMOUNT, &account.change_subaddress());
        let wrong = change.recover_spend_key(&account, 1).unwrap();
        assert_ne!(RistrettoPublic::from(&wrong).to_bytes(), change.target_key);
    }

    /// A destination memo built from raw 64 bytes preserves them byte-for-byte
    /// in `memo_data()`, is not "unused", and survives an encrypt -> on-chain
    /// output -> `decrypt_memo` round-trip. This is the exact path a
    /// wallet-built bridge deposit uses to carry the order UUID for the
    /// watcher to match.
    #[test]
    fn destination_bytes_roundtrips_through_output_memo() {
        use bth_account_keys::AccountKey;
        use rand::{rngs::StdRng, SeedableRng};

        // A 64-byte order memo: first 16 bytes a UUID-like value, rest zero
        // (mirrors `BridgeOrder::generate_memo`).
        let mut order_memo = [0u8; 64];
        order_memo[..16].copy_from_slice(&[
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ]);

        let memo = MemoPayload::destination_bytes(&order_memo);
        assert!(!memo.is_unused(), "a destination memo must not be 'unused'");
        assert_eq!(memo.memo_type(), [0x02, 0x00], "destination memo type");
        assert_eq!(
            memo.memo_data(),
            &order_memo,
            "memo_data must equal the raw 64 order bytes byte-for-byte"
        );

        // Encrypt onto an output for a recipient and decrypt it back with the
        // recipient's view key — the exact read the watcher performs.
        let mut rng = StdRng::from_seed([37u8; 32]);
        let recipient = AccountKey::random(&mut rng);
        let out = TxOutput::new_with_memo(TEST_AMOUNT, &recipient.default_subaddress(), Some(memo));
        let decrypted = out
            .decrypt_memo(&recipient)
            .expect("recipient decrypts its own memo");
        assert_eq!(
            decrypted.memo_data(),
            &order_memo,
            "decrypted memo_data must recover the raw order bytes"
        );
    }

    /// Helper to create a minimal test ring member
    fn test_ring_member(id: u8) -> RingMember {
        RingMember {
            target_key: [id; 32],
            public_key: [id.wrapping_add(1); 32],
            commitment: [id.wrapping_add(2); 32],
        }
    }

    /// Helper to create a test CLSAG input with MIN_RING_SIZE members
    fn test_clsag_input(ring_id: u8) -> ClsagRingInput {
        let ring: Vec<RingMember> = (0..MIN_RING_SIZE)
            .map(|i| test_ring_member(ring_id.wrapping_add(i as u8)))
            .collect();
        ClsagRingInput {
            ring,
            key_image: [ring_id; 32],
            commitment_key_image: [ring_id.wrapping_add(100); 32],
            clsag_signature: vec![0u8; 32 + 32 * MIN_RING_SIZE], // Fake signature
            pseudo_output_amount: 0,
        }
    }

    #[test]
    fn test_utxo_id_roundtrip() {
        let id = UtxoId::new([1u8; 32], 42);
        let bytes = id.to_bytes();
        let recovered = UtxoId::from_bytes(&bytes).unwrap();
        assert_eq!(id, recovered);
    }

    #[test]
    fn test_transaction_hash_deterministic() {
        let tx = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        let hash1 = tx.hash();
        let hash2 = tx.hash();
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn test_signing_hash_changes_with_content() {
        let tx1 = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );

        let tx2 = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(TEST_AMOUNT * 2, [2u8; 32], [3u8; 32])], // Different amount
            MIN_TX_FEE,
            1,
        );

        // signing_hash should be different when content changes
        assert_ne!(tx1.signing_hash(), tx2.signing_hash());
    }

    #[test]
    fn test_transaction_is_valid_structure_no_inputs() {
        let tx = Transaction::new_clsag(
            vec![],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert!(tx.is_valid_structure().is_err());
    }

    #[test]
    fn test_transaction_is_valid_structure_no_outputs() {
        let tx = Transaction::new_clsag(vec![test_clsag_input(1)], vec![], MIN_TX_FEE, 1);
        assert!(tx.is_valid_structure().is_err());
    }

    #[test]
    fn test_transaction_is_valid_structure_valid() {
        let tx = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert!(tx.is_valid_structure().is_ok());
    }

    /// #1772 Part A: exactly `MAX_OUTPUTS` (16) outputs is accepted.
    #[test]
    fn test_transaction_max_outputs_accepted() {
        let n = bth_transaction_types::MAX_OUTPUTS as usize;
        let outputs = (0..n)
            .map(|i| test_output(TEST_AMOUNT, [i as u8; 32], [3u8; 32]))
            .collect();
        let tx = Transaction::new_clsag(vec![test_clsag_input(1)], outputs, MIN_TX_FEE, 1);
        assert_eq!(tx.outputs.len(), 16);
        assert!(tx.is_valid_structure().is_ok());
    }

    /// #1772 Part A: `MAX_OUTPUTS + 1` (17) outputs is rejected with a clear
    /// error naming the count and the limit.
    #[test]
    fn test_transaction_too_many_outputs_rejected() {
        let n = bth_transaction_types::MAX_OUTPUTS as usize + 1;
        let outputs = (0..n)
            .map(|i| test_output(TEST_AMOUNT, [i as u8; 32], [3u8; 32]))
            .collect();
        let tx = Transaction::new_clsag(vec![test_clsag_input(1)], outputs, MIN_TX_FEE, 1);
        let err = tx.is_valid_structure().unwrap_err();
        assert_eq!(
            err,
            TransactionStructureError::TooManyOutputs { count: 17, max: 16 }
        );
        assert_eq!(
            err.to_string(),
            "Transaction has 17 outputs, exceeding the maximum of 16 per transaction"
        );
    }

    #[test]
    fn test_transaction_dust_output_rejected() {
        // Output below dust threshold should be rejected
        let tx = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(DUST_THRESHOLD - 1, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert_eq!(
            tx.is_valid_structure().unwrap_err(),
            TransactionStructureError::DustOutput
        );
    }

    #[test]
    fn test_transaction_at_dust_threshold_accepted() {
        // Output exactly at dust threshold should be accepted
        let tx = Transaction::new_clsag(
            vec![test_clsag_input(1)],
            vec![test_output(DUST_THRESHOLD, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert!(tx.is_valid_structure().is_ok());
    }

    #[test]
    fn test_transaction_duplicate_key_images_rejected() {
        // Create two inputs with the same key image (simulated double-spend)
        let input1 = test_clsag_input(1);
        let mut input2 = test_clsag_input(2);
        // Force same key image on both inputs
        input2.key_image = input1.key_image;

        let tx = Transaction::new_clsag(
            vec![input1, input2],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert_eq!(
            tx.is_valid_structure().unwrap_err(),
            TransactionStructureError::DuplicateKeyImage
        );
    }

    #[test]
    fn test_transaction_unique_key_images_accepted() {
        // Two inputs with different key images should be valid
        let input1 = test_clsag_input(1);
        let input2 = test_clsag_input(2); // Different ring_id = different key image

        let tx = Transaction::new_clsag(
            vec![input1, input2],
            vec![test_output(TEST_AMOUNT, [2u8; 32], [3u8; 32])],
            MIN_TX_FEE,
            1,
        );
        assert!(tx.is_valid_structure().is_ok());
    }

    #[test]
    fn test_transaction_structure_error_display() {
        // Test that all error variants have meaningful display messages
        assert_eq!(
            format!("{}", TransactionStructureError::DuplicateKeyImage),
            "Transaction has duplicate key images"
        );
        assert_eq!(
            format!("{}", TransactionStructureError::NoInputs),
            "Transaction has no inputs"
        );
        assert_eq!(
            format!("{}", TransactionStructureError::NoOutputs),
            "Transaction has no outputs"
        );
        assert_eq!(
            format!("{}", TransactionStructureError::DustOutput),
            "Transaction has output below dust threshold"
        );
        assert_eq!(
            format!("{}", TransactionStructureError::InsufficientRingSize),
            "Ring size below minimum required"
        );
    }

    // ========================================================================
    // Multi-input balance verification tests (audit finding I4)
    //
    // These exercise the real CLSAG signing/verification path with actual
    // crypto keys, covering the per-input pseudo-output amount model and the
    // transaction-level balance equation `sum(inputs) == outputs + fee`.
    // ========================================================================

    /// Build a fully signed `ClsagRingInput` for a real input worth `amount`.
    ///
    /// The real input sits at a random index; the remaining ring members are
    /// independently-keyed decoys with valid curve points. This mirrors how a
    /// wallet constructs an input and lets us drive `verify` end-to-end.
    pub(crate) fn signed_clsag_input(amount: u64, message: &[u8; 32]) -> ClsagRingInput {
        use bth_crypto_keys::ReprBytes;
        use rand::RngExt;

        let mut rng = OsRng;

        // Real input: target_key = onetime_private * G.
        let onetime_private = RistrettoPrivate::from_random(&mut rng);
        let onetime_public = RistrettoPublic::from(&onetime_private);

        let real_member = RingMember {
            target_key: CompressedRistrettoPublic::from(&onetime_public)
                .to_bytes()
                .into(),
            public_key: CompressedRistrettoPublic::from(&RistrettoPublic::from(
                &RistrettoPrivate::from_random(&mut rng),
            ))
            .to_bytes()
            .into(),
            commitment: {
                let g = generators(0);
                g.commit(Scalar::from(amount), Scalar::ZERO)
                    .compress()
                    .to_bytes()
            },
        };

        // Decoys: valid but unrelated curve points.
        let mut ring: Vec<RingMember> = Vec::with_capacity(MIN_RING_SIZE);
        for _ in 0..(MIN_RING_SIZE - 1) {
            let decoy_target = RistrettoPublic::from(&RistrettoPrivate::from_random(&mut rng));
            let decoy_public = RistrettoPublic::from(&RistrettoPrivate::from_random(&mut rng));
            let decoy_amount: u64 = rng.random_range(1..1_000_000);
            let g = generators(0);
            ring.push(RingMember {
                target_key: CompressedRistrettoPublic::from(&decoy_target)
                    .to_bytes()
                    .into(),
                public_key: CompressedRistrettoPublic::from(&decoy_public)
                    .to_bytes()
                    .into(),
                commitment: g
                    .commit(Scalar::from(decoy_amount), Scalar::ZERO)
                    .compress()
                    .to_bytes(),
            });
        }

        // Insert the real member at a random position.
        let real_index = rng.random_range(0..MIN_RING_SIZE);
        ring.insert(real_index, real_member);

        ClsagRingInput::new(
            ring,
            real_index,
            &onetime_private,
            amount,
            message,
            &mut rng,
        )
        .expect("failed to sign CLSAG input")
    }

    /// Assemble a transaction whose inputs sum to `outputs + fee`.
    ///
    /// `input_amounts` are the per-input spent amounts; the outputs are a
    /// single recipient output plus an implicit balance — here we simply
    /// emit a single output equal to `sum(inputs) - fee` so the balance
    /// equation holds.
    fn balanced_tx(input_amounts: &[u64], fee: u64) -> Transaction {
        let total_input: u64 = input_amounts.iter().sum();
        let output_amount = total_input - fee;
        let outputs = vec![test_output(output_amount, [7u8; 32], [8u8; 32])];

        let preliminary = Transaction::new_clsag(Vec::new(), outputs.clone(), fee, 1);
        let signing_hash = preliminary.signing_hash();

        let inputs: Vec<ClsagRingInput> = input_amounts
            .iter()
            .map(|&amt| signed_clsag_input(amt, &signing_hash))
            .collect();

        Transaction::new_clsag(inputs, outputs, fee, 1)
    }

    #[test]
    fn test_single_input_balance_valid() {
        // Regression guard: single-input transactions must still validate.
        let tx = balanced_tx(&[TEST_AMOUNT + MIN_TX_FEE], MIN_TX_FEE);
        assert_eq!(tx.inputs.len(), 1);
        assert!(
            tx.verify_ring_signatures().is_ok(),
            "single-input balanced tx must verify"
        );
    }

    // ---- #831: the settlement marker is signature-covered ----

    /// The `settlement` flag must be covered by BOTH `hash()` and
    /// `signing_hash()`: adding or stripping it (or changing its certified
    /// value) changes both hashes, so it cannot be forged onto a signed tx nor
    /// stripped from one.
    #[test]
    fn settlement_flag_is_covered_by_tx_and_signing_hash() {
        let outputs = vec![test_output(TEST_AMOUNT, [7u8; 32], [8u8; 32])];
        let plain = Transaction::new_clsag(Vec::new(), outputs.clone(), MIN_TX_FEE, 1);
        let settled =
            Transaction::new_settlement(Vec::new(), outputs.clone(), MIN_TX_FEE, 1, TEST_AMOUNT);

        assert!(!plain.is_settlement());
        assert!(settled.is_settlement());

        // Both the full tx hash and the signing hash must differ.
        assert_ne!(
            plain.hash(),
            settled.hash(),
            "settlement flag must change the tx hash"
        );
        assert_ne!(
            plain.signing_hash(),
            settled.signing_hash(),
            "settlement flag must change the signing hash (so it is signature-covered)"
        );

        // Changing the certified value also changes the hashes.
        let settled_other =
            Transaction::new_settlement(Vec::new(), outputs, MIN_TX_FEE, 1, TEST_AMOUNT + 1);
        assert_ne!(settled.hash(), settled_other.hash());
        assert_ne!(settled.signing_hash(), settled_other.signing_hash());
    }

    /// `new_settlement` carries the certified value, and an ordinary transfer
    /// built via `new`/`new_clsag` is not a settlement.
    #[test]
    fn settlement_constructor_sets_flag_and_value() {
        let outputs = vec![test_output(TEST_AMOUNT, [7u8; 32], [8u8; 32])];
        let settled =
            Transaction::new_settlement(Vec::new(), outputs.clone(), MIN_TX_FEE, 1, TEST_AMOUNT);
        assert!(settled.is_settlement());
        assert_eq!(
            settled.settlement.as_ref().unwrap().settled_value,
            TEST_AMOUNT
        );

        let plain = Transaction::new_clsag(Vec::new(), outputs, MIN_TX_FEE, 1);
        assert!(!plain.is_settlement());
        assert!(plain.settlement.is_none());
    }

    #[test]
    fn test_two_input_balance_valid() {
        let tx = balanced_tx(&[TEST_AMOUNT, TEST_AMOUNT + MIN_TX_FEE], MIN_TX_FEE);
        assert_eq!(tx.inputs.len(), 2);
        assert!(
            tx.verify_ring_signatures().is_ok(),
            "honest 2-input balanced tx must verify"
        );
    }

    #[test]
    fn test_three_input_balance_valid() {
        let tx = balanced_tx(
            &[TEST_AMOUNT, TEST_AMOUNT * 2, TEST_AMOUNT * 3 + MIN_TX_FEE],
            MIN_TX_FEE,
        );
        assert_eq!(tx.inputs.len(), 3);
        assert!(
            tx.verify_ring_signatures().is_ok(),
            "honest 3-input balanced tx must verify"
        );
    }

    #[test]
    fn test_unbalanced_multi_input_rejected() {
        // Construct a transaction whose inputs are each correctly signed over
        // the real signing hash, but whose per-input amounts sum to MORE than
        // outputs + fee. Every CLSAG signature verifies; the balance equation
        // must reject the transaction (would otherwise destroy value / be
        // unbalanced).
        let outputs = vec![test_output(TEST_AMOUNT, [7u8; 32], [8u8; 32])];
        let fee = MIN_TX_FEE;

        let preliminary = Transaction::new_clsag(Vec::new(), outputs.clone(), fee, 1);
        let signing_hash = preliminary.signing_hash();

        // outputs + fee == TEST_AMOUNT + MIN_TX_FEE, but inputs sum to
        // 2 * TEST_AMOUNT + MIN_TX_FEE — an extra TEST_AMOUNT conjured up.
        let inputs = vec![
            signed_clsag_input(TEST_AMOUNT, &signing_hash),
            signed_clsag_input(TEST_AMOUNT + MIN_TX_FEE, &signing_hash),
        ];
        let tx = Transaction::new_clsag(inputs, outputs, fee, 1);

        assert_eq!(
            tx.verify_ring_signatures(),
            Err("Transaction inputs do not balance outputs plus fee"),
            "unbalanced multi-input tx must be rejected"
        );
    }

    #[test]
    fn test_tampered_pseudo_output_amount_rejected() {
        // If a producer claims a per-input amount different from what was
        // signed, the CLSAG balance proof for that input must fail.
        let mut tx = balanced_tx(&[TEST_AMOUNT, TEST_AMOUNT + MIN_TX_FEE], MIN_TX_FEE);
        tx.inputs.0[0].pseudo_output_amount += 1;

        assert_eq!(
            tx.verify_ring_signatures(),
            Err("Invalid CLSAG signature"),
            "claimed per-input amount not matching the signed amount must be rejected"
        );
    }

    #[test]
    fn test_output_sum_overflow_rejected() {
        // Audit #340 (found by fuzz_multi_input_balance): outputs whose amounts
        // sum past u64::MAX must be REJECTED, never wrapped. With
        // overflow-checks=false in release, an unchecked output sum would wrap
        // to a small value, equal a small honest input total, and let the tx
        // mint outputs vastly exceeding its inputs (inflation).
        let big = u64::MAX / 2 + 1; // two of these overflow u64
        let outputs = vec![
            test_output(big, [7u8; 32], [8u8; 32]),
            test_output(big, [9u8; 32], [10u8; 32]),
        ];
        // One validly-signed input so CLSAG verification passes and execution
        // reaches the output-sum/balance step.
        let preliminary = Transaction::new_clsag(Vec::new(), outputs.clone(), 0, 1);
        let signing_hash = preliminary.signing_hash();
        let input = signed_clsag_input(1_000, &signing_hash);
        let tx = Transaction::new_clsag(vec![input], outputs, 0, 1);

        assert_eq!(
            tx.verify_ring_signatures(),
            Err("Output amount sum overflow"),
            "outputs summing past u64::MAX must be rejected, not wrapped"
        );
    }

    #[test]
    fn test_total_output_saturates_not_wraps() {
        // total_output() must saturate, never wrap (audit #340).
        let big = u64::MAX / 2 + 1;
        let tx = Transaction::new_clsag(
            Vec::new(),
            vec![
                test_output(big, [1u8; 32], [2u8; 32]),
                test_output(big, [3u8; 32], [4u8; 32]),
            ],
            0,
            1,
        );
        assert_eq!(
            tx.total_output(),
            u64::MAX,
            "total_output must saturate to u64::MAX, not wrap to a small value"
        );
    }

    // ------------------------------------------------------------------
    // Fuzz-harness wiring sanity check (issue #337, fuzz_multi_input_balance).
    //
    // NOT a substitute for the libfuzzer run (CI-deferred: cargo-fuzz cannot
    // run on the macOS dev host). Confirms the harness invariant — that an
    // `Ok` from verify_ring_signatures implies the exact u128 balance
    // equation — holds on a balanced (valid) tx and that an unbalanced
    // (malformed) tx is rejected, exercising the same construction path the
    // fuzz target uses (public ClsagRingInput/TxOutput fields).
    // ------------------------------------------------------------------
    #[test]
    fn fuzz_wiring_multi_input_balance_invariant() {
        // Valid: a balanced 2-input tx verifies, and Ok implies the u128
        // balance equation the harness asserts.
        let tx = balanced_tx(&[TEST_AMOUNT, TEST_AMOUNT + MIN_TX_FEE], MIN_TX_FEE);
        let result = tx.verify_ring_signatures();
        let input_sum: u128 = tx
            .inputs
            .clsag()
            .iter()
            .map(|i| i.pseudo_output_amount as u128)
            .sum();
        let output_sum: u128 = tx.outputs.iter().map(|o| o.amount as u128).sum();
        if result.is_ok() {
            assert_eq!(
                input_sum,
                output_sum + tx.fee as u128,
                "Ok result must satisfy the exact balance equation"
            );
        }

        // Malformed: a structurally-decodable tx with mismatched sums must
        // never be accepted. We build it the way the fuzzer does — directly
        // setting the public amount fields — with a zero-input tx so the
        // signature loop is skipped and the balance check is reached.
        let bogus_output = TxOutput {
            amount: 1_000,
            target_key: [0u8; 32],
            public_key: [0u8; 32],
            e_memo: None,
            cluster_tags: Default::default(),
            kem_ciphertext: None,
        };
        let unbalanced = Transaction::new_clsag(Vec::new(), vec![bogus_output], 7, 1);
        assert!(
            unbalanced.verify_ring_signatures().is_err(),
            "zero-input tx with nonzero outputs must not balance (0 != 1007)"
        );
    }
}

// ============================================================================
// Hybrid ML-KEM-768 stealth envelope tests (issue #954, whitepaper §4.2)
// ============================================================================
#[cfg(all(test, feature = "pq"))]
mod pq_tests {
    use super::*;
    use bth_crypto_pq::{MlKem768KeyPair, ML_KEM_768_CIPHERTEXT_BYTES};
    use rand::{rngs::StdRng, SeedableRng};

    // A deterministic (account, ML-KEM keypair) recipient for tests.
    fn recipient(seed: u8) -> (AccountKey, MlKem768KeyPair) {
        let mut rng = StdRng::from_seed([seed; 32]);
        let account = AccountKey::random(&mut rng);
        let kem_keypair = MlKem768KeyPair::from_seed(&[seed ^ 0x5A; 32]);
        (account, kem_keypair)
    }

    #[test]
    fn hybrid_output_carries_ml_kem_ciphertext() {
        let (account, kem) = recipient(1);
        let out = TxOutput::new_hybrid(
            1_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            0,
            None,
            ClusterTagVector::empty(),
        );
        let ct = out
            .kem_ciphertext
            .as_ref()
            .expect("hybrid output has ciphertext");
        assert_eq!(
            ct.len(),
            ML_KEM_768_CIPHERTEXT_BYTES,
            "ciphertext must be exactly 1,088 bytes"
        );
    }

    #[test]
    fn hybrid_roundtrip_send_scan_spend() {
        let (account, kem) = recipient(2);
        let output_index = 4u32;
        let out = TxOutput::new_hybrid(
            42_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            output_index,
            None,
            ClusterTagVector::empty(),
        );

        // Scan: the recipient detects ownership at the default subaddress.
        let idx = out
            .belongs_to_hybrid(&account, &kem, output_index)
            .expect("recipient must detect the hybrid output");
        assert_eq!(idx, 0);

        // Spend: the recovered one-time private key regenerates target_key.
        let spend_key = out
            .recover_spend_key_hybrid(&account, &kem, idx, output_index)
            .expect("recipient must recover the one-time spend key");
        assert_eq!(
            RistrettoPublic::from(&spend_key).to_bytes(),
            out.target_key,
            "onetime_private_key * G must equal the output target_key"
        );
    }

    #[test]
    fn hybrid_detects_change_subaddress() {
        let (account, kem) = recipient(3);
        let out = TxOutput::new_hybrid(
            7_000_000,
            &account.change_subaddress(),
            kem.public_key(),
            0,
            None,
            ClusterTagVector::empty(),
        );
        assert_eq!(
            out.belongs_to_hybrid(&account, &kem, 0),
            Some(bth_account_keys::CHANGE_SUBADDRESS_INDEX)
        );
    }

    #[test]
    fn hybrid_wrong_ml_kem_key_cannot_detect() {
        // The ML-KEM secret is load-bearing: a party with the correct classical
        // view key but the WRONG ML-KEM key cannot detect the output.
        let (account, kem) = recipient(4);
        let wrong_kem = MlKem768KeyPair::from_seed(&[0xEE; 32]);
        let out = TxOutput::new_hybrid(
            5_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            0,
            None,
            ClusterTagVector::empty(),
        );
        assert_eq!(
            out.belongs_to_hybrid(&account, &wrong_kem, 0),
            None,
            "wrong ML-KEM key must not detect the output"
        );
    }

    #[test]
    fn hybrid_classical_only_scan_cannot_detect() {
        // The classical detector (belongs_to) uses only the DH secret and must
        // NOT recognise a hybrid output — proving the classical secret alone is
        // insufficient to link the output.
        let (account, kem) = recipient(5);
        let out = TxOutput::new_hybrid(
            9_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            0,
            None,
            ClusterTagVector::empty(),
        );
        assert_eq!(
            out.belongs_to(&account),
            None,
            "classical-only scan must not detect a hybrid output"
        );
    }

    #[test]
    fn hybrid_wrong_output_index_cannot_detect() {
        let (account, kem) = recipient(6);
        let out = TxOutput::new_hybrid(
            3_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            2,
            None,
            ClusterTagVector::empty(),
        );
        // Correct keys, wrong index => no detection (index is domain-separating).
        assert_eq!(out.belongs_to_hybrid(&account, &kem, 3), None);
        assert_eq!(out.belongs_to_hybrid(&account, &kem, 2), Some(0));
    }

    #[test]
    fn hybrid_output_serialization_roundtrips() {
        let (account, kem) = recipient(7);
        let out = TxOutput::new_hybrid(
            11_000_000,
            &account.default_subaddress(),
            kem.public_key(),
            1,
            Some(MemoPayload::destination("pq-envelope")),
            ClusterTagVector::empty(),
        );

        let json = serde_json::to_string(&out).expect("serialize");
        let restored: TxOutput = serde_json::from_str(&json).expect("deserialize");

        assert_eq!(out, restored, "TxOutput must serde round-trip");
        assert_eq!(out.kem_ciphertext, restored.kem_ciphertext);
        // The restored output is still spendable by the recipient.
        assert_eq!(restored.belongs_to_hybrid(&account, &kem, 1), Some(0));
    }

    #[test]
    fn hybrid_deterministic_with_fixed_parts() {
        // Same ephemeral key + same (ciphertext, secret) => identical output.
        let (account, _kem) = recipient(8);
        let mut rng = StdRng::from_seed([9u8; 32]);
        let tx_private_key = RistrettoPrivate::from_random(&mut rng);
        let ct = [0x7Cu8; ML_KEM_768_CIPHERTEXT_BYTES];
        let secret = [0x3Du8; 32];

        let a = TxOutput::new_hybrid_with_parts(
            1_234_567,
            &account.default_subaddress(),
            &tx_private_key,
            &ct,
            &secret,
            0,
            None,
            ClusterTagVector::empty(),
        );
        let b = TxOutput::new_hybrid_with_parts(
            1_234_567,
            &account.default_subaddress(),
            &tx_private_key,
            &ct,
            &secret,
            0,
            None,
            ClusterTagVector::empty(),
        );
        assert_eq!(
            a, b,
            "hybrid construction must be deterministic in its inputs"
        );
    }

    #[test]
    fn hybrid_ciphertext_bound_into_output_id() {
        let (account, kem) = recipient(10);
        let mut out = TxOutput::new_hybrid(
            2_500_000,
            &account.default_subaddress(),
            kem.public_key(),
            0,
            None,
            ClusterTagVector::empty(),
        );
        let id_with_ct = out.id();
        out.kem_ciphertext = None;
        let id_without_ct = out.id();
        assert_ne!(
            id_with_ct, id_without_ct,
            "the ML-KEM ciphertext must be bound into the output id"
        );
    }

    // The send-path constructor reads the ML-KEM key PUBLISHED in the
    // recipient's address (rather than taking it as a separate argument),
    // encapsulates to it, and produces a spendable hybrid output.
    #[test]
    fn new_hybrid_to_address_reads_published_kem_key() {
        let (account, kem) = recipient(20);
        // A v2 address that publishes the recipient's ML-KEM-768 key.
        let addr = account
            .default_subaddress()
            .with_pq_keys(kem.public_key().as_bytes().to_vec(), Vec::new());

        let output_index = 2u32;
        let out = TxOutput::new_hybrid_to_address(
            3_000_000,
            &addr,
            output_index,
            None,
            ClusterTagVector::empty(),
        )
        .expect("address publishes a valid ML-KEM key");

        // Carries a 1,088-byte ML-KEM ciphertext.
        assert_eq!(
            out.kem_ciphertext.as_ref().map(|c| c.len()),
            Some(ML_KEM_768_CIPHERTEXT_BYTES),
            "send-path output must carry a 1088-byte ciphertext"
        );

        // Recipient decapsulates, detects ownership, and recovers the one-time
        // spend key whose public point equals the output target_key.
        let idx = out
            .belongs_to_hybrid(&account, &kem, output_index)
            .expect("recipient detects the send-path output");
        let spend_key = out
            .recover_spend_key_hybrid(&account, &kem, idx, output_index)
            .expect("recipient recovers the one-time spend key");
        assert_eq!(
            RistrettoPublic::from(&spend_key).to_bytes(),
            out.target_key,
            "recovered one-time key must regenerate the output target_key"
        );
    }

    // On the 6.0.0 chain every address is v2. A classical-only (KEM-less)
    // address must fail loudly rather than silently emit a KEM-less output.
    #[test]
    fn new_hybrid_to_address_rejects_kem_less_address() {
        let (account, _kem) = recipient(21);
        let addr = account.default_subaddress();
        assert!(
            addr.kem_public_key().is_empty(),
            "fixture address must be classical-only"
        );

        let err =
            TxOutput::new_hybrid_to_address(1_000_000, &addr, 0, None, ClusterTagVector::empty())
                .expect_err("a KEM-less address must be rejected");
        assert_eq!(err, HybridOutputError::MissingKemPublicKey);
    }
}
