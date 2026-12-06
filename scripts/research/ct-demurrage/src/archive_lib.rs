//! Offline verifier for the first-epoch CT1 rehearsal format.
//! The proof harness exercises the same implementation with signing and fixture
//! generation.

#[cfg(not(test))]
include!("lib.rs");
#[cfg(not(test))]
pub use proof_experiment::combined::ownership::wallet_transfer::archive::{
    check_funding_records, coinbase_references, committed_key_images, funding_height,
    is_settled_transfer, payment_epoch, settled_references, transaction_id, verify_at_ledger,
    verify_coinbase_transfer, verify_settled_transfer, ArchiveOutput, CoinbaseRecord, LedgerAnchor,
    SettledRecord, VerifiedArchive, VerifiedTransfer, MAX_FUNDING_RECORDS, MIN_FUNDING_RECORDS,
    ORIGIN_EPOCH_BLOCKS,
};

#[cfg(all(not(test), feature = "wallet-prover"))]
pub use proof_experiment::combined::ownership::wallet_transfer::archive::{
    prepare_wallet_payment, sign_wallet_payment, wallet_input_charge, wallet_quote,
    PreparedWalletPayment, WalletInput, WalletPayment,
};

#[cfg(all(not(test), feature = "wallet-scan"))]
mod wallet_history;
#[cfg(all(not(test), feature = "wallet-scan"))]
pub use wallet_history::WalletHistory;

#[cfg(all(not(test), feature = "wallet-rpc"))]
pub mod wallet_funding;

#[cfg(feature = "wallet-network")]
pub fn network_magic(network: bth_address_codec::Network) -> u32 {
    u32::from_le_bytes(chain_network(network).magic_bytes())
}

#[cfg(feature = "wallet-network")]
pub fn chain_network(network: bth_address_codec::Network) -> bth_transaction_types::Network {
    match network {
        bth_address_codec::Network::Mainnet => bth_transaction_types::Network::Mainnet,
        bth_address_codec::Network::Testnet => bth_transaction_types::Network::Testnet,
    }
}
