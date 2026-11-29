//! Offline verifier for the first-epoch CT1 rehearsal format.
//! The proof harness exercises the same implementation with signing and fixture
//! generation.

#[cfg(not(test))]
include!("lib.rs");
#[cfg(not(test))]
pub use proof_experiment::combined::ownership::wallet_transfer::archive::{
    coinbase_references, funding_height, is_settled_transfer, payment_epoch, settled_references,
    verify_at_ledger, verify_coinbase_transfer, verify_settled_transfer, ArchiveOutput,
    CoinbaseRecord, LedgerAnchor, SettledRecord, VerifiedArchive, VerifiedTransfer,
    ORIGIN_EPOCH_BLOCKS,
};
