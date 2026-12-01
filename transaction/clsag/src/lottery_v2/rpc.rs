//! Public lottery derivation fields served by the node RPC.
use serde::{Deserialize, Serialize};

/// Serialized public derivation data for one lottery award.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LotteryContext {
    /// Context wire version. Only [`super::CONTEXT_VERSION`] is accepted.
    pub version: u8,
    /// Original derivation index `j` of the lineage's first output.
    pub base_index: u32,
    /// Cumulative tweak scalar `T`: 64 lowercase hex characters, a canonical
    /// nonzero Ristretto scalar.
    pub tweak: String,
    /// Award ordinal within the paying block.
    pub ordinal: u32,
    /// Height of the paying block.
    pub height: u64,
}

impl LotteryContext {
    /// The crypto context, if this row is a well-formed V2 payout context.
    ///
    /// Rejects other versions, non-lowercase or wrong-length hex, a
    /// noncanonical scalar and the zero tweak. Callers obtain block membership
    /// and provenance from their trusted node.
    pub fn derivation(&self) -> Option<super::Context> {
        if self.version != super::CONTEXT_VERSION
            || self.tweak.len() != 64
            || !self
                .tweak
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let tweak: [u8; 32] = hex::decode(&self.tweak).ok()?.try_into().ok()?;
        // The shared semantic rule (version, zero and non-canonical tweak,
        // #1667); the lowercase-hex syntax above is required on the RPC wire.
        super::payout_context(self.version, self.base_index, tweak).ok()
    }
}

/// Cryptographic derivation index of an ordinary or coinbase RPC output.
pub fn crypto_output_index(index: u32, coinbase: bool, explicit: Option<u32>) -> Option<u32> {
    if coinbase {
        if index != u32::MAX || explicit.is_some_and(|value| value != 0) {
            return None;
        }
        Some(0)
    } else if index == u32::MAX || explicit.is_some_and(|value| value != index) {
        None
    } else {
        Some(index)
    }
}

/// How one RPC row's one-time key was derived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputDerivation {
    /// Ordinary or coinbase output, or a legacy (context-less) lottery
    /// receipt, derived directly at `index`.
    Direct { index: u32 },
    /// V2 lottery payout: derived at `context.base_index` with `context.tweak`.
    LotteryV2 { context: super::Context },
}
