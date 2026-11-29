//! Offline verifier for the first-epoch CT1 rehearsal format.
//! The proof harness exercises the same implementation with signing and fixture
//! generation.

#[cfg(not(test))]
include!("lib.rs");
#[cfg(not(test))]
pub use proof_experiment::combined::ownership::wallet_transfer::archive::{
    coinbase_references, funding_height, verify_at_ledger, verify_coinbase_transfer, ArchiveOutput,
    CoinbaseRecord, LedgerAnchor, VerifiedArchive, VerifiedTransfer, ORIGIN_EPOCH_BLOCKS,
};
