# Historical Sync Single-Block Qualification (`sync/1` vs. Mainnet Block Bounds)

**Issue**: [#2065](https://github.com/botho-project/botho/issues/2065) (follow-up to [#2063](https://github.com/botho-project/botho/issues/2063) / PR [#2075](https://github.com/botho-project/botho/pull/2075))  
**Executable conformance & counterexample suite**: [`botho/tests/sync_single_block_bound.rs`](../../botho/tests/sync_single_block_bound.rs)  
**Evaluated baseline**: Protocol `10.0.0` (`botho/src/network/discovery.rs`, `KEM_CIPHERTEXT_ENFORCED = true`) and candidate confidential protocol `CT1` (`--features ct1`)

---

## 1. Verdict

**The single-block fit invariant does NOT hold on `/botho/sync/1.0.0` (`sync/1`).**

`sync/1` requires an entire historical `Block` wrapped in `SyncResponse::Blocks { blocks: vec![block], has_more }` to encode strictly below `MAX_RESPONSE_SIZE = 10 * 1024 * 1024` (`10,485,760` bytes), leaving at most **`10,485,746` bytes** for `bincode::serialized_size(&block)`. Under current Protocol `10.0.0` rules, a mainnet validator can validate and commit single blocks exceeding `10,485,746` bytes across **every** production validation and delivery path:

1. **Honest multi-validator SCP consensus on standard wallet transactions**: Two unmodified validators running `ConsensusConfig::default()` (`max_txs_per_slot = 100`, i.e. 1 coinbase + up to 99 transfers per validator) nominating `79 + 79 = 158` disjoint, mempool-admitted, standard `16`-input / `16`-output wallet transactions (`66,353` B each, `<= MAX_TRANSACTION_SIZE = 102,400` B) produce a **`10,490,127`-byte** block (`10,490,140`-byte `SyncResponse::Blocks >= MAX_RESPONSE_SIZE`). Similarly, a 5-validator committee nominating `81 + 80 + 80 + 80 + 80 = 401` standard `1`-input / `16`-output payout transactions (`26,153` B each) externalizes and commits a **`10,493,706`-byte** block (`10,493,719`-byte `SyncResponse::Blocks >= MAX_RESPONSE_SIZE`); with `495` (`5 * 99`) `16`-input / `16`-output transfers, the combined block reaches **`32,851,088` bytes** locally (or **`20,907,548` bytes** for `315` transfers under the `20 MiB` gossip limit).
2. **Gossip-relayed blocks (`BLOCKS_TOPIC` / `COMPACT_BLOCKS_TOPIC`)**: `NetworkDiscovery` permits blocks up to `MAX_BLOCK_SIZE = 20 * 1024 * 1024` (`20,971,520` bytes) — **twice** `sync/1`'s `10 MiB` limit. Every consensus-valid block in `[10,485,747, 20,971,520]` bytes is accepted over gossip and committed by `Ledger::add_block_with_emission`, then permanently fails `sync/1` catch-up with `Block at height <H> does not fit in a single sync/1 response`.
3. **Ledger consensus validation (`Ledger::add_block`)**: `Ledger::add_block` enforces **no** upper bound on serialized block bytes, transaction count, serialized transaction bytes, input count (`MAX_INPUTS` is non-consensus per ADR 0014), input ring length above `MIN_RING_SIZE = 20`, or `EncryptedMemo.ciphertext` byte length.
4. **Candidate confidential protocol (`CT1`, `--features ct1`)**:
   - On **`/botho/ct1-sync/{mainnet,testnet}/1.0.0`**, the single-block invariant **does hold**: `ConfidentialLedger::stage` executes `CandidateBlock::encode()?` as a consensus validity gate (`raw.len() <= CandidateBlock::MAX_WIRE_BYTES = 20 MiB`, inner `native <= MAX_NATIVE_BLOCK = 16 MiB`), and `ct_sync::wire::BlockCodec` accepts `Reply::Data` frames up to `1 + CandidateBlock::MAX_WIRE_BYTES` (`1 + 20,971,520` bytes, inclusive `<=`).
   - However, a CT1 ledger's inner `native: Block` (`<= 16 MiB`) is **not** bounded below `sync/1`'s `10 MiB` ceiling if ever served over `sync/1`.

Mainnet protocol freeze therefore requires an explicit protocol decision before launch (Section 5).

---

## 2. Exact Wire-Size Derivation (`bincode` + `SyncCodec`)

### 2.1 `sync/1` Framing and Response Envelope

`SyncCodec` (`botho/src/network/sync.rs`) serializes `SyncResponse` with `bincode::serialize` (standard `bincode` 1.x configuration: little-endian fixed-width integers, `u32` enum discriminants, `u64` sequence lengths, `u8` booleans/`Option` tags, substream-EOF delimited with 0 extra framing bytes). Both the archive batch builder (`bounded_blocks` in `botho/src/network/sync/blocks.rs`) and receiver (`SyncCodec::read_response`) reject at **`bytes >= MAX_RESPONSE_SIZE`** (strict `<`):

| Component | Wire Layout | Exact Bytes |
| --- | --- | ---: |
| `MAX_RESPONSE_SIZE` | Hard codec cutoff (`< 10 * 1024 * 1024`) | `10,485,760` (rejected) |
| Maximum valid `SyncResponse` payload | `MAX_RESPONSE_SIZE - 1` | `10,485,759` |
| `SyncResponse::Blocks` envelope | Variant tag `1u32` (`4` B) + `Vec<Block>` len `u64` (`8` B) + `has_more: bool` (`1` B) | `13` |
| **Maximum single-block `Block` payload on `sync/1`** | `(MAX_RESPONSE_SIZE - 1) - 13` | **`10,485,746`** |

### 2.2 `Block` Non-Transaction Components (Protocol `10.0.0`, `pq` Enabled)

Under `PROTOCOL_VERSION = "10.0.0"` with default `pq` features, `KEM_CIPHERTEXT_ENFORCED` is `true` (`botho/src/consensus/validation.rs`), requiring `Some([u8; 1088])` on every post-genesis coinbase and transaction output; V2 lottery payouts (`botho/src/ledger/lottery_v2.rs`) inherit `kem_ciphertext` from their winning UTXOs and are capped at `CANDIDATE_MAX_AWARDS = 4` (`winners_per_draw = 4`).

| `Block` Field | Exact `bincode` Layout | Exact Bytes |
| --- | --- | ---: |
| `header: BlockHeader` | `u32` (`4`) + 2 × `[u8; 32]` (`64`) + 4 × `u64` (`32`) + 2 × `[u8; 32]` (`64`) | `164` |
| `minting_tx: MintingTx` (post-genesis) | 2 × `u64` (`16`) + 4 × `[u8; 32]` (`128`) + `Some([u8; 1088])` (`1 + 8 + 1088`) + `[u8; 32]` (`32`) + 3 × `u64` (`24`) | `1,297` |
| `transactions` sequence prefix | `Vec<Transaction>` length (`u64`) | `8` |
| `lottery_outputs: Vec<LotteryOutput>` | `8` + `L` × (`[u8; 32]` + `u32` + `u64` + 2 × `[u8; 32]` + `Some([u8; 1088])`) = `8 + 1,205 * L` (`0 <= L <= 4`) | `8` (`L = 0`) to `4,828` (`L = 4`) |
| `lottery_summary: BlockLotterySummary` | 3 × `u64` (`24`) + `[u8; 32]` (`32`) | `56` |
| **Total non-transaction `Block` bytes** | `1,533 + 1,205 * L` | **`1,533`** (`L = 0`) to **`6,353`** (`L = 4`) |

### 2.3 `Transaction` Exact Wire Size vs. `Transaction::estimate_size()`

For a `Transaction` (`transaction/clsag/src/lib.rs`) with $I \ge 1$ inputs of ring sizes $R_1, \dots, R_I$ ($R_i \ge \text{MIN\_RING\_SIZE} = 20$) and $1 \le O \le \text{MAX\_OUTPUTS} = 16$ outputs (consensus-enforced by `Transaction::check_consensus_structure`, ADR 0014 / `#1684`):

- **`Transaction` fixed envelope**: `8` (`inputs` len) + `8` (`outputs` len) + `8` (`fee`) + `8` (`created_at_height`) + (`1` if `settlement.is_none()` else `9`) = **`33` B** (ordinary) or **`41` B** (settlement).
- **`ClsagRingInput(R)`**:
  - `ring: Vec<RingMember>`: `8 + 96 * R` B (`RingMember` = 3 × 32 = `96` B)
  - `key_image` + `commitment_key_image`: `32 + 32 = 64` B
  - `clsag_signature: Vec<u8>`: `8 + (32 + 32 * R)` B (exact length enforced by `ClsagRingInput::deserialize_clsag`)
  - `pseudo_output_amount: u64`: `8` B
  - **Exact input size**: $S_{\text{in}}(R) = 120 + 128 R$ bytes. At $R = 20$, **$S_{\text{in}}(20) = 2{,}680$ bytes**.
- **`TxOutput(M, T, D)`** (optional memo of $M$ bytes, $0 \le T \le \text{MAX\_CLUSTER\_TAGS} = 16$ cluster tags enforced by `#1857` Rule 1 `ClusterTagVector::is_valid`, optional `DecayState` $D \in \{0, 1\}$, and mandatory 1,088-byte ML-KEM-768 ciphertext):
  - Fixed keys & amount: `8 + 32 + 32 = 72` B
  - `e_memo`: `1` B (`None`) or `9 + M` B (`Some`; standard $M = \text{ENCRYPTED\_MEMO\_SIZE} = 66 \implies 75$ B)
  - `cluster_tags`: `8 + 12 * T + (1 if D == 0 else 21)` B (`9` B empty to `221` B with 16 tags + `Some(DecayState)`)
  - `kem_ciphertext`: `1 + 8 + 1,088 = 1,097` B
  - **Exact output size**: **`1,179` B** (minimal valid) to **`1,465` B** (maximal standard 66-B memo + 16 tags + `DecayState`).

> **Why `Transaction::estimate_size()` and `bth_transaction_types` constants do not bound wire size**:
> `Transaction::estimate_size()` budgets `700` B per input (omitting the 1,920 bytes of inline 20-member `RingMember` keys/commitments) and `120`–`186` B per output (omitting the 1,097-byte ML-KEM-768 envelope and up to 221 bytes of cluster tags):
>
> | Transaction Shape | `tx.estimate_size()` | Actual `bincode::serialized_size(&tx)` | Ratio (Actual / Estimated) |
> | --- | ---: | ---: | ---: |
> | Minimal valid (`1` ring-20 in, `1` out, no memo/tags) | `870` B | **`3,892` B** | **`4.47x`** |
> | Maximal standard wallet (`16` ring-20 in, `16` out, `66`-B memos, `16` tags + `DecayState`) | `14,226` B | **`66,353` B** | **`4.66x`** |

---

## 3. Regime Matrix and Why Prior Trials Did Not Trigger Failure

| Regime | Active Code Enforcement | Max `Block` Wire Size | Max `SyncResponse::Blocks` Size | Fits `sync/1` (`< 10,485,760` B)? | Threshold / Counterexample |
| --- | --- | ---: | ---: | :---: | --- |
| **Single-proposer gossip-bounded sub-regime** (`<= 99` transfers, each `<= 100 KiB`) | Holds **only** when a single default proposer (`max_txs_per_slot = 100`) decides the slot (or all validators nominate the same 99 txs) and every tx arrived via `TRANSACTIONS_TOPIC` (`<= 102,400` B) | `10,143,953` B (`6,575,300` B for 99 standard `66,353`-B wallet txs) | `10,143,966` B (`341,794` B below cutoff) | **Yes (sub-regime only)** | Explains why the 72-hour endurance run (max 14–15 txs/block) and the 26-block `#2063` restore trial observed no single-block `sync/1` failure |
| **Multi-validator SCP quorum on standard wallet txs** (`ConsensusConfig::default()`, `66,353`-B 16-in/16-out txs) | `ConsensusService` `combine_fn` (`botho/src/consensus/service.rs`) takes the **untruncated union** of confirmed nominations `Z` across validators (`<= V * 99` transfers) | `10,490,127` B at `158` txs (2 validators: `79 + 79`); `32,851,088` B at `495` txs (5 validators) | `10,490,140` B (`158` txs) to `32,851,101` B (`495` txs) | **NO** | **`158` standard 16-in/16-out wallet txs** across 2 default validators (`<= 20 MiB` gossip cap, committed by `Ledger::add_block`, rejected by `SyncCodec`) |
| **Nominal `MAX_TRANSACTIONS_PER_BLOCK = 5,000` budget** (even with *minimal* `3,892`-B 1-in/1-out txs) | Constant declared in `bth_transaction_types` (not enforced in `Ledger::add_block`) | `19,466,353` B (`4` awards, minimal txs) to `331,771,353` B (standard 16-in/16-out txs) | `19,466,366` B (minimal txs) | **NO** | **`2,693` minimal 1-in/1-out txs** with 4 awards (`10,491,422` B response) or **`2,694`** with 0 awards (`10,486,594` B response) |
| **Gossip-relayed blocks (`BLOCKS_TOPIC` / `COMPACT_BLOCKS_TOPIC`)** | `NetworkDiscovery` enforces `message.data.len() <= MAX_BLOCK_SIZE = 20 MiB` (`20,971,520` B) | `20,971,520` B | `20,971,533` B | **NO** (`2x` `sync/1` cap) | Any valid block in **`[10,485,747, 20,971,520]` B** gossips and commits on live validators, then bricks `sync/1` historical catch-up |
| **Pure consensus block validation (`Ledger::add_block`)** | `ValidationReads::validate_ordinary_block` + `lottery_v2::validate_block` | Unbounded by consensus rules (LMDB map / `u64` fee sum only) | Unbounded | **NO** | Even **1 signed transaction** committed at `S(block) = 10,485,747` B (`SyncResponse = 10,485,760` B) |
| **CT1 Confidential Candidate (`ConfidentialLedger` + `ct1-sync`)** | `ConfidentialLedger::stage` calls `CandidateBlock::encode()?` (`<= 20 MiB`, `native <= 16 MiB`); `ct_sync::wire::BlockCodec` reads `<= 1 + 20 MiB` | `20,971,520` B (`CandidateBlock`); `16,777,216` B (`native`) | `20,971,521` B on `ct1-sync` (limit `20,971,521` B inclusive) | **`ct1-sync`: YES**; **`sync/1`: NO** | Every valid `CandidateBlock` fits `ct1-sync`; inner `native` in `(10,485,746, 16,777,216]` B does not fit `sync/1` |

---

## 4. Constructive Proof Summary (`botho/tests/sync_single_block_bound.rs`)

Running `cargo test -p botho --test sync_single_block_bound` (and `--features ct1`) executes four deterministic proofs:

1. **`wire_size_formulas_match_production_bincode_and_expose_estimate_size_gap`**: Asserts all closed-form byte equations against `bincode::serialized_size` and production constants.
2. **`exact_sync1_codec_boundary_on_committed_blocks`**:
   - Commits a real signed, V2-lottery-sealed (`4` awards) block of **`10,485,746` bytes** (`SyncResponse::Blocks = 10,485,759 = MAX_RESPONSE_SIZE - 1`), round-trips it through `SyncCodec::write_response` / `SyncCodec::read_response`, and commits it on a syncing replica ledger.
   - Commits a 1-byte-larger valid block of **`10,485,747` bytes** (`SyncResponse::Blocks = 10,485,760 = MAX_RESPONSE_SIZE`, `<= MAX_BLOCK_SIZE`), proves `SyncCodec::read_response` aborts with `InvalidData("Response too large")`, and drives `ChainSyncManager` through `#2075` batch halving (`100 -> 50 -> 25 -> 12 -> 6 -> 3 -> 1`) to terminal `SyncState::Failed` (`"Block at height 1001 does not fit in a single sync/1 response"`).
3. **`unmodified_multi_validator_scp_quorum_commits_standard_wallet_block_exceeding_sync1`**: Verifies `Mempool::add_tx` and `Ledger::check_transfer_for_block` admission, nominates `81 + 80 + 80 + 80 + 80 = 401` standard `1`-input / `16`-output wallet transactions (`26,153` B each) plus 5 distinct RandomX PoW coinbases across a 5-validator (5-of-5 unanimous threshold) `ConsensusService` quorum with unmodified `ConsensusConfig::default()` (`max_txs_per_slot = 100`) after a ~10 s transient WAN delay advances SCP nomination rounds `1..=5`, externalizes all `402` SCP values (`<= MAX_SCP_MESSAGE_SIZE`), seals `4` V2 lottery outputs (`10,493,706` B block `<= MAX_BLOCK_SIZE`), commits via `Ledger::add_block`, and demonstrates `SyncCodec::read_response` rejection (`10,493,719 >= MAX_RESPONSE_SIZE`). (Test 1 additionally pins the 2-validator `79 + 79 = 158` threshold for `16`-input / `16`-output `66,353`-B wallet transactions: `10,490,127` B block / `10,490,140` B response.)
4. **`ct1_candidate_block_and_archive_bounds`** (`--features ct1`): Verifies `CandidateBlock::encode`/`decode` acceptance of a `10,485,747`-byte native body (`<= 20 MiB` `CandidateBlock::MAX_WIRE_BYTES`) and rejection at `16 MiB + 1` (`MAX_NATIVE_BLOCK + 1`).

---

## 5. Mainnet Protocol Freeze Options and Compatibility Plan

Regardless of which sync wire limit is chosen, **consensus block validation (`Ledger::add_block`) and SCP value combination (`combine_fn`) must enforce a deterministic upper bound on serialized block size**; without a consensus cap, any self-mining proposer or large quorum can commit a block exceeding any fixed transport frame.

Note on SCP determinism: `ConsensusValue` currently commits `(tx_hash, is_minting_tx, priority)` without byte size, so `combine_fn` cannot sum exact transaction byte lengths directly unless either:
- **(i)** per-transaction serialized size (`bincode::serialized_size(tx) <= MAX_TRANSACTION_SIZE`) plus structural caps (`EncryptedMemo.ciphertext.len() == ENCRYPTED_MEMO_SIZE`, `inputs.len() <= MAX_INPUTS`, `ring.len() == RING_SIZE`) are enforced in SCP intrinsic + block validation **and** `combine_fn` caps regular transfers per block at $N_{\max}$, or
- **(ii)** `ConsensusValue` commits `serialized_bytes: u32` (verified in `validity_fn`) so `combine_fn` enforces exact byte budgeting deterministically across all validators.

### Option A: Tighten Consensus Block Cap Under Existing `sync/1` (`< 10 MiB`)

- **Specification**:
  1. Enforce `bincode::serialized_size(block) <= MAX_CONSENSUS_BLOCK_BYTES` (e.g. `8 * 1024 * 1024 = 8,388,608` B, or up to `10,485,746` B) in `ValidationReads::validate_ordinary_header` and align `MAX_BLOCK_SIZE` in `bth_transaction_types` to that cap.
  2. Enforce `bincode::serialized_size(tx) <= MAX_TRANSACTION_SIZE` (`100 KiB`) and `e_memo.ciphertext.len() == ENCRYPTED_MEMO_SIZE` (`66` B) in `TransactionValidator::validate_transfer_tx` and `validate_ordinary_body`.
  3. Truncate `regular_txs` in `ConsensusService` `combine_fn` (after fee-priority sort, before canonical `Ord` sort) to `N_max <= 99` transfers (`6,353 + 99 * 102,400 = 10,143,953 <= 10,485,746` B, or `<= 80` transfers for an `8 MiB` cap).
- **Archive / relay compatibility**: **100% wire-compatible with `/botho/sync/1.0.0`** across both post-`#2075` archives/relays and pre-`#2075` protocol-10 nodes (with `#2075` batch halving handling multi-block batches).
- **Receiver resource bound**: Existing `10 MiB` substream cap preserved (`SyncCodec::read_response` should still switch from eager `vec![0u8; MAX_RESPONSE_SIZE]` pre-allocation to `io.take(MAX_RESPONSE_SIZE).read_to_end(&mut buf)` so small status/batch replies do not touch 10 MiB).
- **Trade-off**: Caps peak per-block throughput at ~80–99 max-sized transfers (or ~2,100 minimal 1-in/1-out transfers if byte-budgeted via `ConsensusValue`), half of the nominal `20 MiB` `MAX_BLOCK_SIZE` / CT1 `CandidateBlock::MAX_WIRE_BYTES`.

### Option B: Align Consensus Cap at `20 MiB` and Introduce `/botho/sync/2.0.0` (or Pre-Mainnet Reset Bump)

- **Specification**:
  1. Enforce `bincode::serialized_size(block) <= MAX_BLOCK_SIZE` (`20 * 1024 * 1024 = 20,971,520` B) as a consensus rule in `Ledger::add_block`, matching gossip (`BLOCKS_TOPIC`) and CT1 (`CandidateBlock::MAX_WIRE_BYTES = 20 MiB`), and bound `combine_fn` to `<= 198` (`100 KiB`-capped) transfers (`6,353 + 198 * 102,400 = 20,281,553 <= 20,971,520` B) or an exact `ConsensusValue` byte budget.
  2. Raise the sync codec ceiling above `MAX_BLOCK_SIZE + 13` (e.g. `MAX_RESPONSE_SIZE = MAX_BLOCK_SIZE as u64 + 64 * 1024 = 21,037,056` B) using incremental `AsyncReadExt::take` allocation (`ct_sync::wire::read_bounded` pattern) instead of upfront 20 MiB buffer allocation.
- **Archive / relay compatibility**:
  - **Pre-mainnet fresh-genesis protocol bump** (`PROTOCOL_VERSION` / `MIN_SUPPORTED_PROTOCOL_VERSION` major bump, standard pre-mainnet policy used in Protocols 6–10): safe to update in place because older-major peers are disconnected at version negotiation (`incompatible_peers`).
  - **In-place protocol-10 compatibility (if rolling across live protocol-10 nodes)**: must negotiate `/botho/sync/2.0.0` alongside `/botho/sync/1.0.0` (keep `bounded_blocks` target `< 10 MiB` on `sync/1` and allow up to `MAX_RESPONSE_SIZE_V2` on `sync/2`), because raising `bounded_blocks`'s batch limit directly on `sync/1` would cause updated archives to emit `> 10 MiB` multi-block batches that older `sync/1` relays reject with `ResponseTooLarge`.
- **Receiver resource bound**: Bounded strictly to `~20.06 MiB` per active outbound sync request (`1` active `GetBlocks` request in flight via `ChainSyncManager::pending_request`), matching the `20 MiB` gossipsub buffer and `ct1-sync`'s `20 MiB` `BlockCodec`.

### Option C: Chunked / Segmented Single-Block Transfer (`sync/2` Block Slices)

- **Specification**: Transfer blocks `>= 10 MiB` as content-addressed slices `(height, expected_hash, offset, max_bytes)` or `(header, tx_page)` verified against `block.hash()` / `header.tx_root` before invoking `Ledger::add_block`.
- **Assessment (not recommended on its own)**: `Ledger::add_block` validates and commits atomically over a complete `Block` (V2 `tx_root` commits all transactions and derived lottery records, and key-image / fee-floor checks span the block). Consequently, a receiver must still buffer the entire assembled block before commit — **chunking does not eliminate the need for a consensus serialized-block cap or lower peak receiver block memory**, while introducing partial-block reassembly state and unauthenticated-slice DoS handling before the final chunk arrives.

### Recommended Decision Path for Release Owners

1. **If mainnet launches on CT1 (`ConfidentialLedger` + `ct1-sync`)**: Retain `CandidateBlock::encode()?` (`<= 20 MiB`) in `ConfidentialLedger::stage` and `BlockCodec` (`<= 1 + 20 MiB`) on `/botho/ct1-sync/mainnet/1.0.0`, and **retire or forbid `sync/1` on post-fork heights** (or apply Option A/B to any pre-fork native `sync/1` segment).
2. **If mainnet launches on Protocol-10 native `Block` + `sync`**: Select **Option A** (if `<= 99` max-size txs / `< 10 MiB` block capacity is sufficient at launch with zero sync wire change) or **Option B** (if full `20 MiB` block capacity is desired, folded into the pre-mainnet freeze protocol version with `take()`-bounded `SyncCodec` reads).
3. **Post-decision release gate**: Once Option A or B is ratified and implemented, invert the counterexample assertion in `botho/tests/sync_single_block_bound.rs` into a positive CI invariant (`max_valid_encoded_single_block_response < MAX_RESPONSE_SIZE`) and run an end-to-end archive -> relay catch-up test over a maximum-legal-size committed block before closing `#2065`.
