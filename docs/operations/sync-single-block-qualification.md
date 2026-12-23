# Historical Sync Single-Block Qualification (`sync/1` Mainnet Invariant — Option A)

**Issue**: [#2065](https://github.com/botho-project/botho/issues/2065) (follow-up to [#2063](https://github.com/botho-project/botho/issues/2063) / PR [#2075](https://github.com/botho-project/botho/pull/2075) / baseline qualification PR [#2158](https://github.com/botho-project/botho/pull/2158))  
**Ratified decision**: **Option A** (consensus block/transaction/memo byte bounds + `<= 99` SCP transfer combiner cap + bounded incremental `io.take()` reads in `SyncCodec`)  
**Executable conformance suite**: [`botho/tests/sync_single_block_bound.rs`](../../botho/tests/sync_single_block_bound.rs)  
**Wire compatibility**: **100% live Protocol `10.0.0` (`/botho/sync/1.0.0`) compatible** — zero wire-framing or protocol-version break

---

## 1. Decision & Qualified Invariant

**The single-block fit invariant holds unconditionally on `/botho/sync/1.0.0` (`sync/1`).**

Every consensus-valid single `Block` that a Protocol `10.0.0` validator can accept or commit is guaranteed to serialize to at most **`10,485,746` bytes** (`MAX_SYNC1_SINGLE_BLOCK_BYTES`), so its 1-block historical sync envelope `SyncResponse::Blocks { blocks: vec![block], has_more }` serializes to at most **`10,485,759` bytes** (`MAX_RESPONSE_SIZE - 1`), strictly below `sync/1`'s `10 * 1024 * 1024` (`10,485,760` B) cutoff.

Option A was selected and implemented over Options B (`20 MiB` `/botho/sync/2.0.0`) and C (chunked block slices) so the invariant is enforced with **100% live Protocol `10.0.0` wire compatibility** across archives, relays, and validators:

1. **Consensus serialized-block ceiling (`<= 10,485,746` B)**:
   - `ValidationReads::validate_ordinary_header` (`botho/src/ledger/store/validation.rs`, invoked by `Ledger::add_block` and `Ledger::add_block_with_emission` before RandomX PoW and before the V2 lottery candidate scan) rejects any block with `bincode::serialized_size(block) > MAX_SYNC1_SINGLE_BLOCK_BYTES` (`10,485,746` B).
   - Compile-time asserted in `botho/src/network/sync.rs` against `MAX_RESPONSE_SIZE - 1 - SYNC1_BLOCKS_ENVELOPE_BYTES` (`10,485,760 - 1 - 13 = 10,485,746`).
2. **Consensus per-transaction & encrypted-memo wire bounds (`<= 102,400` B, `== 66` B)**:
   - `TransactionValidator::validate_transfer_tx` (`botho/src/consensus/validation.rs`), `ValidationReads::validate_ordinary_body`, and `ValidationReads::verify_transfer_for_block` (`botho/src/ledger/store/validation.rs`, shared with `#1920` `Ledger::check_transfer_for_block` and `Ledger::retain_block_valid_transfers`) reject:
     - any transfer with `bincode::serialized_size(tx) > MAX_TRANSACTION_SIZE as u64` (`102,400` B = `100 KiB`), and
     - any output carrying `Some(ref memo)` where `memo.ciphertext.len() != ENCRYPTED_MEMO_SIZE` (`66` B).
3. **Deterministic SCP transfer combiner & proposer cap (`<= 99` regular transfers)**:
   - `ConsensusService::combine_values` (`botho/src/consensus/service.rs`, wired as SCP's `combine_fn`) sorts confirmed regular transfers by `(Reverse(priority), tx_hash)`, deduplicates by `tx_hash`, and truncates to `MAX_CONSENSUS_TRANSFERS_PER_BLOCK = 99` transfers *before* canonical ascending `ConsensusValue::Ord` balloting.
   - `ConsensusService::propose_pending_values` applies the same `.min(MAX_CONSENSUS_TRANSFERS_PER_BLOCK)` ceiling so solo (`1-of-1`) proposers (even if configured with `max_txs_per_slot > 100`) and multi-validator SCP quorums have identical `99`-transfer block capacity.
   - Non-selected transfers remain queued in `pending_values` and `tx_cache` for subsequent slots.
4. **Bounded incremental `SyncCodec` receiver memory (`AsyncReadExt::take`)**:
   - `SyncCodec::read_response` and `SyncCodec::read_request` (`botho/src/network/sync.rs`) start from `Vec::new()` and read via `(&mut *io).take(MAX_RESPONSE_SIZE).read_to_end(&mut buf)` / `take(MAX_REQUEST_SIZE)`, eliminating the previous eager `10 MiB` (`vec![0u8; MAX_RESPONSE_SIZE]`) buffer zeroing on every ~44-byte `SyncResponse::Status` reply while still stopping after at most `MAX_RESPONSE_SIZE` bytes and preserving the typed `ResponseTooLarge` error cause used by `#2075` batch halving.

---

## 2. Exact Wire-Size Accounting (`bincode` + `SyncCodec`)

### 2.1 `sync/1` Framing and Single-Block Ceiling

`SyncCodec` (`botho/src/network/sync.rs`) and `bounded_blocks` (`botho/src/network/sync/blocks.rs`) use standard fixed-width `bincode` 1.x encoding and reject at **`encoded_len >= MAX_RESPONSE_SIZE`** (strict `<`):

| Component | Wire Layout | Exact Bytes |
| --- | --- | ---: |
| `MAX_RESPONSE_SIZE` | Hard `sync/1` codec cutoff (`< 10 * 1024 * 1024`) | `10,485,760` (rejected) |
| Maximum valid `SyncResponse` payload | `MAX_RESPONSE_SIZE - 1` | `10,485,759` |
| `SYNC1_BLOCKS_ENVELOPE_BYTES` | Variant tag `1u32` (`4` B) + `Vec<Block>` len `u64` (`8` B) + `has_more: bool` (`1` B) | `13` |
| **`MAX_SYNC1_SINGLE_BLOCK_BYTES`** | `(MAX_RESPONSE_SIZE - 1) - 13` | **`10,485,746`** |

### 2.2 `Block` Non-Transaction Components (Protocol `10.0.0`, `pq` Enabled)

Under `PROTOCOL_VERSION = "10.0.0"` (`KEM_CIPHERTEXT_ENFORCED = true`), every post-genesis coinbase, transfer output, and V2 lottery payout (`0 <= L <= CANDIDATE_MAX_AWARDS = 4`) carries `Some([u8; 1088])`:

| `Block` Field | Exact `bincode` Layout | Exact Bytes |
| --- | --- | ---: |
| `header: BlockHeader` | `u32` (`4`) + 2 × `[u8; 32]` (`64`) + 4 × `u64` (`32`) + 2 × `[u8; 32]` (`64`) | `164` |
| `minting_tx: MintingTx` (post-genesis) | 2 × `u64` (`16`) + 4 × `[u8; 32]` (`128`) + `Some([u8; 1088])` (`1,097`) + `[u8; 32]` (`32`) + 3 × `u64` (`24`) | `1,297` |
| `transactions` sequence prefix | `Vec<Transaction>` length (`u64`) | `8` |
| `lottery_outputs: Vec<LotteryOutput>` | `8 + 1,205 * L` (`0 <= L <= 4`) | `8` (`L = 0`) to `4,828` (`L = 4`) |
| `lottery_summary: BlockLotterySummary` | 3 × `u64` (`24`) + `[u8; 32]` (`32`) | `56` |
| **Total non-transaction `Block` bytes** | `1,533 + 1,205 * L` | **`1,533`** (`L = 0`) to **`6,353`** (`L = 4`) |

### 2.3 Per-Transaction and SCP Block Bounds

- **`Transaction` fixed envelope**: `33` B (ordinary) or `41` B (settlement).
- **`ClsagRingInput(R)`** ($R \ge \text{MIN\_RING\_SIZE} = 20$): $120 + 128 R$ bytes (`2,680` B at $R = 20$).
- **`TxOutput`** (optional fixed `66`-B `EncryptedMemo`, $0 \le T \le 16$ cluster tags, optional `DecayState`, mandatory `1,088`-B ML-KEM-768 ciphertext): **`1,179` B** (minimal) to **`1,465` B** (`66`-B memo + `16` tags + `DecayState`).
- **Consensus per-transaction ceiling**: `bincode::serialized_size(&tx) <= MAX_TRANSACTION_SIZE` (**`102,400` B**). Note that `Transaction::estimate_size()` (`870` B minimal, `14,226` B 16-in/16-out) remains a fee-curve weight unit only and is never used for wire-size enforcement.

| Bound / Regime | Active Enforcement | Max `Block` Bytes | Max 1-Block `SyncResponse::Blocks` | Headroom Below `MAX_RESPONSE_SIZE` (`10,485,760` B) |
| --- | --- | ---: | ---: | ---: |
| **SCP externalized block (99 standard 16-in/16-out wallet txs + 4 awards)** | `combine_values` (`<= 99`) + standard `66,353`-B wallet txs | `6,575,300` B | `6,575,313` B | `3,910,447` B |
| **SCP externalized block (99 max-valid `102,400`-B txs + 4 awards)** | `combine_values` (`<= 99`) + `check_transaction_size` (`<= 102,400` B) | **`10,143,953` B** | **`10,143,966` B** | **`341,794` B** |
| **Ledger consensus ceiling (`Ledger::add_block`)** | `validate_ordinary_header` (`<= MAX_SYNC1_SINGLE_BLOCK_BYTES`) | **`10,485,746` B** | **`10,485,759` B** | **`1` B (`MAX_RESPONSE_SIZE - 1`)** |
| **CT1 Confidential Candidate (`--features ct1`)** | `CandidateBlock::encode()` (`<= 20 MiB`, `native <= 16 MiB`) + `validate_ordinary_header` (`native <= 10,485,746` B) | `20,971,520` B (`CandidateBlock`); `10,485,746` B (`native`) | `ct1-sync`: `<= 20,971,521` B (`<=` limit); `sync/1` native: `<= 10,485,759` B | Fits both `ct1-sync` and `sync/1` |

Note that `MAX_BLOCK_SIZE = 20 * 1024 * 1024` (`20 MiB`) in `bth_transaction_types` is retained as the outer gossipsub (`BLOCKS_TOPIC`) and `CT1` `CandidateBlock::MAX_WIRE_BYTES` transport envelope (`MAX_SYNC1_SINGLE_BLOCK_BYTES < MAX_SNAPSHOT_TIP_BLOCK (16 MiB) < MAX_BLOCK_SIZE (20 MiB)`), so every consensus-valid native block passes gossip, snapshot tip serialization, and `sync/1` single-block catch-up.

---

## 3. Executable Conformance & Boundary Proofs

Running `cargo test -p botho --test sync_single_block_bound` (plus `--features ct1`) and the unit suites verifies every positive and negative boundary:

1. **`wire_size_formulas_and_option_a_single_block_invariant`**: Verifies all closed-form `bincode` component sizes against production structs and confirms `6,353 + 99 * 102,400 + 13 = 10,143,966 < MAX_RESPONSE_SIZE` and `MAX_SYNC1_SINGLE_BLOCK_BYTES + 13 = MAX_RESPONSE_SIZE - 1`.
2. **`consensus_and_ledger_reject_oversized_tx_and_invalid_encrypted_memo`**:
   - Commits an exact **`102,400`-byte** (`MAX_TRANSACTION_SIZE`) signed CLSAG transfer via `Mempool::add_tx`, `TransactionValidator::validate_transfer_tx`, `Ledger::check_transfer_for_block`, and `Ledger::add_block`.
   - Proves deterministic rejection of a **`102,401`-byte** (`MAX_TRANSACTION_SIZE + 1`) signed CLSAG transfer and **`0`-, `65`-, and `67`-byte** `EncryptedMemo`s across both SCP intrinsic validation and `Ledger::add_block`.
3. **`exact_sync1_single_block_ceiling_accepted_and_plus_one_byte_rejected`**:
   - Constructs a V2-lottery-sealed (`4` awards) block of exact size **`10,485,746` bytes** (`MAX_SYNC1_SINGLE_BLOCK_BYTES`) out of 100% valid `<= 26,153`-B ring-20 transfers, commits it via `Ledger::add_block`, serves it through `SyncResponse::from_ledger_blocks` (`bounded_blocks`), round-trips `SyncCodec` (`10,485,759 == MAX_RESPONSE_SIZE - 1`), and drives `ChainSyncManager` on a follower replica ledger to `SyncState::Synced`.
   - Constructs a 1-byte-larger V2-lottery-sealed block of **`10,485,747` bytes** (`MAX_SYNC1_SINGLE_BLOCK_BYTES + 1`) whose individual transfers all pass per-tx validation, and proves `Ledger::add_block` deterministically rejects it before PoW or candidate scanning.
4. **`multi_validator_scp_quorum_truncates_5x100_max_transfers_to_99_and_syncs_cleanly`**:
   - Submits `5 x 100 = 500` distinct valid `102,400`-byte transfers + `5` distinct RandomX PoW coinbases across a 5-validator (`5-of-5`) `ConsensusService` SCP quorum, verifies `ConsensusService::combine_values` and live round-5 SCP externalization deterministically select the `99` highest-fee-priority transfers in canonical order, commits the `10,143,953`-byte block (`4` V2 lottery awards), and syncs a follower replica ledger to `SyncState::Synced` over `SyncCodec` (`10,143,966 < MAX_RESPONSE_SIZE`).
5. **`network::sync::tests::test_codec_bounded_take_reads_stop_at_exact_limit`**:
   - Verifies `SyncCodec::read_response` and `SyncCodec::read_request` decode small replies without upfront 10 MiB allocation, accept `MAX_RESPONSE_SIZE - 1`, and reject streams `>= MAX_RESPONSE_SIZE` / `>= MAX_REQUEST_SIZE` with `ResponseTooLarge` preserved after reading at most `MAX_RESPONSE_SIZE` / `MAX_REQUEST_SIZE` bytes from the underlying stream.
