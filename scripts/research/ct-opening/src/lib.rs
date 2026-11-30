//! Inactive CT1 ordinary output prototype. The caller supplies authenticated
//! chain context.
#![forbid(unsafe_code)]

use bth_crypto_keys::RistrettoPublic;
use zeroize::{Zeroize, ZeroizeOnDrop};

mod boxes;
mod wire;
pub use boxes::{open, recover_spend, seal, ViewScanner};
pub use wire::Output;

/// The selected network, parent-ledger origin registry and output's position in
/// the body.
pub struct Context<'a> {
    pub network: u32,
    pub genesis: [u8; 32],
    pub index: u32,
    pub bridge_domains: &'a [[u8; 32]],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub origin: [u8; 41],
    pub weight: u32,
}

/// Private recovered data. A wallet must separately authenticate this output in
/// the ledger.
#[derive(Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub struct Opening {
    pub amount: u64,
    pub blinding: [u8; 32],
    pub memo: Option<[u8; 66]>,
}

impl Opening {
    /// Return the authenticated destination payload for an application that
    /// expects type 0200.
    pub fn destination_memo(&self) -> Option<&[u8; 64]> {
        let memo = self.memo.as_ref()?;
        if memo[..2] != [2, 0] {
            return None;
        }
        memo[2..].try_into().ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidRecord,
    InvalidOpening,
}

fn point(bytes: &[u8; 32], allow_identity: bool) -> Result<RistrettoPublic, Error> {
    let p = RistrettoPublic::try_from(bytes).map_err(|_| Error::InvalidRecord)?;
    if (!allow_identity && *bytes == [0; 32]) || p.to_bytes() != *bytes {
        return Err(Error::InvalidRecord);
    }
    Ok(p)
}
