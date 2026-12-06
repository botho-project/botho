//! The header fields covered by a confidential externalization certificate.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CT1_BLOCK_VERSION: u32 = 0x43540101;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionHeader {
    /// Block version
    pub version: u32,

    /// Hash of the previous block (32 bytes)
    pub prev_block_hash: [u8; 32],

    /// Merkle root of transactions (32 bytes)
    pub tx_root: [u8; 32],

    /// Block timestamp (unix seconds)
    pub timestamp: u64,

    /// Block height
    pub height: u64,

    /// Minting difficulty target
    pub difficulty: u64,

    /// PoW nonce (the minting solution)
    pub nonce: u64,

    /// Minter's view public key
    pub minter_view_key: [u8; 32],

    /// Minter's spend public key
    pub minter_spend_key: [u8; 32],
}

impl DecisionHeader {
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(self.version.to_le_bytes());
        hasher.update(self.prev_block_hash);
        hasher.update(self.tx_root);
        hasher.update(self.timestamp.to_le_bytes());
        hasher.update(self.height.to_le_bytes());
        hasher.update(self.difficulty.to_le_bytes());
        hasher.update(self.nonce.to_le_bytes());
        hasher.update(self.minter_view_key);
        hasher.update(self.minter_spend_key);
        hasher.finalize().into()
    }
}
