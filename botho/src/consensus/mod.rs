// Copyright (c) 2024 Botho Foundation

//! SCP consensus integration for Botho.
//!
//! This module provides:
//! - ConsensusValue: The value type for SCP (transaction hashes)
//! - ConsensusService: Manages SCP node and message handling
//! - TransactionValidator: Separate validation for minting vs transfer
//!   transactions
//! - BlockBuilder: Constructs blocks from externalized consensus values
//! - Integration with gossip for SCP message propagation

mod block_builder;
#[cfg(feature = "ct1-audit")]
pub mod ct;
pub mod lottery;
mod service;
mod validation;
mod value;

pub use block_builder::{is_future_dated, BlockBuildError, BlockBuilder, BuiltBlock, MAX_TX_AGE};
pub use lottery::{
    draw_lottery_winners, draw_lottery_winners_seeded, lottery_seed_v2, split_fees,
    utxo_to_candidate, validate_block_lottery, validate_lottery_output_bindings,
    verify_lottery_result, BlockLotteryResult, LotteryFeeConfig, LotteryStats,
    LotteryValidationError, LOTTERY_SEED_V2_DOMAIN,
};
pub use service::{
    ledger_transfer_slot_check, ConsensusConfig, ConsensusEvent, ConsensusService,
    QuorumGateSnapshot, ScpMessage, ScpSlotSnapshot, SlotLedger, SlotParent, TransferSlotCheck,
    TransferSlotVerdict, SLOT_STALL_THRESHOLD_MULTIPLIER,
};
pub(crate) use validation::{check_kem_ciphertext, MAX_FUTURE_TIMESTAMP_SECS};
pub use validation::{BatchValidationResult, TransactionValidator, ValidationError};
#[cfg(test)]
pub(crate) use validation::{KEM_CIPHERTEXT_ENFORCED, ML_KEM_768_CIPHERTEXT_BYTES};
pub use value::{ConsensusValue, ConsensusValueHash};
