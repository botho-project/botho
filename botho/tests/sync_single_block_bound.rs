// Copyright (c) 2024 Botho Foundation

#![deny(warnings, clippy::all)]

//! Executable qualification and enforcement proofs for the `/botho/sync/1.0.0`
//! single-block fit invariant under Option A (issue #2065).
//!
//! Protocol `10.0.0` requires every consensus-valid single `Block` to fit
//! strictly inside one `/botho/sync/1.0.0` `SyncResponse::Blocks` frame
//! (`< MAX_RESPONSE_SIZE = 10 * 1024 * 1024` bytes) with zero sync wire-format
//! change:
//!
//! - `Ledger::add_block` (`ValidationReads::validate_ordinary_header`) enforces
//!   `bincode::serialized_size(block) <= MAX_SYNC1_SINGLE_BLOCK_BYTES`
//!   (`10,485,746` bytes == `MAX_RESPONSE_SIZE - 1 - 13`).
//! - `TransactionValidator::validate_transfer_tx` and ledger transaction
//!   validation (`validate_ordinary_body` + `verify_transfer_for_block`)
//!   enforce `bincode::serialized_size(tx) <= MAX_TRANSACTION_SIZE` (`102,400`
//!   bytes == `100 KiB`) and `e_memo.ciphertext.len() == ENCRYPTED_MEMO_SIZE`
//!   (`66` bytes).
//! - `ConsensusService::combine_values` (SCP `combine_fn`) and single-validator
//!   proposal selection deterministically cap regular transfers per block at
//!   `MAX_CONSENSUS_TRANSFERS_PER_BLOCK` (`99`), bounding every SCP-decided
//!   block to `<= 6,353 + 99 * 102,400 = 10,143,953` bytes (`SyncResponse` `<=
//!   10,143,966 < 10,485,760` bytes, `341,794` bytes of safety margin).
//!
//! This suite proves constructively:
//! 1. [`wire_size_formulas_and_option_a_single_block_invariant`] ties
//!    closed-form `bincode` byte equations to live production structs and
//!    constants and proves the `<= 10,143,966 < 10,485,760` SCP bound and `<=
//!    10,485,759 < 10,485,760` ledger bound.
//! 2. [`consensus_and_ledger_reject_oversized_tx_and_invalid_encrypted_memo`]
//!    commits an exact `102,400`-byte (`MAX_TRANSACTION_SIZE`) signed transfer
//!    and proves deterministic rejection of a `102,401`-byte (`+1` B) signed
//!    transfer and `0`/`65`/`67`-byte `EncryptedMemo`s across both SCP
//!    intrinsic validation and `Ledger::add_block`.
//! 3. [`exact_sync1_single_block_ceiling_accepted_and_plus_one_byte_rejected`]
//!    constructs two 100%-transaction-valid, V2-lottery-sealed (`4` awards)
//!    blocks differing by `1` byte right at `MAX_SYNC1_SINGLE_BLOCK_BYTES`
//!    (`10,485,746` B vs `10,485,747` B): the `10,485,746`-B block commits on
//!    an archive ledger, is served as a 1-block batch by
//!    `SyncResponse::from_ledger_blocks` (`bounded_blocks`), round-trips
//!    `SyncCodec` (`10,485,759 == MAX_RESPONSE_SIZE - 1`), and syncs cleanly to
//!    a follower replica via `ChainSyncManager`, whereas the `10,485,747`-B
//!    block is deterministically rejected by `Ledger::add_block`.
//! 4. [`multi_validator_scp_quorum_truncates_5x100_max_transfers_to_99_and_syncs_cleanly`]
//!    merges `5 x 100 = 500` distinct valid `102,400`-byte max-sized transfers
//!    across a 5-validator SCP quorum, proves deterministic truncation to the
//!    `99` highest-fee-priority transfers in canonical order, commits the
//!    resulting `10,143,953`-byte block (`4` V2 lottery awards), serves it via
//!    `bounded_blocks` + `SyncCodec` (`10,143,966 < MAX_RESPONSE_SIZE`), and
//!    syncs a follower replica ledger to `SyncState::Synced`.
//! 5. [`ct1_candidate_block_and_archive_bounds`] (under `--features ct1`)
//!    verifies `CT1` `CandidateBlock::encode`/`decode` bounds.

use std::{io, sync::Arc, time::Duration};

use botho::{
    block::{calculate_block_reward, Block, BlockLotterySummary, LotteryOutput, MintingTx},
    consensus::{
        BlockBuilder, ConsensusConfig, ConsensusEvent, ConsensusService, ConsensusValue,
        TransactionValidator, ValidationError,
    },
    ledger::{ChainState, Ledger, LedgerError, TransferBlockCheck, UtxoSnapshot},
    mempool::Mempool,
    network::{
        BatchApplyOutcome, ChainSyncManager, SyncAction, SyncCodec, SyncRequestKind, SyncResponse,
        SyncState, MAX_RESPONSE_SIZE, PROTOCOL_VERSION,
    },
    transaction::{
        lottery_v2::{CANDIDATE_MAX_AWARDS, KEM_BYTES},
        ClsagRingInput, EncryptedMemo, RingMember, SettlementInfo, Transaction, TxOutput, Utxo,
        UtxoId, DUST_THRESHOLD, ENCRYPTED_MEMO_SIZE, MIN_RING_SIZE,
    },
    wallet::Wallet,
};
use bth_consensus_scp::{QuorumSet, QuorumSetMember};
use bth_consensus_scp_types::test_utils::test_node_id;
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_transaction_types::{
    constants::{
        BTH_TO_PICOCREDITS, MAX_CONSENSUS_TRANSFERS_PER_BLOCK, MAX_SYNC1_SINGLE_BLOCK_BYTES,
    },
    ClusterId, ClusterTagVector, MAX_BLOCK_SIZE, MAX_CLUSTER_TAGS, MAX_INPUTS, MAX_OUTPUTS,
    MAX_SCP_MESSAGE_SIZE, MAX_TRANSACTIONS_PER_BLOCK, MAX_TRANSACTION_SIZE, MIN_STORED_WEIGHT,
    RING_SIZE, TAG_WEIGHT_SCALE,
};
use bth_util_from_random::FromRandom;
use futures::io::Cursor;
use libp2p::{request_response::Codec, PeerId, StreamProtocol};
use rand::SeedableRng;
use rand_chacha::ChaCha20Rng;

// ============================================================================
// Closed-form bincode wire-size formulas derived from production struct types
// ============================================================================

/// `SyncResponse::Blocks { blocks, has_more }` fixed bincode envelope:
/// 4 B enum variant tag (`1u32`) + 8 B `Vec<Block>` length (`u64`) + 1 B
/// `has_more` (`bool`).
const SYNC1_BLOCKS_ENVELOPE_BYTES: u64 = 4 + 8 + 1;

/// `BlockHeader`: `u32` (4) + 2 x `[u8; 32]` (64) + 4 x `u64` (32) +
/// 2 x `[u8; 32]` (64) = 164 bytes.
const BLOCK_HEADER_BYTES: u64 = 4 + 32 + 32 + 8 + 8 + 8 + 8 + 32 + 32;

/// `Some(vec![0u8; KEM_BYTES])`: 1 B `Option::Some` + 8 B `Vec` len + 1,088 B.
const HYBRID_KEM_OPTION_BYTES: u64 = 1 + 8 + KEM_BYTES as u64;

/// Post-genesis `MintingTx` under Protocol 10 (`KEM_CIPHERTEXT_ENFORCED`):
/// 2 x `u64` (16) + 4 x `[u8; 32]` (128) + `Some([u8; 1088])` (1,097) +
/// `[u8; 32]` (32) + 3 x `u64` (24) = 1,297 bytes.
const HYBRID_MINTING_TX_BYTES: u64 = 8 + 8 + 32 * 4 + HYBRID_KEM_OPTION_BYTES + 32 + 8 * 3;

/// Hybrid `LotteryOutput`: `[u8; 32]` (32) + `u32` (4) + `u64` (8) +
/// 2 x `[u8; 32]` (64) + `Some([u8; 1088])` (1,097) = 1,205 bytes.
const HYBRID_LOTTERY_OUTPUT_BYTES: u64 = 32 + 4 + 8 + 32 + 32 + HYBRID_KEM_OPTION_BYTES;

/// `BlockLotterySummary`: 3 x `u64` (24) + `[u8; 32]` (32) = 56 bytes.
const LOTTERY_SUMMARY_BYTES: u64 = 8 * 3 + 32;

/// Non-transaction `Block` bytes with `L` hybrid `LotteryOutput` awards:
/// header (164) + minting_tx (1,297) + `transactions` len (8) +
/// `lottery_outputs` (`8 + 1,205 * L`) + lottery_summary (56).
const fn block_non_tx_bytes(lottery_awards: usize) -> u64 {
    BLOCK_HEADER_BYTES
        + HYBRID_MINTING_TX_BYTES
        + 8
        + (8 + lottery_awards as u64 * HYBRID_LOTTERY_OUTPUT_BYTES)
        + LOTTERY_SUMMARY_BYTES
}

/// Exact bincode size of one `ClsagRingInput` with `ring_size` members:
/// `ring` (`8 + 96 * R`) + `key_image` (32) + `commitment_key_image` (32) +
/// `clsag_signature` (`8 + 32 + 32 * R`) + `pseudo_output_amount` (8)
/// = `120 + 128 * R`.
const fn clsag_input_bytes(ring_size: usize) -> u64 {
    120 + 128 * ring_size as u64
}

/// Exact bincode size of one hybrid `TxOutput`.
const fn hybrid_output_bytes(
    memo_len: Option<usize>,
    cluster_tag_count: usize,
    has_decay_state: bool,
) -> u64 {
    let memo_bytes = match memo_len {
        None => 1,
        Some(len) => 1 + 8 + len as u64,
    };
    let decay_bytes = if has_decay_state { 1 + (8 + 4 + 8) } else { 1 };
    let tags_bytes = 8 + 12 * cluster_tag_count as u64 + decay_bytes;
    8 + 32 + 32 + memo_bytes + tags_bytes + HYBRID_KEM_OPTION_BYTES
}

/// Exact bincode size of one ordinary (or settlement) `Transaction`.
const fn tx_bytes(
    input_count: usize,
    ring_size: usize,
    output_count: usize,
    per_output_bytes: u64,
    is_settlement: bool,
) -> u64 {
    let settlement_bytes = if is_settlement { 1 + 8 } else { 1 };
    let envelope = 8 + 8 + 8 + 8 + settlement_bytes;
    envelope
        + input_count as u64 * clsag_input_bytes(ring_size)
        + output_count as u64 * per_output_bytes
}

// ============================================================================
// Deterministic fixture builders (real keys, real CLSAG, real RandomX PoW)
// ============================================================================

const SEEDED_HEIGHT: u64 = 1_000;
const SEEDED_UTXO_CREATED_AT: u64 = 100; // age 901 at height 1,001: mature (>= 720) & within 10,000 window
const UTXO_AMOUNT: u64 = 25 * BTH_TO_PICOCREDITS;
const TX_FEE: u64 = BTH_TO_PICOCREDITS;

/// Exact parameters for a consensus-valid `102,400`-byte
/// (`MAX_TRANSACTION_SIZE`) 1-input transfer:
/// `33 + (120 + 128 * 629) + 15 * 1,371 + 15 * 74 + 3 * 20 = 102,400` bytes.
const MAX_VALID_TX_RING_SIZE: usize = 629;
const MAX_VALID_TX_OUTPUTS: usize = 15;
const MAX_VALID_TX_MEMOS: usize = 15;
const MAX_VALID_TX_DECAYS: usize = 3;

/// Exact parameters for a `102,401`-byte (`MAX_TRANSACTION_SIZE + 1`) 1-input
/// transfer (every structural, 66-B memo, cluster-tag, and CLSAG rule valid,
/// rejected solely by the `MAX_TRANSACTION_SIZE` consensus cap):
/// `33 + (120 + 128 * 616) + 16 * 1,371 + 16 * 74 + 14 * 20 = 102,401` bytes.
const OVER_TX_RING_SIZE: usize = 616;
const OVER_TX_OUTPUTS: usize = 16;
const OVER_TX_MEMOS: usize = 16;
const OVER_TX_DECAYS: usize = 14;

fn deterministic_keypair(seed_tag: u64, index: usize) -> (RistrettoPrivate, RistrettoPublic) {
    let mut seed = [0u8; 32];
    seed[..8].copy_from_slice(&seed_tag.to_le_bytes());
    seed[8..16].copy_from_slice(&(index as u64).to_le_bytes());
    let mut rng = ChaCha20Rng::from_seed(seed);
    let secret = RistrettoPrivate::from_random(&mut rng);
    let public = RistrettoPublic::from(&secret);
    (secret, public)
}

/// A valid `MAX_CLUSTER_TAGS`-entry (16-entry) `ClusterTagVector` satisfying
/// `ClusterTagVector::is_valid`: unique cluster IDs, sorted descending by
/// weight, each `>= MIN_STORED_WEIGHT`, total `<= TAG_WEIGHT_SCALE`.
fn max_valid_cluster_tags(with_decay_state: bool) -> ClusterTagVector {
    let weight = 50_000u32;
    assert!(weight >= MIN_STORED_WEIGHT);
    assert!(weight as usize * MAX_CLUSTER_TAGS <= TAG_WEIGHT_SCALE as usize);
    let pairs: Vec<(ClusterId, u32)> = (0..MAX_CLUSTER_TAGS)
        .map(|i| (ClusterId((i as u64) + 1), weight))
        .collect();
    let tags = if with_decay_state {
        ClusterTagVector::from_pairs_at_block(&pairs, SEEDED_HEIGHT)
    } else {
        ClusterTagVector::from_pairs(&pairs)
    };
    assert_eq!(tags.entries.len(), MAX_CLUSTER_TAGS);
    assert_eq!(tags.decay_state.is_some(), with_decay_state);
    assert!(tags.is_valid(), "16-entry cluster tags must satisfy Rule 1");
    tags
}

fn test_wallet() -> Wallet {
    let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
    Wallet::from_mnemonic(mnemonic).expect("deterministic test wallet")
}

struct SeededPool {
    secrets: Vec<RistrettoPrivate>,
    ring_members: Vec<RingMember>,
    snapshot: UtxoSnapshot,
}

impl SeededPool {
    fn new(utxo_count: usize, cluster_tags: ClusterTagVector) -> Self {
        assert!(utxo_count >= MIN_RING_SIZE);
        let mut utxos = Vec::with_capacity(utxo_count);
        let mut secrets = Vec::with_capacity(utxo_count);
        let mut ring_members = Vec::with_capacity(utxo_count);

        for i in 0..utxo_count {
            let (spend_priv, target_pub) = deterministic_keypair(0xA11CE, i);
            let (_, eph_pub) = deterministic_keypair(0xEF01, i);
            let mut tx_hash = [0u8; 32];
            tx_hash[..8].copy_from_slice(&((i as u64) + 1).to_le_bytes());
            let output = TxOutput {
                amount: UTXO_AMOUNT,
                target_key: target_pub.to_bytes(),
                public_key: eph_pub.to_bytes(),
                e_memo: None,
                cluster_tags: cluster_tags.clone(),
                kem_ciphertext: Some(vec![0x42; KEM_BYTES]),
            };
            ring_members.push(RingMember::from_output(&output));
            utxos.push(Utxo {
                id: UtxoId::new(tx_hash, 0),
                output,
                created_at: SEEDED_UTXO_CREATED_AT,
            });
            secrets.push(spend_priv);
        }

        let state = ChainState {
            height: SEEDED_HEIGHT,
            difficulty: u64::MAX,
            total_mined: (utxo_count as u128) * (UTXO_AMOUNT as u128),
            ..ChainState::default()
        };
        let snapshot = UtxoSnapshot::new(SEEDED_HEIGHT, [0x11; 32], state, utxos, vec![], vec![])
            .expect("build fixture snapshot");

        Self {
            secrets,
            ring_members,
            snapshot,
        }
    }

    fn open_ledger(&self) -> (tempfile::TempDir, Ledger) {
        let dir = tempfile::tempdir().expect("create temp ledger dir");
        let ledger = Ledger::open(dir.path()).expect("open ledger");
        ledger
            .seed_fixture_snapshot_unvalidated(&self.snapshot)
            .expect("seed fixture snapshot");
        (dir, ledger)
    }
}

/// Mine `count` deterministic, distinct valid hybrid `MintingTx` solutions
/// extending `ledger`'s current tip.
fn mine_distinct_minting_txs_for_tip(
    ledger: &Ledger,
    wallet: &Wallet,
    count: usize,
) -> Vec<MintingTx> {
    let state = ledger.get_chain_state().expect("read chain state");
    let height = state.height + 1;
    let reward = calculate_block_reward(height, state.total_mined);
    let timestamp = state.fast_chain_timestamp();
    let addr = wallet.quantum_safe_address();
    let minter_view_key = addr.view_public_key().to_bytes();
    let minter_spend_key = addr.spend_public_key().to_bytes();
    let mut next_nonce = 0u64;
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let (_, target_pub) = deterministic_keypair(0xCAFE_0001, idx);
        let (_, eph_pub) = deterministic_keypair(0xCAFE_0002, idx);
        let mut minting_tx = MintingTx {
            block_height: height,
            reward,
            minter_view_key,
            minter_spend_key,
            target_key: target_pub.to_bytes(),
            public_key: eph_pub.to_bytes(),
            kem_ciphertext: Some(vec![0x33u8.wrapping_add(idx as u8); KEM_BYTES]),
            prev_block_hash: state.tip_hash,
            difficulty: state.difficulty,
            nonce: next_nonce,
            timestamp,
        };
        while !minting_tx.verify_pow() {
            minting_tx.nonce += 1;
        }
        next_nonce = minting_tx.nonce + 1;
        TransactionValidator::validate_minting_tx_intrinsic(&minting_tx)
            .expect("mined coinbase must pass SCP intrinsic validation");
        out.push(minting_tx);
    }
    out
}

fn mine_minting_tx_for_tip(ledger: &Ledger, wallet: &Wallet) -> MintingTx {
    mine_distinct_minting_txs_for_tip(ledger, wallet, 1)
        .into_iter()
        .next()
        .unwrap()
}

/// Build `output_count` deterministic hybrid outputs for `tx_ordinal`, giving
/// the first `memo_count` outputs a `memo_len`-byte `EncryptedMemo` and the
/// first `decay_count` outputs `tags_with_decay` (remaining outputs get
/// `tags_without_decay`).
#[allow(clippy::too_many_arguments)]
fn build_outputs(
    tx_ordinal: usize,
    total_in: u64,
    fee: u64,
    output_count: usize,
    memo_count: usize,
    memo_len: usize,
    decay_count: usize,
    tags_without_decay: &ClusterTagVector,
    tags_with_decay: &ClusterTagVector,
) -> Vec<TxOutput> {
    assert!(memo_count <= output_count);
    assert!(decay_count <= output_count);
    let distributable = total_in - fee;
    let per_out = distributable / (output_count as u64);
    assert!(per_out >= DUST_THRESHOLD);
    let remainder = distributable - per_out * (output_count as u64 - 1);

    let mut outputs = Vec::with_capacity(output_count);
    for out_idx in 0..output_count {
        let key_idx = tx_ordinal * 32 + out_idx;
        let (_, target_pub) = deterministic_keypair(0xB0B0, key_idx);
        let (_, eph_pub) = deterministic_keypair(0xC0C0, key_idx);
        let e_memo = (out_idx < memo_count).then(|| EncryptedMemo {
            ciphertext: vec![0x5A; memo_len],
        });
        let cluster_tags = if out_idx < decay_count {
            tags_with_decay.clone()
        } else {
            tags_without_decay.clone()
        };
        outputs.push(TxOutput {
            amount: if out_idx + 1 == output_count {
                remainder
            } else {
                per_out
            },
            target_key: target_pub.to_bytes(),
            public_key: eph_pub.to_bytes(),
            e_memo,
            cluster_tags,
            kem_ciphertext: Some(vec![0x7E; KEM_BYTES]),
        });
    }
    outputs
}

/// Sign a multi-input, multi-output CLSAG transaction with configurable ring
/// size `ring_size`, `fee`, memo count/length, and decay count.
#[allow(clippy::too_many_arguments)]
fn sign_transfer_custom(
    pool: &SeededPool,
    tx_ordinal: usize,
    first_input: usize,
    input_count: usize,
    ring_size: usize,
    fee: u64,
    output_count: usize,
    memo_count: usize,
    memo_len: usize,
    decay_count: usize,
    tags_without_decay: &ClusterTagVector,
    tags_with_decay: &ClusterTagVector,
) -> Transaction {
    assert!(ring_size >= MIN_RING_SIZE);
    assert!(pool.ring_members.len() >= ring_size + input_count);
    let total_in = (input_count as u64) * UTXO_AMOUNT;
    let outputs = build_outputs(
        tx_ordinal,
        total_in,
        fee,
        output_count,
        memo_count,
        memo_len,
        decay_count,
        tags_without_decay,
        tags_with_decay,
    );

    let signing_hash =
        Transaction::new_clsag(Vec::new(), outputs.clone(), fee, SEEDED_HEIGHT).signing_hash();

    let total_pool = pool.ring_members.len();
    let mut inputs = Vec::with_capacity(input_count);
    for local_idx in 0..input_count {
        let real_global = first_input + local_idx;
        let real_pos = local_idx % ring_size;
        let mut ring = Vec::with_capacity(ring_size);
        let mut cursor = (real_global + 1) % total_pool;
        for pos in 0..ring_size {
            if pos == real_pos {
                ring.push(pool.ring_members[real_global].clone());
            } else {
                if cursor == real_global {
                    cursor = (cursor + 1) % total_pool;
                }
                ring.push(pool.ring_members[cursor].clone());
                cursor = (cursor + 1) % total_pool;
            }
        }

        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&(tx_ordinal as u64).to_le_bytes());
        seed[8..16].copy_from_slice(&(local_idx as u64).to_le_bytes());
        let mut rng = ChaCha20Rng::from_seed(seed);

        let input = ClsagRingInput::new(
            ring,
            real_pos,
            &pool.secrets[real_global],
            UTXO_AMOUNT,
            &signing_hash,
            &mut rng,
        )
        .expect("CLSAG signing must succeed");
        inputs.push(input);
    }

    Transaction::new_clsag(inputs, outputs, fee, SEEDED_HEIGHT)
}

/// Sign a standard ring-20 transfer where all outputs share the same memo and
/// cluster-tag shape.
fn sign_transfer(
    pool: &SeededPool,
    tx_ordinal: usize,
    first_input: usize,
    input_count: usize,
    output_count: usize,
    memo_len: Option<usize>,
    output_tags: &ClusterTagVector,
) -> Transaction {
    let (memo_count, raw_memo_len) = match memo_len {
        Some(len) => (output_count, len),
        None => (0, ENCRYPTED_MEMO_SIZE),
    };
    sign_transfer_custom(
        pool,
        tx_ordinal,
        first_input,
        input_count,
        MIN_RING_SIZE,
        TX_FEE,
        output_count,
        memo_count,
        raw_memo_len,
        output_count,
        output_tags,
        output_tags,
    )
}

/// Construct a structurally consensus-valid `102,400`-byte
/// (`MAX_TRANSACTION_SIZE`) transfer without paying for `R=629` EC scalar
/// multiplications on losing SCP nominations that are truncated out before
/// block commit. Passes `TransactionValidator::validate_transfer_tx` and has
/// exact wire length `102,400` B.
fn build_intrinsic_valid_max_tx(
    pool: &SeededPool,
    tx_ordinal: usize,
    fee: u64,
    tags_no_decay: &ClusterTagVector,
    tags_decay: &ClusterTagVector,
) -> Transaction {
    let outputs = build_outputs(
        tx_ordinal,
        UTXO_AMOUNT,
        fee,
        MAX_VALID_TX_OUTPUTS,
        MAX_VALID_TX_MEMOS,
        ENCRYPTED_MEMO_SIZE,
        MAX_VALID_TX_DECAYS,
        tags_no_decay,
        tags_decay,
    );
    let ring = pool.ring_members[..MAX_VALID_TX_RING_SIZE].to_vec();
    let mut key_image = [0u8; 32];
    key_image[..8].copy_from_slice(&(tx_ordinal as u64).to_le_bytes());
    key_image[31] = 0xA5;
    let mut commitment_key_image = key_image;
    commitment_key_image[31] = 0x5A;
    let input = ClsagRingInput {
        ring,
        key_image,
        commitment_key_image,
        clsag_signature: vec![0x11; 32 + 32 * MAX_VALID_TX_RING_SIZE],
        pseudo_output_amount: UTXO_AMOUNT,
    };
    Transaction::new_clsag(vec![input], outputs, fee, SEEDED_HEIGHT)
}

/// Round-trip a `SyncResponse` through the production `SyncCodec`
/// (`write_response` -> `read_response`), returning the wire byte count and the
/// receiver's decode verdict.
fn sync1_codec_roundtrip(response: SyncResponse) -> (usize, io::Result<SyncResponse>) {
    futures::executor::block_on(async move {
        let protocol = StreamProtocol::new("/botho/sync/1.0.0");
        let mut writer_codec = SyncCodec::default();
        let mut wire = Vec::new();
        writer_codec
            .write_response(&protocol, &mut wire, response)
            .await
            .expect("SyncCodec::write_response serializes response");
        let wire_len = wire.len();
        let mut reader_codec = SyncCodec::default();
        let mut cursor = Cursor::new(wire);
        let decoded = reader_codec.read_response(&protocol, &mut cursor).await;
        (wire_len, decoded)
    })
}

/// Sync one committed block at `SEEDED_HEIGHT + 1` from `archive` onto
/// `replica` through `SyncResponse::from_ledger_blocks` (`bounded_blocks`),
/// `SyncCodec` (`write_response` -> `read_response`), and `ChainSyncManager`,
/// asserting the exact response wire size and final `SyncState::Synced` state.
fn assert_archive_to_follower_sync_succeeds(
    archive: &Ledger,
    replica: &Ledger,
    expected_response_bytes: u64,
) {
    let peer = PeerId::random();
    let archive_state = archive.get_chain_state().unwrap();
    let replica_start = replica.get_chain_state().unwrap().height;
    assert_eq!(archive_state.height, replica_start + 1);

    let mut manager = ChainSyncManager::new(replica_start);
    manager.on_status(peer, archive_state.height, archive_state.tip_hash);

    let Some(SyncAction::RequestBlocks {
        peer: req_peer,
        start_height,
        count,
    }) = manager.tick(&[peer])
    else {
        panic!("expected ChainSyncManager to request catch-up blocks");
    };
    assert_eq!(req_peer, peer);
    assert_eq!(start_height, replica_start + 1);
    let token = manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height });

    // Archive builds batch via production `bounded_blocks`.
    let archive_reply = SyncResponse::from_ledger_blocks(archive, start_height, count);
    assert_eq!(
        bincode::serialized_size(&archive_reply).unwrap(),
        expected_response_bytes
    );
    assert!(expected_response_bytes < MAX_RESPONSE_SIZE);

    // Wire round-trip through production `SyncCodec` (bounded `io.take` reader).
    let (wire_len, decoded) = sync1_codec_roundtrip(archive_reply);
    assert_eq!(wire_len as u64, expected_response_bytes);
    let decoded_resp =
        decoded.expect("SyncCodec::read_response must accept valid single-block response");
    assert!(manager.accept_reply(Some(token), &decoded_resp));
    let SyncResponse::Blocks { blocks, has_more } = decoded_resp else {
        panic!("expected SyncResponse::Blocks from archive");
    };
    assert_eq!(blocks.len(), 1);
    assert!(!has_more);

    // Follower state machine accepts & commits the synced block.
    let Some(SyncAction::AddBlocks(to_apply)) = manager.on_blocks(&peer, blocks, has_more) else {
        panic!("expected SyncAction::AddBlocks");
    };
    assert_eq!(to_apply.len(), 1);
    for blk in &to_apply {
        replica
            .add_block(blk)
            .expect("syncing follower replica commits block");
    }
    let new_replica_state = replica.get_chain_state().unwrap();
    manager.on_blocks_applied(&peer, BatchApplyOutcome::Applied);
    manager.on_blocks_added(new_replica_state.height);

    assert!(manager.is_synced(), "follower must reach SyncState::Synced");
    assert_eq!(manager.state(), &SyncState::Synced);
    assert_eq!(new_replica_state.height, archive_state.height);
    assert_eq!(new_replica_state.tip_hash, archive_state.tip_hash);
}

// ============================================================================
// Tests
// ============================================================================

#[test]
fn wire_size_formulas_and_option_a_single_block_invariant() {
    assert_eq!(PROTOCOL_VERSION, "10.0.0");
    assert_eq!(MAX_RESPONSE_SIZE, 10 * 1024 * 1024);
    assert_eq!(MAX_BLOCK_SIZE, 20 * 1024 * 1024);
    assert_eq!(MAX_SYNC1_SINGLE_BLOCK_BYTES, 10_485_746);
    assert_eq!(MAX_TRANSACTION_SIZE, 100 * 1024);
    assert_eq!(MAX_CONSENSUS_TRANSFERS_PER_BLOCK, 99);
    assert_eq!(
        ConsensusConfig::default().max_txs_per_slot,
        1 + MAX_CONSENSUS_TRANSFERS_PER_BLOCK
    );
    assert_eq!(MAX_TRANSACTIONS_PER_BLOCK, 5_000);
    assert_eq!(MIN_RING_SIZE, 20);
    assert_eq!(RING_SIZE, 20);
    assert_eq!(MAX_INPUTS, 16);
    assert_eq!(MAX_OUTPUTS, 16);
    assert_eq!(MAX_CLUSTER_TAGS, 16);
    assert_eq!(ENCRYPTED_MEMO_SIZE, 66);
    assert_eq!(CANDIDATE_MAX_AWARDS, 4);
    assert_eq!(KEM_BYTES, 1_088);
    #[cfg(feature = "pq")]
    assert_eq!(bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES, KEM_BYTES);

    // 1. SyncResponse::Blocks envelope = 13 bytes; max single-block bincode size on
    //    sync/1 = 10,485,746 bytes.
    let empty_envelope = bincode::serialized_size(&SyncResponse::Blocks {
        blocks: Vec::new(),
        has_more: false,
    })
    .unwrap();
    assert_eq!(empty_envelope, SYNC1_BLOCKS_ENVELOPE_BYTES);
    assert_eq!(SYNC1_BLOCKS_ENVELOPE_BYTES, 13);
    assert_eq!(
        MAX_SYNC1_SINGLE_BLOCK_BYTES + SYNC1_BLOCKS_ENVELOPE_BYTES,
        MAX_RESPONSE_SIZE - 1
    );

    // 2. Fixed & non-transaction Block components.
    let genesis = Block::genesis();
    assert_eq!(
        bincode::serialized_size(&genesis.header).unwrap(),
        BLOCK_HEADER_BYTES
    );
    assert_eq!(BLOCK_HEADER_BYTES, 164);
    assert_eq!(bincode::serialized_size(&genesis.minting_tx).unwrap(), 201);

    let wallet = test_wallet();
    let hybrid_mint = MintingTx::new(
        1,
        50 * BTH_TO_PICOCREDITS,
        &wallet.quantum_safe_address(),
        [0u8; 32],
        u64::MAX,
        1_700_000_000,
    );
    assert_eq!(
        bincode::serialized_size(&hybrid_mint).unwrap(),
        HYBRID_MINTING_TX_BYTES
    );
    assert_eq!(HYBRID_MINTING_TX_BYTES, 1_297);

    let sample_lottery_output = LotteryOutput {
        winner_tx_hash: [1u8; 32],
        winner_output_index: 0,
        payout: BTH_TO_PICOCREDITS,
        target_key: [2u8; 32],
        public_key: [3u8; 32],
        kem_ciphertext: Some(vec![4u8; KEM_BYTES]),
    };
    assert_eq!(
        bincode::serialized_size(&sample_lottery_output).unwrap(),
        HYBRID_LOTTERY_OUTPUT_BYTES
    );
    assert_eq!(HYBRID_LOTTERY_OUTPUT_BYTES, 1_205);
    assert_eq!(
        bincode::serialized_size(&BlockLotterySummary::default()).unwrap(),
        LOTTERY_SUMMARY_BYTES
    );
    assert_eq!(LOTTERY_SUMMARY_BYTES, 56);

    let empty_block_0_awards = Block {
        header: genesis.header.clone(),
        minting_tx: hybrid_mint,
        transactions: Vec::new(),
        lottery_outputs: Vec::new(),
        lottery_summary: BlockLotterySummary::default(),
    };
    assert_eq!(
        bincode::serialized_size(&empty_block_0_awards).unwrap(),
        block_non_tx_bytes(0)
    );
    assert_eq!(block_non_tx_bytes(0), 1_533);

    let empty_block_max_awards = Block {
        lottery_outputs: vec![sample_lottery_output; CANDIDATE_MAX_AWARDS],
        ..empty_block_0_awards
    };
    assert_eq!(
        bincode::serialized_size(&empty_block_max_awards).unwrap(),
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS)
    );
    assert_eq!(block_non_tx_bytes(CANDIDATE_MAX_AWARDS), 6_353);

    // 3. Minimal valid Protocol-10 Transaction, 1-in/16-out standard payout
    //    Transaction, maximal 16-in/16-out standard-wallet Transaction, and exact
    //    102,400-B wire-ceiling Transaction.
    let tags_no_decay = max_valid_cluster_tags(false);
    let tags_decay = max_valid_cluster_tags(true);
    let pool = SeededPool::new(MAX_VALID_TX_RING_SIZE + 16, tags_no_decay.clone());

    let min_tx = sign_transfer(&pool, 0, 0, 1, 1, None, &ClusterTagVector::empty());
    let min_out_bytes = hybrid_output_bytes(None, 0, false);
    assert_eq!(min_out_bytes, 1_179);
    assert_eq!(clsag_input_bytes(MIN_RING_SIZE), 2_680);
    let expected_min_tx = tx_bytes(1, MIN_RING_SIZE, 1, min_out_bytes, false);
    assert_eq!(expected_min_tx, 3_892);
    assert_eq!(bincode::serialized_size(&min_tx).unwrap(), expected_min_tx);
    assert_eq!(min_tx.estimate_size(), 870);

    let max_std_out_bytes = hybrid_output_bytes(Some(ENCRYPTED_MEMO_SIZE), MAX_CLUSTER_TAGS, true);
    assert_eq!(max_std_out_bytes, 1_465);

    let batch_1_to_16_tx = sign_transfer(
        &pool,
        1,
        0,
        1,
        MAX_OUTPUTS as usize,
        Some(ENCRYPTED_MEMO_SIZE),
        &tags_decay,
    );
    let expected_1_to_16_tx =
        tx_bytes(1, RING_SIZE, MAX_OUTPUTS as usize, max_std_out_bytes, false);
    assert_eq!(expected_1_to_16_tx, 26_153);
    assert_eq!(
        bincode::serialized_size(&batch_1_to_16_tx).unwrap(),
        expected_1_to_16_tx
    );

    let max_std_tx = sign_transfer(
        &pool,
        2,
        0,
        MAX_INPUTS as usize,
        MAX_OUTPUTS as usize,
        Some(ENCRYPTED_MEMO_SIZE),
        &tags_decay,
    );
    let expected_max_std_tx = tx_bytes(
        MAX_INPUTS as usize,
        RING_SIZE,
        MAX_OUTPUTS as usize,
        max_std_out_bytes,
        false,
    );
    assert_eq!(expected_max_std_tx, 66_353);
    assert_eq!(
        bincode::serialized_size(&max_std_tx).unwrap(),
        expected_max_std_tx
    );
    assert!((expected_max_std_tx as usize) <= MAX_TRANSACTION_SIZE);
    assert_eq!(max_std_tx.estimate_size(), 14_226);

    let wire_cap_tx = build_intrinsic_valid_max_tx(&pool, 3, TX_FEE, &tags_no_decay, &tags_decay);
    assert_eq!(
        bincode::serialized_size(&wire_cap_tx).unwrap(),
        MAX_TRANSACTION_SIZE as u64
    );

    let mut settlement_tx = sign_transfer(&pool, 4, 0, 1, 1, None, &ClusterTagVector::empty());
    settlement_tx.settlement = Some(SettlementInfo {
        settled_value: settlement_tx.total_output(),
    });
    assert_eq!(
        bincode::serialized_size(&settlement_tx).unwrap(),
        tx_bytes(1, MIN_RING_SIZE, 1, min_out_bytes, true)
    );

    // 4. Positive Option A mainnet invariant:
    //    - Worst-case SCP-externalized block (`99` x `102,400` B + `4` awards) =
    //      `10,143,953` B <= `MAX_SYNC1_SINGLE_BLOCK_BYTES` (`10,485,746` B),
    //      response = `10,143,966` B < `MAX_RESPONSE_SIZE` (`10,485,760` B).
    //    - Worst-case standard-wallet SCP block (`99` x `66,353` B + `4` awards) =
    //      `6,575,300` B (`SyncResponse::Blocks = 6,575,313` B).
    //    - Worst-case ledger-valid block (`MAX_SYNC1_SINGLE_BLOCK_BYTES`) =
    //      `10,485,746` B (`SyncResponse::Blocks = 10,485,759 = MAX_RESPONSE_SIZE -
    //      1`).
    let max_scp_block_bytes = block_non_tx_bytes(CANDIDATE_MAX_AWARDS)
        + (MAX_CONSENSUS_TRANSFERS_PER_BLOCK as u64) * (MAX_TRANSACTION_SIZE as u64);
    assert_eq!(max_scp_block_bytes, 10_143_953);
    assert!(max_scp_block_bytes <= MAX_SYNC1_SINGLE_BLOCK_BYTES);

    let max_scp_response_bytes = max_scp_block_bytes + SYNC1_BLOCKS_ENVELOPE_BYTES;
    assert_eq!(max_scp_response_bytes, 10_143_966);
    assert!(max_scp_response_bytes < MAX_RESPONSE_SIZE);
    assert_eq!(MAX_RESPONSE_SIZE - max_scp_response_bytes, 341_794);

    let max_std_scp_block_bytes = block_non_tx_bytes(CANDIDATE_MAX_AWARDS)
        + (MAX_CONSENSUS_TRANSFERS_PER_BLOCK as u64) * expected_max_std_tx;
    assert_eq!(max_std_scp_block_bytes, 6_575_300);
    assert!(max_std_scp_block_bytes <= MAX_SYNC1_SINGLE_BLOCK_BYTES);

    let max_valid_single_block_response =
        MAX_SYNC1_SINGLE_BLOCK_BYTES + SYNC1_BLOCKS_ENVELOPE_BYTES;
    assert_eq!(max_valid_single_block_response, MAX_RESPONSE_SIZE - 1);
    assert!(max_valid_single_block_response < MAX_RESPONSE_SIZE);
}

#[test]
fn consensus_and_ledger_reject_oversized_tx_and_invalid_encrypted_memo() {
    let tags_no_decay = max_valid_cluster_tags(false);
    let tags_decay = max_valid_cluster_tags(true);
    let pool = SeededPool::new(MAX_VALID_TX_RING_SIZE + 8, tags_no_decay.clone());
    let (_dir, ledger) = pool.open_ledger();
    let init_state = ledger.get_chain_state().unwrap();
    let validator = TransactionValidator::new(Arc::new(std::sync::RwLock::new(init_state.clone())));
    let wallet = test_wallet();

    // 1. Exact `102,400`-B (`MAX_TRANSACTION_SIZE`) signed transfer passes SCP
    //    intrinsic validation, `Mempool::add_tx`,
    //    `Ledger::check_transfer_for_block`, and commits via `Ledger::add_block`.
    let tx_max_fit = sign_transfer_custom(
        &pool,
        100,
        0,
        1,
        MAX_VALID_TX_RING_SIZE,
        TX_FEE,
        MAX_VALID_TX_OUTPUTS,
        MAX_VALID_TX_MEMOS,
        ENCRYPTED_MEMO_SIZE,
        MAX_VALID_TX_DECAYS,
        &tags_no_decay,
        &tags_decay,
    );
    assert_eq!(
        bincode::serialized_size(&tx_max_fit).unwrap(),
        MAX_TRANSACTION_SIZE as u64
    );
    validator
        .validate_transfer_tx(&tx_max_fit)
        .expect("exact 102,400-B valid tx must pass SCP intrinsic validation");
    assert!(matches!(
        ledger
            .check_transfer_for_block(&tx_max_fit, init_state.height, init_state.tip_hash)
            .unwrap(),
        TransferBlockCheck::Valid
    ));
    {
        let mut mempool = Mempool::new();
        mempool
            .add_tx(tx_max_fit.clone(), &ledger)
            .expect("exact 102,400-B valid tx must pass Mempool::add_tx");
    }

    // 2. `102,401`-B (`MAX_TRANSACTION_SIZE + 1`) signed transfer (with valid 66-B
    //    memos, valid 16 cluster tags, and valid CLSAG signature) is
    //    deterministically rejected by both SCP and Ledger validation.
    let tx_over = sign_transfer_custom(
        &pool,
        101,
        1,
        1,
        OVER_TX_RING_SIZE,
        TX_FEE,
        OVER_TX_OUTPUTS,
        OVER_TX_MEMOS,
        ENCRYPTED_MEMO_SIZE,
        OVER_TX_DECAYS,
        &tags_no_decay,
        &tags_decay,
    );
    assert_eq!(
        bincode::serialized_size(&tx_over).unwrap(),
        MAX_TRANSACTION_SIZE as u64 + 1
    );
    assert_eq!(
        validator.validate_transfer_tx(&tx_over),
        Err(ValidationError::TransactionTooLarge {
            size: MAX_TRANSACTION_SIZE as u64 + 1,
            max: MAX_TRANSACTION_SIZE,
        })
    );
    assert!(matches!(
        ledger
            .check_transfer_for_block(&tx_over, init_state.height, init_state.tip_hash)
            .unwrap(),
        TransferBlockCheck::Invalid(ref msg) if msg.contains("Transaction serialized size")
    ));
    let mint = mine_minting_tx_for_tip(&ledger, &wallet);
    let sealed_over_tx = BlockBuilder::apply_lottery(
        BlockBuilder::build_direct(mint.clone(), vec![tx_over]),
        &ledger,
    )
    .expect("seal block with 102,401-B tx");
    let err = ledger
        .add_block(&sealed_over_tx)
        .expect_err("Ledger::add_block must reject block containing >100 KiB transfer");
    assert!(
        matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("Transaction 0: Transaction serialized size")),
        "unexpected error: {err:?}"
    );
    assert_eq!(
        ledger.get_chain_state().unwrap().tip_hash,
        init_state.tip_hash
    );

    // 3. Signed transfers carrying non-66-byte `EncryptedMemo`s (`0`, `65`, `67` B)
    //    are deterministically rejected by both SCP and Ledger validation.
    for (idx, bad_len) in [0usize, ENCRYPTED_MEMO_SIZE - 1, ENCRYPTED_MEMO_SIZE + 1]
        .into_iter()
        .enumerate()
    {
        let bad_memo_tx = sign_transfer_custom(
            &pool,
            110 + idx,
            2 + idx,
            1,
            MIN_RING_SIZE,
            TX_FEE,
            2,
            1,
            bad_len,
            0,
            &tags_no_decay,
            &tags_decay,
        );
        assert!(bincode::serialized_size(&bad_memo_tx).unwrap() <= MAX_TRANSACTION_SIZE as u64);
        assert_eq!(
            validator.validate_transfer_tx(&bad_memo_tx),
            Err(ValidationError::InvalidEncryptedMemoLength {
                output: 0,
                len: bad_len,
            })
        );
        assert!(matches!(
            ledger
                .check_transfer_for_block(&bad_memo_tx, init_state.height, init_state.tip_hash)
                .unwrap(),
            TransferBlockCheck::Invalid(ref msg) if msg.contains("encrypted memo")
        ));
        let sealed_bad_memo = BlockBuilder::apply_lottery(
            BlockBuilder::build_direct(mint.clone(), vec![bad_memo_tx]),
            &ledger,
        )
        .expect("seal block with malformed memo length");
        let err = ledger
            .add_block(&sealed_bad_memo)
            .expect_err("Ledger::add_block must reject block containing != 66 B EncryptedMemo");
        assert!(
            matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("encrypted memo")),
            "bad_len={bad_len}: got {err:?}"
        );
        assert_eq!(
            ledger.get_chain_state().unwrap().tip_hash,
            init_state.tip_hash
        );
    }

    // Finally commit the exact 102,400-B transaction cleanly on the ledger.
    let sealed_max_fit =
        BlockBuilder::apply_lottery(BlockBuilder::build_direct(mint, vec![tx_max_fit]), &ledger)
            .expect("seal block with exact 102,400-B tx");
    ledger
        .add_block(&sealed_max_fit)
        .expect("Ledger::add_block accepts exact 102,400-B transfer");
    assert_eq!(
        ledger.get_chain_state().unwrap().height,
        init_state.height + 1
    );
}

#[test]
fn exact_sync1_single_block_ceiling_accepted_and_plus_one_byte_rejected() {
    // Construct two 100%-transaction-valid, V2-lottery-sealed (`4` awards)
    // synthetic blocks right at the consensus serialized-block ceiling:
    //
    //   Shared prefix: 398 standard 1-in/16-out ring-20 transfers (`26,153` B each)
    //     398 * 26,153 = 10,408,894 B
    //     + 6,353 B (header + coinbase + 4 V2 lottery awards + summary)
    //     = 10,415,247 B.
    //
    //   Case A (FIT = 10,485,746 B == MAX_SYNC1_SINGLE_BLOCK_BYTES):
    //     3 ring-20 tail transfers with (12, 16, 16) outputs = 44 outputs,
    //     24 x 66-B memos, 13 DecayStates, all 16 cluster tags:
    //     3 * 2,713 + 44 * 1,371 + 24 * 74 + 13 * 20 = 70,499 B
    //     Total Block = 10,415,247 + 70,499 = 10,485,746 B
    //     SyncResponse::Blocks = 10,485,759 B == MAX_RESPONSE_SIZE - 1.
    //
    //   Case B (OVER = 10,485,747 B == MAX_SYNC1_SINGLE_BLOCK_BYTES + 1):
    //     3 ring-20 tail transfers with (11, 16, 16) outputs = 43 outputs,
    //     42 x 66-B memos, 15 DecayStates, all 16 cluster tags:
    //     3 * 2,713 + 43 * 1,371 + 42 * 74 + 15 * 20 = 70,500 B
    //     Total Block = 10,415,247 + 70,500 = 10,485,747 B
    //     SyncResponse::Blocks = 10,485,760 B == MAX_RESPONSE_SIZE.
    //
    // Every individual transaction in BOTH blocks is <= 26,153 B (<= 102,400 B),
    // uses only 66-B memos (or None), and passes all per-tx consensus rules.
    const SHARED_STD_TXS: usize = 398;

    let tags_no_decay = max_valid_cluster_tags(false);
    let tags_decay = max_valid_cluster_tags(true);
    let pool = Arc::new(SeededPool::new(
        SHARED_STD_TXS + 6 + MIN_RING_SIZE,
        tags_no_decay.clone(),
    ));

    // Sign the 398 shared standard ring-20 transfers in parallel.
    let parallelism = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 16);
    let chunk_size = SHARED_STD_TXS.div_ceil(parallelism);
    let mut shared_txs = Vec::with_capacity(SHARED_STD_TXS);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk_start in (0..SHARED_STD_TXS).step_by(chunk_size) {
            let chunk_end = (chunk_start + chunk_size).min(SHARED_STD_TXS);
            let pool_ref = Arc::clone(&pool);
            let out_tags = tags_decay.clone();
            handles.push(scope.spawn(move || {
                (chunk_start..chunk_end)
                    .map(|tx_idx| {
                        sign_transfer(
                            &pool_ref,
                            tx_idx,
                            tx_idx,
                            1,
                            MAX_OUTPUTS as usize,
                            Some(ENCRYPTED_MEMO_SIZE),
                            &out_tags,
                        )
                    })
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            shared_txs.extend(handle.join().expect("parallel CLSAG signer thread"));
        }
    });
    assert_eq!(shared_txs.len(), SHARED_STD_TXS);

    // Helper to sign 3 tail transactions distributing `total_memos` and
    // `total_decays` across `output_counts`.
    let sign_tail = |base_ordinal: usize,
                     base_input: usize,
                     output_counts: [usize; 3],
                     mut rem_memos: usize,
                     mut rem_decays: usize|
     -> Vec<Transaction> {
        output_counts
            .into_iter()
            .enumerate()
            .map(|(i, outs)| {
                let m = rem_memos.min(outs);
                rem_memos -= m;
                let d = rem_decays.min(outs);
                rem_decays -= d;
                sign_transfer_custom(
                    &pool,
                    base_ordinal + i,
                    base_input + i,
                    1,
                    MIN_RING_SIZE,
                    TX_FEE,
                    outs,
                    m,
                    ENCRYPTED_MEMO_SIZE,
                    d,
                    &tags_no_decay,
                    &tags_decay,
                )
            })
            .collect()
    };

    let tail_fit = sign_tail(500, SHARED_STD_TXS, [12, 16, 16], 24, 13);
    let tail_over = sign_tail(510, SHARED_STD_TXS + 3, [11, 16, 16], 42, 15);

    let (_archive_dir, archive) = pool.open_ledger();
    let (_replica_dir, replica) = pool.open_ledger();
    let init_state = archive.get_chain_state().unwrap();
    let validator = TransactionValidator::new(Arc::new(std::sync::RwLock::new(init_state.clone())));
    let wallet = test_wallet();
    let mint = mine_minting_tx_for_tip(&archive, &wallet);

    // Verify every tail transaction in the +1 B oversized block is individually
    // 100% valid under both SCP intrinsic and Ledger per-tx block rules.
    for tx in &tail_over {
        assert!(bincode::serialized_size(tx).unwrap() <= MAX_TRANSACTION_SIZE as u64);
        validator.validate_transfer_tx(tx).unwrap();
        assert!(matches!(
            archive
                .check_transfer_for_block(tx, init_state.height, init_state.tip_hash)
                .unwrap(),
            TransferBlockCheck::Valid
        ));
    }

    // --- Case B first on `archive`: 10,485,747-B block MUST be rejected ---
    let mut txs_over = shared_txs.clone();
    txs_over.extend(tail_over);
    let sealed_over =
        BlockBuilder::apply_lottery(BlockBuilder::build_direct(mint.clone(), txs_over), &archive)
            .expect("seal 10,485,747-B block");
    assert_eq!(sealed_over.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);
    assert_eq!(
        bincode::serialized_size(&sealed_over).unwrap(),
        MAX_SYNC1_SINGLE_BLOCK_BYTES + 1
    );

    let err = archive.add_block(&sealed_over).expect_err(
        "Ledger::add_block must reject 10,485,747-B block (> MAX_SYNC1_SINGLE_BLOCK_BYTES)",
    );
    assert!(
        matches!(&err, LedgerError::InvalidBlock(msg) if msg.contains("exceeds sync/1 single-block limit")),
        "unexpected error: {err:?}"
    );
    assert_eq!(
        archive.get_chain_state().unwrap().tip_hash,
        init_state.tip_hash,
        "rejected oversized block must leave archive ledger untouched"
    );

    // --- Case A: exact 10,485,746-B block commits & syncs to follower ---
    let mut txs_fit = shared_txs;
    txs_fit.extend(tail_fit);
    let sealed_fit =
        BlockBuilder::apply_lottery(BlockBuilder::build_direct(mint, txs_fit), &archive)
            .expect("seal exact 10,485,746-B block");
    assert_eq!(sealed_fit.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);
    assert_eq!(
        bincode::serialized_size(&sealed_fit).unwrap(),
        MAX_SYNC1_SINGLE_BLOCK_BYTES
    );

    archive
        .add_block(&sealed_fit)
        .expect("archive commits exact 10,485,746-B max-valid block");
    assert_archive_to_follower_sync_succeeds(&archive, &replica, MAX_RESPONSE_SIZE - 1);
}

#[test]
fn multi_validator_scp_quorum_truncates_5x100_max_transfers_to_99_and_syncs_cleanly() {
    // 5-validator SCP committee (5-of-5 unanimous threshold), each validator
    // receiving `100` distinct `102,400`-byte (`MAX_TRANSACTION_SIZE`) valid
    // transfers (`5 x 100 = 500` distinct max-sized transfers total) plus its
    // own RandomX PoW `MintingTx`.
    //
    // Proves:
    // 1. Direct `ConsensusService::combine_values` over all `500` transfers + `5`
    //    coinbases deterministically selects the single best PoW coinbase + the
    //    `99` highest-fee-priority transfers in canonical `Ord` order.
    // 2. Live 5-node `ConsensusService` SCP round externalizes those exact `99`
    //    highest-fee-priority `102,400`-B transfers + `1` winning coinbase on all 5
    //    validators.
    // 3. The sealed block (`4` V2 lottery outputs) has exact serialized size `6,353
    //    + 99 * 102,400 = 10,143,953` B (`<= 10,485,746` B), commits via
    //    `Ledger::add_block`, passes `SyncResponse::from_ledger_blocks`
    //    (`bounded_blocks`) as a 1-block batch of `10,143,966` B (`<
    //    MAX_RESPONSE_SIZE = 10,485,760` B), round-trips `SyncCodec`, and commits
    //    on a syncing follower ledger via `ChainSyncManager`.
    const COMMITTEE_SIZE: usize = 5;
    const PER_VALIDATOR_SUBMITTED: usize = 100;
    const TOTAL_TRANSFERS: usize = COMMITTEE_SIZE * PER_VALIDATOR_SUBMITTED; // 500

    let default_cfg = ConsensusConfig::default();
    assert_eq!(default_cfg.max_txs_per_slot, 100);
    assert_eq!(MAX_CONSENSUS_TRANSFERS_PER_BLOCK, 99);

    let tags_no_decay = max_valid_cluster_tags(false);
    let tags_decay = max_valid_cluster_tags(true);
    let pool = Arc::new(SeededPool::new(
        MAX_VALID_TX_RING_SIZE + MAX_CONSENSUS_TRANSFERS_PER_BLOCK + 8,
        tags_no_decay.clone(),
    ));

    // Sign the top `99` highest-fee winning `102,400`-B transfers (indices
    // `0..99`) plus `1` lower-fee sample transfer (index `99`, for `Mempool`
    // and `check_transfer_for_block` verification) with full `R=629` CLSAG
    // signatures in parallel; construct indices `100..500` as distinct
    // intrinsic-valid `102,400`-B transfers so all `500` pass SCP's
    // `TransactionValidator::validate_from_bytes_intrinsic` gate.
    let signed_count = MAX_CONSENSUS_TRANSFERS_PER_BLOCK + 1; // 100 fully signed 102,400-B txs
    let parallelism = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 16);
    let chunk_size = signed_count.div_ceil(parallelism);
    let mut txs = Vec::with_capacity(TOTAL_TRANSFERS);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk_start in (0..signed_count).step_by(chunk_size) {
            let chunk_end = (chunk_start + chunk_size).min(signed_count);
            let pool_ref = Arc::clone(&pool);
            let no_decay = tags_no_decay.clone();
            let with_decay = tags_decay.clone();
            handles.push(scope.spawn(move || {
                (chunk_start..chunk_end)
                    .map(|tx_idx| {
                        // Strictly descending fees across `0..500` so indices
                        // `0..99` (distributed round-robin across all 5
                        // validators: 20, 20, 20, 20, 19) are the unique top-99
                        // highest-fee transfers.
                        let fee = TX_FEE + ((TOTAL_TRANSFERS - tx_idx) as u64) * 10_000;
                        sign_transfer_custom(
                            &pool_ref,
                            1_000 + tx_idx,
                            tx_idx,
                            1,
                            MAX_VALID_TX_RING_SIZE,
                            fee,
                            MAX_VALID_TX_OUTPUTS,
                            MAX_VALID_TX_MEMOS,
                            ENCRYPTED_MEMO_SIZE,
                            MAX_VALID_TX_DECAYS,
                            &no_decay,
                            &with_decay,
                        )
                    })
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            txs.extend(handle.join().expect("parallel 102,400-B CLSAG signer"));
        }
    });
    for tx_idx in signed_count..TOTAL_TRANSFERS {
        let fee = TX_FEE + ((TOTAL_TRANSFERS - tx_idx) as u64) * 10_000;
        txs.push(build_intrinsic_valid_max_tx(
            &pool,
            1_000 + tx_idx,
            fee,
            &tags_no_decay,
            &tags_decay,
        ));
    }
    assert_eq!(txs.len(), TOTAL_TRANSFERS);

    let (_archive_dir, archive) = pool.open_ledger();
    let (_replica_dir, replica) = pool.open_ledger();
    let init_state = archive.get_chain_state().unwrap();
    let validator = TransactionValidator::new(Arc::new(std::sync::RwLock::new(init_state.clone())));

    // Verify both a winning (`txs[0]`) and a truncated-out (`txs[99]`) signed
    // `102,400`-B transfer pass `Mempool::add_tx` and `check_transfer_for_block`.
    {
        let mut mempool = Mempool::new();
        for sample_idx in [0usize, MAX_CONSENSUS_TRANSFERS_PER_BLOCK] {
            mempool
                .add_tx(txs[sample_idx].clone(), &archive)
                .expect("102,400-B max-sized transfer must pass Mempool::add_tx");
            assert!(matches!(
                archive
                    .check_transfer_for_block(
                        &txs[sample_idx],
                        init_state.height,
                        init_state.tip_hash,
                    )
                    .unwrap(),
                TransferBlockCheck::Valid
            ));
        }
    }

    let serialized_txs: Vec<([u8; 32], u64, Vec<u8>)> = txs
        .iter()
        .map(|tx| {
            validator
                .validate_transfer_tx(tx)
                .expect("every 102,400-B transfer passes SCP intrinsic validation");
            let bytes = bincode::serialize(tx).unwrap();
            assert_eq!(bytes.len(), MAX_TRANSACTION_SIZE);
            (tx.hash(), tx.fee, bytes)
        })
        .collect();

    let wallet = test_wallet();
    let mints = mine_distinct_minting_txs_for_tip(&archive, &wallet, COMMITTEE_SIZE);
    let serialized_mints: Vec<([u8; 32], u64, Vec<u8>)> = mints
        .iter()
        .map(|m| (m.hash(), m.pow_priority(), bincode::serialize(m).unwrap()))
        .collect();

    // 1. Direct combiner check across all `5 x 100 = 500` transfers + `5` mints.
    let mut all_505_values: Vec<ConsensusValue> = serialized_mints
        .iter()
        .map(|(h, prio, _)| ConsensusValue::from_minting_tx(*h, *prio))
        .collect();
    all_505_values.extend(
        serialized_txs
            .iter()
            .map(|(h, fee, _)| ConsensusValue::from_transaction(*h, *fee)),
    );
    assert_eq!(all_505_values.len(), COMMITTEE_SIZE + TOTAL_TRANSFERS);

    let direct_combined =
        ConsensusService::combine_values(&all_505_values).expect("combine 5x100 + 5 values");
    assert_eq!(direct_combined.len(), 1 + MAX_CONSENSUS_TRANSFERS_PER_BLOCK);
    assert!(
        direct_combined.windows(2).all(|w| w[0] < w[1]),
        "combine_values output must be strictly sorted per ConsensusValue::Ord"
    );

    let mut expected_top_99: Vec<ConsensusValue> = serialized_txs
        [..MAX_CONSENSUS_TRANSFERS_PER_BLOCK]
        .iter()
        .map(|(h, fee, _)| ConsensusValue::from_transaction(*h, *fee))
        .collect();
    expected_top_99.sort();
    let direct_transfers: Vec<ConsensusValue> = direct_combined
        .iter()
        .copied()
        .filter(|v| !v.is_minting_tx)
        .collect();
    assert_eq!(direct_transfers, expected_top_99);

    // 2. Full 5-validator live `ConsensusService` SCP round: each validator
    //    receives its own 100 transfers (`5 x 100 = 500` distinct max-sized
    //    transfers total) and its own mined PoW coinbase.
    let node_ids: Vec<_> = (1..=COMMITTEE_SIZE)
        .map(|i| test_node_id(i as u32))
        .collect();
    let quorum = QuorumSet::new(
        COMMITTEE_SIZE as u32,
        node_ids
            .iter()
            .cloned()
            .map(QuorumSetMember::Node)
            .collect(),
    );
    let scp_cfg = ConsensusConfig {
        slot_duration: Duration::from_secs(0),
        dynamic_timing: false,
        ..ConsensusConfig::default()
    };

    let mut services: Vec<ConsensusService> = node_ids
        .iter()
        .map(|id| {
            ConsensusService::new(
                id.clone(),
                quorum.clone(),
                scp_cfg.clone(),
                init_state.clone(),
            )
        })
        .collect();

    for (mint_hash, _, mint_bytes) in &serialized_mints {
        for svc in &mut services {
            svc.register_minting_tx(*mint_hash, mint_bytes.clone());
        }
    }
    let mut assigned = [0usize; COMMITTEE_SIZE];
    for (idx, (tx_hash, fee, bytes)) in serialized_txs.iter().enumerate() {
        for svc in &mut services {
            svc.register_transfer_tx(*tx_hash, bytes.clone());
        }
        let owner = idx % COMMITTEE_SIZE;
        assigned[owner] += 1;
        services[owner].submit_transaction(*tx_hash, *fee, bytes.clone());
    }
    assert_eq!(assigned, [PER_VALIDATOR_SUBMITTED; COMMITTEE_SIZE]);
    for (owner, (mint_hash, mint_prio, mint_bytes)) in serialized_mints.iter().enumerate() {
        services[owner].submit_minting_tx(*mint_hash, *mint_prio, mint_bytes.clone());
    }

    // Advance nomination rounds `1 -> 2 -> 3 -> 4 -> 5` so all 5 validators are
    // in `max_priority_peers` and confirm the full `5 x 99 = 495`-transfer union
    // into `Z` before `combine_fn` truncates the ballot to `99` transfers.
    let mut latest_during_delay: [Option<botho::consensus::ScpMessage>; COMMITTEE_SIZE] =
        std::array::from_fn(|_| None);
    let drain_latest =
        |services: &mut [ConsensusService], latest: &mut [Option<botho::consensus::ScpMessage>]| {
            for (idx, svc) in services.iter_mut().enumerate() {
                svc.tick();
                while let Some(ev) = svc.next_event() {
                    if let ConsensusEvent::BroadcastMessage(msg) = ev {
                        let scp_wire_len = bincode::serialized_size(&msg).unwrap() as usize;
                        assert!(
                            scp_wire_len <= MAX_SCP_MESSAGE_SIZE,
                            "SCP message ({scp_wire_len} B) must fit MAX_SCP_MESSAGE_SIZE"
                        );
                        latest[idx] = Some(msg);
                    }
                }
            }
        };
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    drain_latest(&mut services, &mut latest_during_delay);
    while services
        .iter()
        .any(|svc| svc.slot_status().nomination_round < COMMITTEE_SIZE as u32)
        || latest_during_delay.iter().any(Option::is_none)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "SCP nomination rounds did not reach {COMMITTEE_SIZE} within 30 s"
        );
        std::thread::sleep(Duration::from_millis(50));
        drain_latest(&mut services, &mut latest_during_delay);
    }

    for (sender_idx, maybe_msg) in latest_during_delay.into_iter().enumerate() {
        let msg = maybe_msg.expect("validator emitted round-5 nomination statement");
        for (recv_idx, svc) in services.iter_mut().enumerate() {
            if recv_idx != sender_idx {
                svc.handle_message(msg.clone())
                    .expect("validator handle round-5 nomination");
            }
        }
    }

    let mut externalized: [Option<Vec<ConsensusValue>>; COMMITTEE_SIZE] =
        std::array::from_fn(|_| None);
    let ballot_deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        for svc in &mut services {
            svc.tick();
        }
        let mut outbound = Vec::new();
        for (idx, svc) in services.iter_mut().enumerate() {
            while let Some(ev) = svc.next_event() {
                match ev {
                    ConsensusEvent::BroadcastMessage(msg) => {
                        let scp_wire_len = bincode::serialized_size(&msg).unwrap() as usize;
                        assert!(
                            scp_wire_len <= MAX_SCP_MESSAGE_SIZE,
                            "SCP message ({scp_wire_len} B) must fit MAX_SCP_MESSAGE_SIZE"
                        );
                        outbound.push((idx, msg));
                    }
                    ConsensusEvent::SlotExternalized { values, .. } => {
                        externalized[idx] = Some(values);
                    }
                    ConsensusEvent::Progress { .. } => {}
                }
            }
        }
        for (sender_idx, msg) in &outbound {
            for (recv_idx, svc) in services.iter_mut().enumerate() {
                if recv_idx != *sender_idx {
                    svc.handle_message(msg.clone())
                        .expect("validator handle SCP message");
                }
            }
        }
        if externalized.iter().all(Option::is_some) {
            break;
        }
        if outbound.is_empty() {
            assert!(
                std::time::Instant::now() < ballot_deadline,
                "5-validator SCP round did not externalize within 15 s: {:#?}",
                services
                    .iter()
                    .map(ConsensusService::slot_status)
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    let decided_values = externalized[0]
        .as_ref()
        .expect("validator 0 externalized slot")
        .clone();
    for (idx, ext) in externalized.iter().enumerate() {
        assert_eq!(
            ext.as_ref()
                .unwrap_or_else(|| panic!("validator {idx} did not externalize")),
            &decided_values,
            "all 5 validators must externalize the identical truncated value set"
        );
    }
    assert_eq!(decided_values, direct_combined);
    assert_eq!(
        decided_values.len(),
        1 + MAX_CONSENSUS_TRANSFERS_PER_BLOCK,
        "SCP combine_fn deterministically caps externalized ballot at 1 MintingTx + 99 transfers"
    );

    // 3. Build, V2-lottery-seal (4 awards), commit on `archive`, and sync to
    //    `replica` via `bounded_blocks` + `SyncCodec` + `ChainSyncManager`.
    let built = BlockBuilder::build_from_externalized(
        &decided_values,
        |h| {
            services[0]
                .get_tx_data(h)
                .and_then(|b| bincode::deserialize(&b).ok())
        },
        |h| {
            services[0]
                .get_tx_data(h)
                .and_then(|b| bincode::deserialize(&b).ok())
        },
    )
    .expect("BlockBuilder::build_from_externalized");
    assert_eq!(
        built.block.transactions.len(),
        MAX_CONSENSUS_TRANSFERS_PER_BLOCK
    );

    let sealed =
        BlockBuilder::apply_lottery(built.block, &archive).expect("BlockBuilder::apply_lottery");
    assert_eq!(sealed.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);

    let expected_block_bytes = block_non_tx_bytes(CANDIDATE_MAX_AWARDS)
        + (MAX_CONSENSUS_TRANSFERS_PER_BLOCK as u64) * (MAX_TRANSACTION_SIZE as u64);
    assert_eq!(expected_block_bytes, 10_143_953);
    let actual_block_bytes = bincode::serialized_size(&sealed).unwrap();
    assert_eq!(actual_block_bytes, expected_block_bytes);
    assert!(actual_block_bytes <= MAX_SYNC1_SINGLE_BLOCK_BYTES);

    archive
        .add_block(&sealed)
        .expect("archive commits 99-max-tx (10,143,953 B) SCP block");

    let expected_response_bytes = expected_block_bytes + SYNC1_BLOCKS_ENVELOPE_BYTES;
    assert_eq!(expected_response_bytes, 10_143_966);
    assert!(expected_response_bytes < MAX_RESPONSE_SIZE);
    assert_archive_to_follower_sync_succeeds(&archive, &replica, expected_response_bytes);
}

#[cfg(feature = "ct1")]
#[test]
fn ct1_candidate_block_and_archive_bounds() {
    use botho::ledger::CandidateBlock;

    const MAX_NATIVE_BLOCK_BYTES: usize = 16 * 1024 * 1024;
    assert_eq!(CandidateBlock::MAX_WIRE_BYTES, MAX_BLOCK_SIZE);
    assert_eq!(CandidateBlock::MAX_WIRE_BYTES, 20 * 1024 * 1024);

    let tags_no_decay = max_valid_cluster_tags(false);
    let tags_decay = max_valid_cluster_tags(true);
    let pool = SeededPool::new(MAX_VALID_TX_RING_SIZE + 4, tags_no_decay.clone());
    let wallet = test_wallet();
    let (_dir, ledger) = pool.open_ledger();
    let mint = mine_minting_tx_for_tip(&ledger, &wallet);

    // 1. A native block at `MAX_SYNC1_SINGLE_BLOCK_BYTES` (`10,485,746` B <= CT1's
    //    16 MiB `MAX_NATIVE_BLOCK`) round-trips `CandidateBlock::encode` and
    //    `CandidateBlock::decode` within `CandidateBlock::MAX_WIRE_BYTES`.
    let max_tx = build_intrinsic_valid_max_tx(&pool, 20, TX_FEE, &tags_no_decay, &tags_decay);
    assert_eq!(
        bincode::serialized_size(&max_tx).unwrap(),
        MAX_TRANSACTION_SIZE as u64
    );
    let native_99 = BlockBuilder::build_direct(
        mint.clone(),
        vec![max_tx.clone(); MAX_CONSENSUS_TRANSFERS_PER_BLOCK],
    );
    assert!(bincode::serialized_size(&native_99).unwrap() <= MAX_SYNC1_SINGLE_BLOCK_BYTES);

    let candidate_ok = CandidateBlock {
        native: native_99,
        transfers: Vec::new(),
    };
    let encoded = candidate_ok
        .encode()
        .expect("CT1 CandidateBlock encodes <= 10.48 MiB native body");
    assert!(encoded.len() <= CandidateBlock::MAX_WIRE_BYTES);
    let decoded = CandidateBlock::decode(&encoded).expect("CT1 CandidateBlock round-trip decode");
    assert_eq!(decoded.native.hash(), candidate_ok.native.hash());

    // 2. A native block exceeding `MAX_NATIVE_BLOCK` (`> 16 MiB`: 164 x 102,400 B)
    //    is rejected by `CandidateBlock::encode()`.
    let native_over_ct1 = BlockBuilder::build_direct(mint, vec![max_tx; 164]);
    assert!(bincode::serialized_size(&native_over_ct1).unwrap() as usize > MAX_NATIVE_BLOCK_BYTES);
    let candidate_too_large = CandidateBlock {
        native: native_over_ct1,
        transfers: Vec::new(),
    };
    let err = match candidate_too_large.encode() {
        Ok(bytes) => panic!(
            "CandidateBlock::encode must reject native > 16 MiB (got {} B)",
            bytes.len()
        ),
        Err(err) => err,
    };
    assert!(err.to_string().contains("native block size"), "{err:#}");
}
