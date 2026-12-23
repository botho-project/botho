// Copyright (c) 2024 Botho Foundation

#![deny(warnings, clippy::all)]

//! Executable qualification and constructive counterexamples for single-block
//! historical sync on `/botho/sync/1.0.0` (issue #2065).
//!
//! Before freezing the mainnet protocol, we must establish whether `sync/1`
//! (`MAX_RESPONSE_SIZE = 10 * 1024 * 1024` bytes) can serve **every**
//! consensus-valid single block a mainnet validator can commit.
//!
//! These tests tie the exact byte-level wire formulas to the live production
//! constants and `bincode` serializer, and demonstrate constructively that the
//! single-block `sync/1` fit invariant **does not hold** under Protocol 10.0.0:
//!
//! 1. [`wire_size_formulas_match_production_bincode_and_expose_estimate_size_gap`]
//!    verifies the exact closed-form `bincode` sizes of `SyncResponse::Blocks`,
//!    `Block`, `BlockHeader`, `MintingTx`, `LotteryOutput`,
//!    `BlockLotterySummary`, `ClsagRingInput`, `TxOutput`, and `Transaction`,
//!    documents the 4.47x-4.66x gap between `Transaction::estimate_size()` and
//!    `bincode::serialized_size(&tx)`, pins the 2-validator 16-in/16-out
//!    threshold (`158` txs = `10,490,127` B block), and verifies the
//!    conditional single-proposer (`<= 99` x `<= 100 KiB`) sub-regime that kept
//!    earlier trials below `MAX_RESPONSE_SIZE`.
//! 2. [`exact_sync1_codec_boundary_on_committed_blocks`] constructs two
//!    cryptographically signed, V2-lottery-sealed blocks differing by 1 byte
//!    right at the `sync/1` cliff (`MAX_RESPONSE_SIZE - 1` vs
//!    `MAX_RESPONSE_SIZE`), commits both to real LMDB archive ledgers via
//!    `Ledger::add_block`, and runs both through the real `SyncCodec` and
//!    `ChainSyncManager`: `10,485,746` block bytes (`10,485,759` response
//!    bytes) round-trips and commits on a replica, whereas `10,485,747` block
//!    bytes (`10,485,760` response bytes) commits on the archive, stays well
//!    below the 20 MiB gossip cap (`MAX_BLOCK_SIZE`), is rejected by
//!    `SyncCodec::read_response`, and drives `ChainSyncManager` into a
//!    permanent single-block failure after batch halving reaches `count = 1`.
//! 3. [`unmodified_multi_validator_scp_quorum_commits_standard_wallet_block_exceeding_sync1`]
//!    proves the gap is reachable by **honest, unmodified validators** in a
//!    5-validator SCP committee running `ConsensusConfig::default()`
//!    (`max_txs_per_slot = 100`) on **100% standard wallet-shaped
//!    transactions** (`1` ring-20 input, `16` outputs == `MAX_OUTPUTS`,
//!    `66`-byte memos, `16` valid cluster tags + `DecayState`, `26,153` B each
//!    `<= MAX_TRANSACTION_SIZE`), verified against `Mempool::add_tx` and
//!    `Ledger::check_transfer_for_block`, externalized through a real 5-node
//!    `ConsensusService` SCP round (`81 + 80 + 80 + 80 + 80 = 401` transfers),
//!    sealed with `CANDIDATE_MAX_AWARDS` (4) V2 `LotteryOutput`s (`10,493,706`
//!    block bytes `<= MAX_BLOCK_SIZE`), committed by `Ledger::add_block`, and
//!    rejected by `SyncCodec` (`10,493,719 >= MAX_RESPONSE_SIZE`).
//! 4. [`ct1_candidate_block_and_archive_bounds`] (under `--features ct1`)
//!    verifies the CT1 confidential candidate bounds (`CandidateBlock::encode`
//!    and `CandidateBlock::MAX_WIRE_BYTES = 20 MiB`, inner `native <= 16 MiB`).

use std::{io, sync::Arc, time::Duration};

use botho::{
    block::{calculate_block_reward, Block, BlockLotterySummary, LotteryOutput, MintingTx},
    consensus::{
        BlockBuilder, ConsensusConfig, ConsensusEvent, ConsensusService, ConsensusValue,
        TransactionValidator,
    },
    ledger::{ChainState, Ledger, TransferBlockCheck, UtxoSnapshot},
    mempool::Mempool,
    network::{
        ChainSyncManager, SyncAction, SyncCodec, SyncRequestKind, SyncResponse, SyncState,
        BLOCKS_PER_REQUEST, MAX_RESPONSE_SIZE, PROTOCOL_VERSION,
    },
    transaction::{
        lottery_v2::{CANDIDATE_MAX_AWARDS, KEM_BYTES},
        ClsagRingInput, EncryptedMemo, RingMember, SettlementInfo, Transaction, TxOutput, Utxo,
        UtxoId, DUST_THRESHOLD, ENCRYPTED_MEMO_SIZE, MIN_RING_SIZE, MIN_TX_FEE,
    },
    wallet::Wallet,
};
use bth_consensus_scp::{QuorumSet, QuorumSetMember};
use bth_consensus_scp_types::test_utils::test_node_id;
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_transaction_types::{
    constants::BTH_TO_PICOCREDITS, ClusterId, ClusterTagVector, MAX_BLOCK_SIZE, MAX_CLUSTER_TAGS,
    MAX_INPUTS, MAX_OUTPUTS, MAX_SCP_MESSAGE_SIZE, MAX_TRANSACTIONS_PER_BLOCK,
    MAX_TRANSACTION_SIZE, MIN_STORED_WEIGHT, RING_SIZE, TAG_WEIGHT_SCALE,
};
use bth_util_from_random::FromRandom;
use futures::io::Cursor;
use libp2p::{request_response::Codec, PeerId, StreamProtocol};
use rand::SeedableRng;
use rand_chacha::ChaCha20Rng;

// ============================================================================
// Closed-form bincode wire-size constants derived from production struct types
// ============================================================================

/// `SyncResponse::Blocks { blocks, has_more }` fixed bincode envelope:
/// 4 B enum variant tag (`1u32`) + 8 B `Vec<Block>` length (`u64`) + 1 B
/// `has_more` (`bool`).
const SYNC1_BLOCKS_ENVELOPE_BYTES: u64 = 4 + 8 + 1;

/// `SyncCodec::read_response` and `SyncResponse::blocks_from_ledger` both
/// reject responses with `bytes >= MAX_RESPONSE_SIZE` (strict `<`), so a
/// single-block response can carry at most `MAX_RESPONSE_SIZE - 1 - 13` bytes
/// of serialized `Block`.
const MAX_SYNC1_SINGLE_BLOCK_BYTES: u64 = MAX_RESPONSE_SIZE - 1 - SYNC1_BLOCKS_ENVELOPE_BYTES;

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
const UTXO_AMOUNT: u64 = 10 * BTH_TO_PICOCREDITS;
const TX_FEE: u64 = BTH_TO_PICOCREDITS;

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
/// extending `ledger`'s current tip (representing `count` independent PoW
/// validators mining on the same parent, with zero RNG nondeterminism).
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

/// Mine a valid hybrid `MintingTx` extending `ledger`'s current tip.
fn mine_minting_tx_for_tip(ledger: &Ledger, wallet: &Wallet) -> MintingTx {
    mine_distinct_minting_txs_for_tip(ledger, wallet, 1)
        .into_iter()
        .next()
        .unwrap()
}

/// Sign a multi-input, multi-output CLSAG transaction spending the slice of
/// real indices `[first_input .. first_input + input_count]` from `pool`.
fn sign_transfer(
    pool: &SeededPool,
    tx_ordinal: usize,
    first_input: usize,
    input_count: usize,
    output_count: usize,
    memo_len: Option<usize>,
    output_tags: &ClusterTagVector,
) -> Transaction {
    let total_in = (input_count as u64) * UTXO_AMOUNT;
    let distributable = total_in - TX_FEE;
    let per_out = distributable / (output_count as u64);
    assert!(per_out >= DUST_THRESHOLD);
    let remainder = distributable - per_out * (output_count as u64 - 1);

    let mut outputs = Vec::with_capacity(output_count);
    for out_idx in 0..output_count {
        let key_idx = tx_ordinal * 32 + out_idx;
        let (_, target_pub) = deterministic_keypair(0xB0B0, key_idx);
        let (_, eph_pub) = deterministic_keypair(0xC0C0, key_idx);
        outputs.push(TxOutput {
            amount: if out_idx + 1 == output_count {
                remainder
            } else {
                per_out
            },
            target_key: target_pub.to_bytes(),
            public_key: eph_pub.to_bytes(),
            e_memo: memo_len.map(|len| EncryptedMemo {
                ciphertext: vec![0x5A; len],
            }),
            cluster_tags: output_tags.clone(),
            kem_ciphertext: Some(vec![0x7E; KEM_BYTES]),
        });
    }

    let signing_hash =
        Transaction::new_clsag(Vec::new(), outputs.clone(), TX_FEE, SEEDED_HEIGHT).signing_hash();

    let total_pool = pool.ring_members.len();
    let mut inputs = Vec::with_capacity(input_count);
    for local_idx in 0..input_count {
        let real_global = first_input + local_idx;
        // Build a 20-member ring containing `real_global` at position
        // `local_idx % MIN_RING_SIZE` and 19 distinct decoys from `pool`.
        let real_pos = local_idx % MIN_RING_SIZE;
        let mut ring = Vec::with_capacity(MIN_RING_SIZE);
        let mut cursor = (real_global + 1) % total_pool;
        for pos in 0..MIN_RING_SIZE {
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
        .expect("CLSAG ring-20 signing must succeed");
        inputs.push(input);
    }

    Transaction::new_clsag(inputs, outputs, TX_FEE, SEEDED_HEIGHT)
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

// ============================================================================
// Tests
// ============================================================================

#[test]
fn wire_size_formulas_match_production_bincode_and_expose_estimate_size_gap() {
    assert_eq!(PROTOCOL_VERSION, "10.0.0");
    assert_eq!(MAX_RESPONSE_SIZE, 10 * 1024 * 1024);
    assert_eq!(MAX_BLOCK_SIZE, 20 * 1024 * 1024);
    assert_eq!(MAX_TRANSACTION_SIZE, 100 * 1024);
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
    assert_eq!(MAX_SYNC1_SINGLE_BLOCK_BYTES, 10_485_746);

    // 2. Fixed & non-transaction Block components.
    let genesis = Block::genesis();
    assert_eq!(
        bincode::serialized_size(&genesis.header).unwrap(),
        BLOCK_HEADER_BYTES
    );
    assert_eq!(BLOCK_HEADER_BYTES, 164);
    // Genesis MintingTx has kem_ciphertext = None (1 B instead of 1,097 B).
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
        minting_tx: hybrid_mint.clone(),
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
    //    Transaction, and maximal 16-in/16-out standard-wallet Transaction, plus
    //    their divergence from Transaction::estimate_size().
    let pool = SeededPool::new(MIN_RING_SIZE + 16, max_valid_cluster_tags(false));

    let min_tx = sign_transfer(&pool, 0, 0, 1, 1, None, &ClusterTagVector::empty());
    let min_out_bytes = hybrid_output_bytes(None, 0, false);
    assert_eq!(min_out_bytes, 1_179);
    assert_eq!(clsag_input_bytes(MIN_RING_SIZE), 2_680);
    let expected_min_tx = tx_bytes(1, MIN_RING_SIZE, 1, min_out_bytes, false);
    assert_eq!(expected_min_tx, 3_892);
    assert_eq!(bincode::serialized_size(&min_tx).unwrap(), expected_min_tx);
    // estimate_size() budgets 50 + 700 + 120 = 870 B (4.47x below wire bytes).
    assert_eq!(min_tx.estimate_size(), 870);

    let max_std_tags = max_valid_cluster_tags(true);
    let max_std_out_bytes = hybrid_output_bytes(Some(ENCRYPTED_MEMO_SIZE), MAX_CLUSTER_TAGS, true);
    assert_eq!(max_std_out_bytes, 1_465);

    let batch_1_to_16_tx = sign_transfer(
        &pool,
        1,
        0,
        1,
        MAX_OUTPUTS as usize,
        Some(ENCRYPTED_MEMO_SIZE),
        &max_std_tags,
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
        &max_std_tags,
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
    assert!(
        (expected_max_std_tx as usize) <= MAX_TRANSACTION_SIZE,
        "maximal standard 16-in/16-out wallet tx fits comfortably inside the 100 KiB gossip cap"
    );
    // estimate_size() budgets 50 + 16*700 + 16*186 = 14,226 B (4.66x below wire).
    assert_eq!(max_std_tx.estimate_size(), 14_226);

    // 158 maximal standard 16-in/16-out wallet txs (79 + 79 across just 2
    // default validators) already exceed sync/1:
    //   6,353 + 158 * 66,353 = 10,490,127 B (+ 13 B = 10,490,140 B >= 10 MiB).
    assert!(
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 157 * expected_max_std_tx
            <= MAX_SYNC1_SINGLE_BLOCK_BYTES
    );
    assert_eq!(
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 158 * expected_max_std_tx,
        10_490_127
    );
    assert!(
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 158 * expected_max_std_tx
            > MAX_SYNC1_SINGLE_BLOCK_BYTES
    );

    // Settlement variant adds 8 B (`Some(SettlementInfo { settled_value })`)
    // but C8 requires background outputs (0 cluster tags, saving 192 B/output).
    let mut settlement_tx = sign_transfer(&pool, 3, 0, 1, 1, None, &ClusterTagVector::empty());
    settlement_tx.settlement = Some(SettlementInfo {
        settled_value: settlement_tx.total_output(),
    });
    assert_eq!(
        bincode::serialized_size(&settlement_tx).unwrap(),
        tx_bytes(1, MIN_RING_SIZE, 1, min_out_bytes, true)
    );

    // 4. Even 5,000 MINIMUM-size (3,892 B) Protocol-10 transactions encode to
    //    19,461,533 B (0 awards) / 19,466,353 B (4 awards), exceeding sync/1's
    //    10,485,746-B single-block capacity starting at 2,694 minimal txs (0
    //    awards) or 2,693 minimal txs (4 awards), while remaining under
    //    MAX_BLOCK_SIZE (20 MiB).
    let five_k_min_tx_block =
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + (MAX_TRANSACTIONS_PER_BLOCK as u64) * 3_892;
    assert_eq!(five_k_min_tx_block, 19_466_353);
    assert!(five_k_min_tx_block > MAX_SYNC1_SINGLE_BLOCK_BYTES);
    assert!(five_k_min_tx_block <= MAX_BLOCK_SIZE as u64);

    assert!(
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 2_692 * 3_892 <= MAX_SYNC1_SINGLE_BLOCK_BYTES
    );
    assert!(
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 2_693 * 3_892 > MAX_SYNC1_SINGLE_BLOCK_BYTES
    );

    // 5. Conditional single-proposer sub-regime: 1 default validator proposes at
    //    most `ConsensusConfig::default().max_txs_per_slot - 1 == 99` transfers; if
    //    every transfer also passed the 100 KiB gossip cap, the encoded
    //    SyncResponse::Blocks is at most 10,143,966 B (< 10,485,760 B).
    let single_proposer_transfers = ConsensusConfig::default().max_txs_per_slot - 1;
    assert_eq!(single_proposer_transfers, 99);
    let single_proposer_worst_response = block_non_tx_bytes(CANDIDATE_MAX_AWARDS)
        + (single_proposer_transfers as u64) * (MAX_TRANSACTION_SIZE as u64)
        + SYNC1_BLOCKS_ENVELOPE_BYTES;
    assert_eq!(single_proposer_worst_response, 10_143_966);
    assert!(single_proposer_worst_response < MAX_RESPONSE_SIZE);
}

#[test]
fn exact_sync1_codec_boundary_on_committed_blocks() {
    // Seed 24 mature UTXOs so V2 lottery draws all 4 (`CANDIDATE_MAX_AWARDS`)
    // payout records when fees > 0.
    let tags = ClusterTagVector::empty();
    let pool = SeededPool::new(MIN_RING_SIZE + 4, tags.clone());

    // Build two independent archive ledgers from the identical snapshot so we
    // can commit the exact last-fitting block (10,485,746 B) on Archive A and
    // the exact first-failing block (10,485,747 B) on Archive B.
    //
    // Using a 1-input, 1-output signed transfer with 4 V2 lottery awards:
    //   non-tx Block bytes (4 awards) = 6,353
    //   tx bytes with `Some(vec![..; M])` = 33 + 2,680 + (1,179 - 1 + 9 + M) =
    // 3,900 + M   total Block bytes = 6,353 + 3,900 + M = 10,253 + M.
    // So:
    //   M_fit  = 10,485,746 - 10,253 = 10,475,493 -> Block = 10,485,746 B,
    //            SyncResponse::Blocks = 10,485,759 B == MAX_RESPONSE_SIZE - 1.
    //   M_over = 10,485,747 - 10,253 = 10,475,494 -> Block = 10,485,747 B,
    //            SyncResponse::Blocks = 10,485,760 B == MAX_RESPONSE_SIZE.
    let memo_fit = (MAX_SYNC1_SINGLE_BLOCK_BYTES
        - (block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + 3_900)) as usize;
    let memo_over = memo_fit + 1;

    // --- Case A: 10,485,746-byte block (SyncResponse = MAX_RESPONSE_SIZE - 1) ---
    {
        let (_archive_dir, archive) = pool.open_ledger();
        let (_replica_dir, replica) = pool.open_ledger();
        let wallet = test_wallet();

        let tx_fit = sign_transfer(&pool, 10, 0, 1, 1, Some(memo_fit), &tags);
        let mint_fit = mine_minting_tx_for_tip(&archive, &wallet);
        let unsealed = BlockBuilder::build_direct(mint_fit, vec![tx_fit]);
        let sealed_fit =
            BlockBuilder::apply_lottery(unsealed, &archive).expect("seal boundary-fitting block");
        assert_eq!(sealed_fit.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);
        assert_eq!(
            bincode::serialized_size(&sealed_fit).unwrap(),
            MAX_SYNC1_SINGLE_BLOCK_BYTES
        );

        archive
            .add_block(&sealed_fit)
            .expect("archive commits 10,485,746-byte valid block");
        let stored = archive.get_block(SEEDED_HEIGHT + 1).unwrap();

        let response = SyncResponse::Blocks {
            blocks: vec![stored],
            has_more: false,
        };
        assert_eq!(
            bincode::serialized_size(&response).unwrap(),
            MAX_RESPONSE_SIZE - 1
        );

        let (wire_len, decoded) = sync1_codec_roundtrip(response);
        assert_eq!(wire_len as u64, MAX_RESPONSE_SIZE - 1);
        let SyncResponse::Blocks { mut blocks, .. } =
            decoded.expect("MAX_RESPONSE_SIZE - 1 response must pass SyncCodec::read_response")
        else {
            panic!("expected SyncResponse::Blocks");
        };
        assert_eq!(blocks.len(), 1);
        replica
            .add_block(&blocks.pop().unwrap())
            .expect("replica commits synced boundary-fitting block");
        assert_eq!(
            replica.get_chain_state().unwrap().tip_hash,
            archive.get_chain_state().unwrap().tip_hash
        );
    }

    // --- Case B: 10,485,747-byte block (SyncResponse = MAX_RESPONSE_SIZE) ---
    {
        let (_archive_dir, archive) = pool.open_ledger();
        let wallet = test_wallet();

        let tx_over = sign_transfer(&pool, 11, 0, 1, 1, Some(memo_over), &tags);
        let mint_over = mine_minting_tx_for_tip(&archive, &wallet);
        let unsealed = BlockBuilder::build_direct(mint_over, vec![tx_over]);
        let sealed_over = BlockBuilder::apply_lottery(unsealed, &archive)
            .expect("seal 10,485,747-byte valid block");
        assert_eq!(sealed_over.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);

        let block_bytes = bincode::serialized_size(&sealed_over).unwrap();
        assert_eq!(block_bytes, MAX_SYNC1_SINGLE_BLOCK_BYTES + 1);
        assert!(
            (block_bytes as usize) <= MAX_BLOCK_SIZE,
            "block ({block_bytes} B) is well under the 20 MiB BLOCKS_TOPIC gossip cap ({MAX_BLOCK_SIZE} B)"
        );

        // Production validator commits the block cleanly.
        archive
            .add_block(&sealed_over)
            .expect("archive commits 10,485,747-byte consensus-valid block");
        let committed_height = SEEDED_HEIGHT + 1;
        let stored = archive.get_block(committed_height).unwrap();

        let response = SyncResponse::Blocks {
            blocks: vec![stored],
            has_more: false,
        };
        assert_eq!(
            bincode::serialized_size(&response).unwrap(),
            MAX_RESPONSE_SIZE
        );

        // SyncCodec::read_response rejects at `total_read >= MAX_RESPONSE_SIZE`.
        let (wire_len, decoded) = sync1_codec_roundtrip(response);
        assert_eq!(wire_len as u64, MAX_RESPONSE_SIZE);
        let err =
            decoded.expect_err("MAX_RESPONSE_SIZE response must fail SyncCodec::read_response");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("Response too large"),
            "unexpected codec error: {err}"
        );

        // Drive ChainSyncManager against a peer at `committed_height`: once
        // batch halving reaches count == 1, `on_response_too_large` cannot
        // split the single block further and fails with the explicit height
        // diagnostic (#2075).
        let peer = PeerId::random();
        let archive_state = archive.get_chain_state().unwrap();
        let mut manager = ChainSyncManager::new(SEEDED_HEIGHT - 99);
        manager.on_status(peer, archive_state.height, archive_state.tip_hash);

        let mut observed_counts = Vec::new();
        while let Some(SyncAction::RequestBlocks {
            peer: req_peer,
            start_height,
            count,
        }) = manager.tick(&[peer])
        {
            assert_eq!(req_peer, peer);
            observed_counts.push(count);
            let token =
                manager.on_request_dispatched(peer, SyncRequestKind::Blocks { start_height });
            manager.on_response_too_large(Some(token));
            if matches!(manager.state(), SyncState::Failed { .. }) {
                break;
            }
        }

        assert_eq!(observed_counts[0], BLOCKS_PER_REQUEST);
        assert_eq!(
            *observed_counts.last().unwrap(),
            1,
            "sync manager halves batch counts down to 1 before failing: {observed_counts:?}"
        );
        match manager.state() {
            SyncState::Failed { reason, .. } => assert!(
                reason.contains("does not fit in a single sync/1 response"),
                "unexpected failure reason: {reason}"
            ),
            other => panic!("expected SyncState::Failed on oversized single block, got {other:?}"),
        }
    }
}

#[test]
fn unmodified_multi_validator_scp_quorum_commits_standard_wallet_block_exceeding_sync1() {
    // 5-validator SCP committee (matching Botho's 5-validator qualification
    // fleet), each running unmodified `ConsensusConfig::default()`
    // (`max_txs_per_slot = 100`, i.e. 1 minting tx + up to 99 transfers per
    // validator).
    //
    // Using 100% standard 1-input, 16-output wallet batch-payout transactions
    // (`26,153` B each: 1 ring-20 input, 16 outputs == MAX_OUTPUTS, 66-B
    // memos == ENCRYPTED_MEMO_SIZE, 16 valid cluster tags == MAX_CLUSTER_TAGS +
    // DecayState):
    //   ceil((10,485,747 - 6,353) / 26,153) = 401 transfers
    //   (81 + 80 + 80 + 80 + 80 across the 5 validators, each <= 99!).
    //   Block = 6,353 + 401 * 26,153 = 10,493,706 B (<= 20 MiB MAX_BLOCK_SIZE)
    //   SyncResponse::Blocks = 10,493,706 + 13 = 10,493,719 B (>= 10 MiB
    // MAX_RESPONSE_SIZE) Only 401 CLSAG inputs total, so full debug-mode
    // cryptographic signing + `Ledger::add_block` verification completes in a
    // few seconds.
    const COMMITTEE_SIZE: usize = 5;
    const TX_COUNT: usize = 401;
    const INPUTS_PER_TX: usize = 1;
    const OUTPUTS_PER_TX: usize = MAX_OUTPUTS as usize; // 16

    let default_cfg = ConsensusConfig::default();
    assert_eq!(default_cfg.max_txs_per_slot, 100);
    let per_validator_cap = default_cfg.max_txs_per_slot - 1; // 99 transfers

    let initial_tags = max_valid_cluster_tags(false);
    let output_tags = max_valid_cluster_tags(true);
    let pool = Arc::new(SeededPool::new(TX_COUNT + MIN_RING_SIZE, initial_tags));

    // Sign all 401 standard 1-in/16-out transactions in parallel.
    let parallelism = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 16);
    let chunk_size = TX_COUNT.div_ceil(parallelism);
    let mut txs = Vec::with_capacity(TX_COUNT);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk_start in (0..TX_COUNT).step_by(chunk_size) {
            let chunk_end = (chunk_start + chunk_size).min(TX_COUNT);
            let pool_ref = Arc::clone(&pool);
            let out_tags = output_tags.clone();
            handles.push(scope.spawn(move || {
                (chunk_start..chunk_end)
                    .map(|tx_idx| {
                        sign_transfer(
                            &pool_ref,
                            tx_idx,
                            tx_idx * INPUTS_PER_TX,
                            INPUTS_PER_TX,
                            OUTPUTS_PER_TX,
                            Some(ENCRYPTED_MEMO_SIZE),
                            &out_tags,
                        )
                    })
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            txs.extend(handle.join().expect("parallel CLSAG signer thread"));
        }
    });
    assert_eq!(txs.len(), TX_COUNT);

    let (_dir, ledger) = pool.open_ledger();
    let init_state = ledger.get_chain_state().unwrap();

    // Verify the standard wallet transaction shape passes relay/mempool
    // admission (`Mempool::add_tx`) and the `#1920` SCP slot check
    // (`Ledger::check_transfer_for_block`).
    {
        let mut mempool = Mempool::new();
        mempool
            .add_tx(txs[0].clone(), &ledger)
            .expect("standard 1-in/16-out wallet tx must pass Mempool::add_tx");
        assert!(matches!(
            ledger
                .check_transfer_for_block(&txs[0], init_state.height, init_state.tip_hash)
                .unwrap(),
            TransferBlockCheck::Valid
        ));
    }

    let serialized_txs: Vec<([u8; 32], u64, Vec<u8>)> = txs
        .iter()
        .map(|tx| {
            assert_eq!(tx.inputs.len(), INPUTS_PER_TX);
            assert!(tx.inputs.clsag().iter().all(|i| i.ring.len() == RING_SIZE));
            assert_eq!(tx.outputs.len(), OUTPUTS_PER_TX);
            assert!(tx.outputs.iter().all(
                |o| o.e_memo.as_ref().map(|m| m.ciphertext.len()) == Some(ENCRYPTED_MEMO_SIZE)
            ));
            assert!(tx.fee >= MIN_TX_FEE);

            let bytes = bincode::serialize(tx).unwrap();
            assert_eq!(bytes.len(), 26_153);
            assert!(bytes.len() <= MAX_TRANSACTION_SIZE);
            (tx.hash(), tx.fee, bytes)
        })
        .collect();

    // Configure a real 5-validator SCP quorum (5-of-5 unanimous threshold,
    // Botho's default quorum for <= 5 peers, with unmodified
    // `ConsensusConfig::default().max_txs_per_slot == 100`).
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
    assert_eq!(
        scp_cfg.max_txs_per_slot,
        ConsensusConfig::default().max_txs_per_slot
    );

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

    // Each validator mines its own distinct RandomX PoW coinbase `mints[i]`
    // and nominates its own disjoint slice of transfers (81, 80, 80, 80, 80 <=
    // 99); gossip populates all 5 validators' tx caches with all 5 coinbases
    // and all 401 transfers.
    let wallet = test_wallet();
    let mints = mine_distinct_minting_txs_for_tip(&ledger, &wallet, COMMITTEE_SIZE);
    let serialized_mints: Vec<([u8; 32], u64, Vec<u8>)> = mints
        .iter()
        .map(|m| (m.hash(), m.pow_priority(), bincode::serialize(m).unwrap()))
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
    assert!(assigned.iter().all(|&n| n <= per_validator_cap));
    for (owner, (mint_hash, mint_prio, mint_bytes)) in serialized_mints.iter().enumerate() {
        services[owner].submit_minting_tx(*mint_hash, *mint_prio, mint_bytes.clone());
    }

    // Simulate a ~10 s transient WAN delay (half of `ConsensusConfig::default()
    // .slot_duration = 20 s`) before peer packets arrive: SCP nomination rounds
    // advance `1 -> 2 -> 3 -> 4 -> 5` (`1s + 2s + 3s + 4s`), adding all 5
    // committee members to `max_priority_peers` so each validator places its
    // full `{mint_i} U T_i` proposal into `X_i`. Keep each validator's latest
    // outbound statement for delivery when connectivity heals.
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
    // Wait cleanly until every validator's SCP slot has advanced through
    // nomination rounds `1 -> 2 -> 3 -> 4 -> 5` (`~10 s` total, immune to OS
    // scheduler jitter on loaded CI runners) so all 5 committee members are in
    // `max_priority_peers` and have emitted their own nomination statement
    // before connectivity heals.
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

    // Connectivity heals: deliver each validator's latest round-5 nomination
    // and pump SCP messages until all 5 validators externalize the slot.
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
            // Allow SCP's 1 s ballot timer (`next_ballot_at`) to fire and
            // re-combine the full confirmed `Z` set when incremental message
            // delivery split `Ballot(1)`.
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
            "all 5 validators must externalize the identical value set"
        );
    }
    assert_eq!(
        decided_values.len(),
        1 + TX_COUNT,
        "SCP combine_fn keeps 1 MintingTx plus the union of all {TX_COUNT} confirmed transfers"
    );

    // Build, V2-lottery-seal (4 awards), and commit the externalized block via
    // production `Ledger::add_block`.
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
    assert_eq!(built.block.transactions.len(), TX_COUNT);

    let sealed =
        BlockBuilder::apply_lottery(built.block, &ledger).expect("BlockBuilder::apply_lottery");
    assert_eq!(sealed.lottery_outputs.len(), CANDIDATE_MAX_AWARDS);

    ledger
        .add_block(&sealed)
        .expect("validator Ledger::add_block commits externalized 10.49 MiB block");

    // Exact wire verification:
    //   Block = 6,353 + 401 * 26,153 = 10,493,706 B (<= 20 MiB MAX_BLOCK_SIZE)
    //   SyncResponse::Blocks = 10,493,706 + 13 = 10,493,719 B (>= 10 MiB
    // MAX_RESPONSE_SIZE)
    let expected_block_bytes =
        block_non_tx_bytes(CANDIDATE_MAX_AWARDS) + (TX_COUNT as u64) * 26_153;
    assert_eq!(expected_block_bytes, 10_493_706);
    let actual_block_bytes = bincode::serialized_size(&sealed).unwrap();
    assert_eq!(actual_block_bytes, expected_block_bytes);
    assert!((actual_block_bytes as usize) <= MAX_BLOCK_SIZE);
    assert!(actual_block_bytes > MAX_SYNC1_SINGLE_BLOCK_BYTES);

    let archived = ledger
        .get_block(SEEDED_HEIGHT + 1)
        .expect("read committed block from archive ledger");
    let sync_response = SyncResponse::Blocks {
        blocks: vec![archived],
        has_more: false,
    };
    let response_bytes = bincode::serialized_size(&sync_response).unwrap();
    assert_eq!(response_bytes, 10_493_719);
    assert!(response_bytes >= MAX_RESPONSE_SIZE);

    // Real SyncCodec rejects the committed block when served over sync/1.
    let (_wire_len, codec_result) = sync1_codec_roundtrip(sync_response);
    let err = codec_result.expect_err("sync/1 SyncCodec must fail on 10,493,719-byte response");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("Response too large"), "{err}");
}

#[cfg(feature = "ct1")]
#[test]
fn ct1_candidate_block_and_archive_bounds() {
    use botho::ledger::CandidateBlock;

    const MAX_NATIVE_BLOCK_BYTES: usize = 16 * 1024 * 1024;
    assert_eq!(CandidateBlock::MAX_WIRE_BYTES, MAX_BLOCK_SIZE);
    assert_eq!(CandidateBlock::MAX_WIRE_BYTES, 20 * 1024 * 1024);

    let pool = SeededPool::new(MIN_RING_SIZE + 2, ClusterTagVector::empty());
    let wallet = test_wallet();
    let (_dir, ledger) = pool.open_ledger();
    let mint = mine_minting_tx_for_tip(&ledger, &wallet);

    // 1. A native block of 10,485,747 B (exceeding sync/1's 10,485,746-B single
    //    block ceiling, while <= CT1's 16 MiB MAX_NATIVE_BLOCK) IS accepted by
    //    CandidateBlock::encode/decode and fits inside
    //    CandidateBlock::MAX_WIRE_BYTES (20 MiB), which ct_sync::wire::BlockCodec
    //    reads inclusively.
    let memo_over_sync1 =
        (MAX_SYNC1_SINGLE_BLOCK_BYTES + 1 - (block_non_tx_bytes(0) + 3_900)) as usize;
    let tx_over_sync1 = sign_transfer(
        &pool,
        20,
        0,
        1,
        1,
        Some(memo_over_sync1),
        &ClusterTagVector::empty(),
    );
    let native_over_sync1 = BlockBuilder::build_direct(mint.clone(), vec![tx_over_sync1]);
    assert_eq!(
        bincode::serialized_size(&native_over_sync1).unwrap(),
        MAX_SYNC1_SINGLE_BLOCK_BYTES + 1
    );

    let candidate_ok = CandidateBlock {
        native: native_over_sync1,
        transfers: Vec::new(),
    };
    let encoded = candidate_ok
        .encode()
        .expect("CT1 CandidateBlock accepts native body in (10 MiB, 16 MiB]");
    assert!(encoded.len() <= CandidateBlock::MAX_WIRE_BYTES);
    let decoded = CandidateBlock::decode(&encoded).expect("CT1 CandidateBlock round-trip decode");
    assert_eq!(decoded.native.hash(), candidate_ok.native.hash());

    // 2. A native block of `MAX_NATIVE_BLOCK + 1` (16 MiB + 1 B) is rejected by
    //    CandidateBlock::encode() (which `ConfidentialLedger::stage` runs first).
    let memo_over_ct1_native =
        (MAX_NATIVE_BLOCK_BYTES as u64 + 1 - (block_non_tx_bytes(0) + 3_900)) as usize;
    let tx_over_ct1_native = sign_transfer(
        &pool,
        21,
        0,
        1,
        1,
        Some(memo_over_ct1_native),
        &ClusterTagVector::empty(),
    );
    let native_over_ct1 = BlockBuilder::build_direct(mint, vec![tx_over_ct1_native]);
    assert_eq!(
        bincode::serialized_size(&native_over_ct1).unwrap() as usize,
        MAX_NATIVE_BLOCK_BYTES + 1
    );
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
