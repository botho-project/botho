//! CLI command implementations.
//!
//! These modules implement the user-facing CLI commands and legitimately
//! use stdout for output.

pub mod address;
pub(crate) mod apply_queue;
pub mod balance;
mod consensus_failure;
pub mod init;
pub mod operator;
pub mod pending;
pub mod run;
pub mod send;
pub mod snapshot;
pub mod status;

/// Format a ledger amount or aggregate supply in BTH with all twelve decimals.
fn format_bth(picocredits: impl Into<u128>) -> String {
    let value = picocredits.into();
    let unit = u128::from(bth_transaction_types::constants::BTH_TO_PICOCREDITS);
    format!("{}.{:012} BTH", value / unit, value % unit)
}
