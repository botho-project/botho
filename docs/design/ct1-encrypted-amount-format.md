# CT1 encrypted amount and memo format — Revision 1

**Status: frozen candidate wire and KDF specification (Revision 1); reviewed for inactive client implementation ([#1308](https://github.com/botho-project/botho/issues/1308)) and consumer migration ([#1309](https://github.com/botho-project/botho/issues/1309)); not a mainnet or testnet activation.**

This document resolves [#2053](https://github.com/botho-project/botho/issues/2053) by pinning **CT1 Opening Format Revision 1** (`context_version = 1`, `BCT1` policy revision `1`) from §5 of the [proposed CT1 transaction contract](ct-transaction-contract.md) and recording its independent internal cryptographic and API review. Deployed protocol `10.0.0` continues to use public amounts and legacy 66-byte ECDH memos until all [#902](https://github.com/botho-project/botho/issues/902) and [#904](https://github.com/botho-project/botho/issues/904) rollout gates pass.

Executable verification of every byte offset, intermediate key/nonce, commitment check, and rejection rule in this specification lives in [`botho/tests/ct1_spec_vectors.rs`](../../botho/tests/ct1_spec_vectors.rs) and the inactive reference crate [`scripts/research/ct-opening/`](../../scripts/research/ct-opening/README.md) (`bth-ct-opening-reference`).

---

## 1. Pinned wire specification and domain boundaries

All multi-byte integers are fixed-width unsigned little-endian (`LE`). Variable-width encodings (`bincode`, `usize`, protobuf varints, JSON numbers) and implicit optional fields are forbidden.

### 1.1 Enclosing transaction context and network magic binding

An ordinary encrypted output record never stands alone on the network: it appears at 0-based position `j` (`0 <= j < output_count`, `1 <= output_count <= 16`) inside an authenticated `BCT1` transaction body whose prefix commits:

| Enclosing `BCT1` prefix field | Type / width | Revision 1 constraint |
|---|---|---|
| `magic` | `[u8; 4]` | Exact ASCII `BCT1` (`42 43 54 31`) |
| `network` | `u32` LE (`4` B) | `u32::from_le_bytes(Network::magic_bytes())`: Mainnet `BTHM` = `0x4D485442` (wire bytes `42 54 48 4d`), Testnet `BTHT` = `0x54485442` (wire bytes `42 54 48 54`), isolated offline test fixtures = `90` (`0x0000005A`, wire bytes `5a 00 00 00`) |
| `genesis` | `[u8; 32]` | 32-byte genesis block hash of the selected chain |
| `policy_hash` | `[u8; 32]` | `SHA256("BOTHO_CT1_POLICY\0" \|\| revision:u32LE(1) \|\| ...)` ([CT1 contract §4](ct-transaction-contract.md#4-statement-witness-and-complete-transaction-linkage)) |
| `token` | `u64` LE (`8` B) | Must equal `0` (Token 0); non-zero values reject |
| `output_count` | `u8` (`1` B) | `1..=16`; output index `j` is the 0-based body position `0..output_count` |

Callers pass `(network, genesis, j, bridge_domains)` from the authenticated enclosing transaction and parent ledger into the output decoder and opener.

### 1.2 Token-0 Pedersen commitment generators (`C = v * H + b * G`)

Botho commits an unsigned 64-bit picocredit amount `v` (`0 <= v <= 2^64 - 1`) with canonical Ristretto blinding scalar `b` (`0 <= b < l`, where `l = 2^252 + 27742317777372353535851937790883648493`) using Botho's existing Token-0 `PedersenGens` from `bth_crypto_ring_signature::generators(0)` (`Commitment::new(v, b, &generators(0))`):

```text
C = v * H + b * G
```

> **Generator ordering warning for wallet implementers:** Many external papers write `v * G + b * H`. In Botho's codebase (`crypto/ring-signature/src/ring_signature/mod.rs`), `G` (`PedersenGens::B_blinding`) is the Ristretto basepoint used for **blinding scalars and spend keys**, and `H` (`PedersenGens::B`) is the hash-to-Ristretto Token-0 **amount generator** (`RistrettoPoint::from_uniform_bytes(Blake2b512("mc_onetime_key_hash_to_point" || compress(G)))`). Swapping `G` and `H` breaks commitment verification and conservation `sum(P_i) - sum(C_out_j) - fee * H = O`.

Pinned compressed 32-byte Ristretto generator encodings:

| Symbol | Codebase path | Compressed 32-byte Ristretto hex |
|---|---|---|
| `G` (blinding base) | `generators(0).B_blinding` (`RISTRETTO_BASEPOINT_POINT`) | `e2f2ae0a6abc4e71a884a961c500515f58e30b6aa582dd8db6a65945e08d2d76` |
| `H` (Token-0 amount base) | `generators(0).B` | `806024d8f41f25e280a0ca45fa2fa28c0529f7b0cbaf182dc195fa23cc58c82b` |

### 1.3 Byte-level wire layout of an ordinary CT1 output (`Ct1OrdinaryOutput`)

Every ordinary `BCT1` output record consists of the following fields in exact order, with zero padding between fields:

| Order | Field | Width (bytes) | Byte offset (`memo_mode = 0` / `memo_mode = 2`) | Specification and validation rules |
|---:|---|---:|---|---|
| 1 | `target_key` (`P`) | `32` | `0..32` | Canonical compressed Ristretto one-time spend public key. Must decompress canonically and **must not** be the identity point (`[0x00; 32]`). |
| 2 | `ephemeral_key` (`R`) | `32` | `32..64` | Canonical compressed Ristretto ephemeral DH public key (`R = r * D`). Must decompress canonically and **must not** be identity (`[0x00; 32]`). |
| 3 | `amount_commitment` (`C`) | `32` | `64..96` | Canonical compressed Ristretto commitment `C = v * H + b * G`. Must decompress canonically. Identity (`[0x00; 32]`) **is** permitted at the codec layer (valid when `v = 0, b = 0`); transaction-level dust/zero policy is enforced separately. |
| 4 | `kem_ciphertext` (`ct_kem`) | `1,088` | `96..1184` | FIPS 203 ML-KEM-768 ciphertext encapsulated to the recipient address's 1,184-byte ML-KEM-768 public key. |
| 5 | `amount_box` | `72` | `1184..1256` | ChaCha20-Poly1305 ciphertext (`56` B) followed by its 16-byte Poly1305 authentication tag (`16` B). |
| 6 | `memo_mode` | `1` | `1256..1257` | `0x00` = absent (`0` memo bytes follow); `0x02` = CT1 hybrid AEAD memo (`82` bytes follow). `0x01` (legacy 66-byte ECDH AES-CTR) and `0x03..=0xFF` **must reject** (`InvalidRecord`). |
| 7 | `memo_ciphertext` | `0` or `82` | absent / `1257..1339` | Present iff `memo_mode == 0x02`. ChaCha20-Poly1305 ciphertext (`66` B) followed by its 16-byte Poly1305 tag (`16` B). |
| 8 | `tag_count` (`t`) | `1` | `1257..1258` / `1339..1340` | Number of public EpochOrigin tag entries. Must satisfy `0 <= t <= 32`; `t > 32` **must reject** before vector allocation. |
| 9 | `tags` | `45 * t` (`0..=1440`) | `1258..1258+45t` / `1340..1340+45t` | `t` fixed 45-byte entries: `origin:[u8; 41]` (`kind:u8 \|\| domain:[u8; 32] \|\| epoch:u64LE`) followed by `weight:u32LE`. Must satisfy strict ascending 41-byte lexicographic order (`tags[k].origin < tags[k+1].origin`), `kind == 0` (`domain == genesis`) or `kind == 1` (`domain in bridge_domains`), `1 <= weight <= 1_000_000`, and checked `sum(weight) <= 1_000_000`. |
| 10 | `context_length` | `2` | `+0..+2` after `tags` | `u16` LE. Generic outer context cap is `128` bytes; for an ordinary `BCT1` output, `context_length` **must equal `5`** (`05 00`). |
| 11 | `context` | `5` | `+2..+7` after `tags` | `discriminator:u8 (0x00) \|\| original_index:u32LE (j)`. `discriminator` **must equal `0x00`** and `original_index` **must equal** the 0-based output position `j` (`0 <= j <= 15`). |

**Pinned record length bounds:**
- Minimum ordinary record (`memo_mode = 0`, `tag_count = 0`): **`1,265` bytes**.
- Minimum ordinary record with memo (`memo_mode = 2`, `tag_count = 0`): **`1,347` bytes**.
- Single-tag ordinary record with memo (`memo_mode = 2`, `tag_count = 1`, §4 vector): **`1,392` bytes**.
- Maximum ordinary record (`memo_mode = 2`, `tag_count = 32`): **`2,787` bytes**.
- Generic outer output-envelope ceiling (`memo_mode = 2`, `tag_count = 32`, `context_length = 128`): **`2,910` bytes**.

### 1.4 Domain separation: ordinary encrypted outputs vs lottery payouts and public boundary records

CT1 maintains strict type and context separation between private ordinary transfers and public boundary awards:

1. **Ordinary payment outputs (`discriminator = 0x00`, 5-byte context `0x00 || j:u32LE`):**
   Created only inside `BCT1` transfer transactions. Carry fresh per-output `(R, ct_kem)`, hidden commitment `C = v * H + b * G` (`b != 0` in normal sends), `amount_box` (`72` B), and optional `memo_ciphertext` (`82` B). Spending a lottery output in a `BCT1` transaction creates ordinary outputs with `discriminator = 0x00`; descendants never inherit lottery tweak lineage.
2. **Lottery V2 payout outputs (`discriminator = 0x02`, 37-byte context `0x02 || base_index:u32LE || cumulative_tweak:[u8; 32]`):**
   Public redistribution records in the block's bounded payout section ([#1286](https://github.com/botho-project/botho/issues/1286) / [#1293](https://github.com/botho-project/botho/issues/1293), `bth_transaction_clsag::lottery_v2::Context`). Because block producers do not know the winning output's DH/KEM secrets, a lottery payout **has no `amount_box` and no `memo_ciphertext`**. Its awarded amount `v` is public, its ledger commitment is deterministically `C = v * H` (zero blinding `b = 0`), it copies the winning UTXO's `(R, ct_kem)` byte-for-byte, and it tweaks `target_key` by a canonical non-zero scalar `cumulative_tweak < l`. The ordinary `Ct1OrdinaryOutput` parser **must reject** `discriminator = 0x02` (and any `context_length != 5`).
3. **Coinbase and public bridge issuance boundary records:**
   Separately typed consensus records with publicly verified amounts and openings ([ADR 0004](../decisions/0004-privacy-boundary-architecture.md)). Never decoded as `Ct1OrdinaryOutput`.

---

## 2. Hybrid key derivation, nonces, plaintexts, and associated data

### 2.1 Sender recipient-address validation and hybrid stealth target key

Given recipient subaddress `(C_sub, D_sub, ek_kem)` and output index `j` (`0 <= j <= 15`):

1. Verify `C_sub` (subaddress view public key) and `D_sub` (subaddress spend public key) are canonical compressed Ristretto points and **non-identity** (`!= [0x00; 32]`).
2. Verify `ek_kem` is `1,184` bytes and passes the FIPS 203 §7.2 encapsulation-key modulus check: decode the first `1,152` bytes as `384` pairs of 12-bit little-endian coefficients (`lo = b0 | ((b1 & 0x0f) << 8)`, `hi = (b1 >> 4) | (b2 << 4)`) and require every coefficient `< 3329` (bytes `1152..1184` hold the unconstrained 32-byte matrix seed `rho`). Reject malformed keys before encapsulation.
3. Sample fresh OS-random ephemeral scalar `r <-$ Z_l \ {0}` (`ephemeral_key = compress(r * D_sub) != [0x00; 32]`), fresh OS-random blinding scalar `b <-$ Z_l`, and fresh OS-random ML-KEM-768 encapsulation `(ct_kem, K_kem) = ML-KEM-768.Encaps(ek_kem)` (`|ct_kem| = 1088`, `|K_kem| = 32`).
4. Compute the classical ECDH shared point:
   - Sender: `DH = compress(r * C_sub)` (`32` bytes).
   - Recipient (with root view private scalar `a`, where `C_sub = a * D_sub`): `DH = compress(a * decompress(R))` (`32` bytes). Reject if `DH == [0x00; 32]`.
5. Compute the existing protocol 6.0.0 hybrid stealth scalar and one-time target key (unchanged from `bth_crypto_ring_signature::onetime_keys`):
   ```text
   s_stealth  = Blake2b-512("bth_hybrid_pq_stealth_scalar_v1" || DH[32] || K_kem[32] || j:u32LE) mod l
   target_key = compress(s_stealth * G + D_sub)
   ```

### 2.2 Frozen hybrid AEAD key and nonce schedule (RFC 5869 HKDF-SHA256)

Amount and memo encryption **must not** reuse `s_stealth` (which reduces modulo `l`) and **must not** derive keys from `DH` or `K_kem` alone. Both secrets enter a fixed 64-byte input keying material buffer:

```text
IKM[64]    = DH[32] || K_kem[32]
PRK[32]    = HKDF-Extract-SHA256(salt = genesis[32], ikm = IKM[64])
suffix[68] = ephemeral_key[32] || target_key[32] || j:u32LE
```

From `PRK` and `suffix`, derive disjoint 32-byte ChaCha20-Poly1305 keys via RFC 5869 `HKDF-Expand-SHA256` and disjoint 12-byte nonces via truncated `SHA-256` (every ASCII label includes its trailing NUL byte `\0`):

| Purpose | Derivation formula | Output length |
|---|---|---:|
| `amount_key` | `HKDF-Expand-SHA256(PRK, "BOTHO_CT1_AMOUNT_KEY\0" \|\| suffix[68], 32)` | `32` B |
| `amount_nonce` | `SHA256("BOTHO_CT1_AMOUNT_NONCE\0" \|\| suffix[68])[0..12]` | `12` B |
| `memo_key` | `HKDF-Expand-SHA256(PRK, "BOTHO_CT1_MEMO_KEY\0" \|\| suffix[68], 32)` | `32` B |
| `memo_nonce` | `SHA256("BOTHO_CT1_MEMO_NONCE\0" \|\| suffix[68])[0..12]` | `12` B |

> **Mandatory fresh-randomness invariant across retries:** Because `(amount_key, amount_nonce)` and `(memo_key, memo_nonce)` are deterministic functions of `(r, K_kem, recipient, j, genesis)`, a sender **must never** reuse `(r, ct_kem, K_kem)` with modified plaintexts, blindings, commitments, or tags. When re-proving a transaction across a parent-height change ([#2070](https://github.com/botho-project/botho/issues/2070) / [#2076](https://github.com/botho-project/botho/pull/2076)), the wallet must either retain the already-sealed `Ct1OrdinaryOutput` byte-for-byte (when output amounts, blindings, tags, and memos are unchanged) or draw fresh OS-random `(r, ML-KEM-768.Encaps)` via `seal()`.

### 2.3 Acyclic associated data (`core_AD` and `memo_AD`) and plaintext layouts

Define `output_core_without_boxes` as the canonical serialization of `Ct1OrdinaryOutput` omitting **both** `amount_box` (`72` B) and `memo_ciphertext` (`82` B), while **retaining** `memo_mode` (`1` B), `tag_count`, `tags`, `context_length` (`05 00`), and `context` (`00 || j:u32LE`). Its length is `1,193 + 45 * tag_count` bytes.

1. **Amount AEAD (`amount_box`, `72` bytes = `56` B body + `16` B Poly1305 tag):**
   - Associated data (`1,233 + 45 * tag_count` bytes):
     ```text
     core_AD = network:u32LE (4) || genesis:[u8; 32] (32) || j:u32LE (4) || output_core_without_boxes
     ```
   - 56-byte `amount_plaintext`:
     | Slice | Field | Encoding and required value |
     |---|---|---|
     | `0..8` | `token` | `u64` LE; must equal `0` (`00 00 00 00 00 00 00 00`) |
     | `8..16` | `amount` (`v`) | `u64` LE picocredits (`0..=u64::MAX`) |
     | `16..48` | `blinding` (`b`) | Canonical 32-byte little-endian Ristretto scalar (`b < l`) |
     | `48..52` | `original_index` | `u32` LE; must equal `j` |
     | `52..56` | `context_version` | `u32` LE; must equal `1` (`01 00 00 00`) for CT1 Revision 1 |
   - Encrypt with IETF ChaCha20-Poly1305 (`chacha20poly1305` RFC 8439, 96-bit nonce, 128-bit tag) under `(amount_key, amount_nonce, core_AD)`.

2. **Optional Memo AEAD (`memo_ciphertext`, `82` bytes = `66` B body + `16` B Poly1305 tag, iff `memo_mode == 0x02`):**
   - Associated data (`1,323 + 45 * tag_count` bytes, computed **after** `amount_box`):
     ```text
     memo_AD = "BOTHO_CT1_MEMO_AD\0" (18) || core_AD || amount_box[72]
     ```
   - 66-byte `memo_plaintext`:
     | Slice | Field | Encoding and consumer semantics |
     |---|---|---|
     | `0..2` | `memo_type` | Raw 2-byte type tag (`[0x00, 0x00]` unused, `[0x01, 0x00]` authenticated sender, `[0x02, 0x00]` destination / bridge order; other values preserved as authenticated opaque bytes) |
     | `2..66` | `memo_payload` | Raw 64-byte binary payload; **no** UTF-8 coercion, trimming, or NUL truncation. Bridge order matching (`destination_memo()`) requires `memo_type == [0x02, 0x00]`. |
   - Encrypt with IETF ChaCha20-Poly1305 under `(memo_key, memo_nonce, memo_AD)`.

3. **Mandatory sender self-check:** Before returning a sealed record and prover witness, the sender **must** run the full box decryption and commitment recomputation locally (`open_boxes`) and abort on any mismatch.

---

## 3. Recipient verification, rejection matrix, and legacy distinction

### 3.1 Recipient verification sequence

A recipient wallet scanning or opening a `Ct1OrdinaryOutput` at authenticated `(network, genesis, j, bridge_domains)` **must** execute these checks in order and return **no** plaintext or spendable balance if any check fails:

1. **Wire and structural validation (`InvalidRecord`):** Parse exact field widths; reject truncation or trailing bytes; verify `j < 16`, canonical non-identity `target_key` and `ephemeral_key`, canonical `amount_commitment` (identity allowed), `memo_mode in {0x00, 0x02}`, `tag_count <= 32`, strictly ascending unique 41-byte origins in `(genesis, bridge_domains)` with `1 <= weight <= 1_000_000` and `sum(weight) <= 1_000_000`, `context_length == 5`, `discriminator == 0x00`, and `context.original_index == j`.
2. **ML-KEM-768 decapsulation and subaddress target match:** Compute `K_kem = ML-KEM-768.Decaps(dk_kem, kem_ciphertext)` (`32` B) and `DH_cand = a * R`. Recover `D' = decompress(target_key) - Hs("bth_hybrid_pq_stealth_scalar_v1" || compress(DH_cand) || K_kem || j:u32LE) * G`. Look up `compress(D')` in the wallet's precomputed subaddress table `{D_sub -> subaddress_index}`. If absent, return `Ok(None)` during block scanning (or `Err(InvalidOpening)` when opening against a specific expected subaddress).
3. **Non-identity DH and KDF extraction (`InvalidOpening`):** Verify `compress(DH_cand) != [0x00; 32]`; extract `PRK` from `IKM = compress(DH_cand) || K_kem` with `salt = genesis`.
4. **Amount AEAD authentication and plaintext invariants (`InvalidOpening`):** Authenticate and decrypt `amount_box` under `(amount_key, amount_nonce, core_AD)` into a zeroizing 56-byte buffer. Verify `token == 0`, `original_index == j`, `context_version == 1`, and `Scalar::from_canonical_bytes(blinding)` succeeds (`b < l`).
5. **Pedersen commitment verification (`InvalidOpening`):** Recompute `C' = compress(v * H + b * G)` with Token-0 generators (`§1.2`) and require `C' == amount_commitment`. A mismatch means the sender encrypted garbage opening data; the output carries **zero** spendable wallet balance.
6. **Atomic memo AEAD authentication (`InvalidOpening`):** If `memo_mode == 0x02`, authenticate and decrypt `memo_ciphertext` under `(memo_key, memo_nonce, memo_AD)` into a zeroizing 66-byte buffer. If memo authentication fails, **fail the entire opening** (`Err(InvalidOpening)`); never credit the amount with a dropped or unauthenticated memo.
7. **Spend-key consistency (`recover_spend`):** When deriving the one-time private signing key `x = s_stealth + d_sub (mod l)`, verify `compress(x * G) == target_key` before returning `(Opening, x)`.

### 3.2 Malformed and adversarial record rejection summary

| Fault class | Failing check | Required outcome |
|---|---|---|
| Truncated input, trailing bytes, `j >= 16`, `tag_count > 32` | Cursor / bound check (step 1) | `Err(InvalidRecord)` before crypto |
| Non-canonical Ristretto encoding or identity `target_key` / `ephemeral_key` | Point decompression (step 1) | `Err(InvalidRecord)` |
| `memo_mode == 1` (legacy 66 B memo) or `memo_mode >= 3` | Mode dispatch (step 1) | `Err(InvalidRecord)`; no legacy fallback |
| `context_length != 5`, `discriminator == 2` (lottery), or `context.index != j` | Context check (step 1) | `Err(InvalidRecord)` |
| Duplicate, unsorted, zero-weight, `> 1_000_000` sum, or unknown-domain tags | Tag check (step 1) | `Err(InvalidRecord)` |
| Corrupted `kem_ciphertext` (valid 1,088 B length) or wrong recipient ML-KEM key | FIPS 203 implicit rejection yields `K' != K_kem`, shifting `D'` (step 2) or failing Poly1305 (step 4) | `Ok(None)` in scan / `Err(InvalidOpening)` in targeted open |
| Wrong `network`, wrong `genesis`, wrong `j`, or tampered `tags` / `memo_mode` / `commitment` | `core_AD` mismatch in Poly1305 (step 4) | `Err(InvalidOpening)` |
| Stripped memo (`memo_mode` altered `2 -> 0` and 82 B removed) | `memo_mode` bound inside `core_AD` of `amount_box` (step 4) | `Err(InvalidOpening)` |
| Spliced or tampered `memo_ciphertext` or swapped amount/memo domain | `memo_AD` binds `amount_box` + distinct key/nonce labels (step 6) | `Err(InvalidOpening)` (whole open rejected) |
| Valid AEAD tag over `token != 0`, `b >= l`, `original_index != j`, `context_version != 1`, or `v * H + b * G != C` | Post-decryption invariant and commitment check (steps 4–5) | `Err(InvalidOpening)`; zero balance credited |

### 3.3 Distinguishing legacy/public outputs from CT1 records

Wallets, bridge watchers, and RPC consumers **must** dispatch strictly on the authenticated enclosing transaction/ledger schema version:
- **Pre-CT1 (`Transaction` / `TxOutput` through protocol `10.0.0`):** Carries plaintext `amount: u64` and `e_memo: Option<EncryptedMemo>` (`66` B unauthenticated ECDH-only HKDF-SHA512 / AES-256-CTR via `decrypt_memo`). Decoded exclusively through the legacy reader, which carries no post-quantum memo confidentiality claim.
- **CT1 (`BCT1` magic / versioned ledger schema):** Carries `Ct1OrdinaryOutput` (`1,265..=2,787` B) for ordinary transfers and typed public boundary records for coinbase, bridge issuance, and `LotteryV2` awards. Never infer legacy vs CT1 from record byte length, and never fall back to `decrypt_memo` on an AEAD or ML-KEM failure.

---

## 4. Worked byte-level test vector (ordinary output with memo)

This vector represents an ordinary CT1 Revision 1 payment output at body index `j = 1` transferring **`1.25 BTH` (`1,250,000,000,000` picocredits)** to subaddress `0` of a deterministic test account, carrying **1 domestic EpochOrigin tag** (`epoch = 0`, `weight = 950,000`) and a **mode-2 destination memo** (`[0x02, 0x00]` + 64-byte binary bridge order payload). Every value below is verified in [`botho/tests/ct1_spec_vectors.rs`](../../botho/tests/ct1_spec_vectors.rs) against `bth-ct-opening-reference`, `bth-crypto-ring-signature`, `bth-crypto-pq`, `bth-account-keys`, `hkdf`, and `chacha20poly1305`.

> **Test-only keys:** All secret scalars and seeds below are public specification fixtures on isolated network ID `90`. Never use them for real funds.

### 4.1 Inputs and recipient address keys

| Parameter | Value / encoding |
|---|---|
| `network` | `90` (`u32` LE hex: `5a000000`) |
| `genesis` | `[0x35; 32]` (`3535353535353535353535353535353535353535353535353535353535353535`) |
| `output_index` (`j`) | `1` (`u32` LE hex: `01000000`) |
| Account root `view_private` (`a`) | `Scalar::from(3u64)` (`0300000000000000000000000000000000000000000000000000000000000000`) |
| Account root `spend_private` | `Scalar::from(5u64)` (`0500000000000000000000000000000000000000000000000000000000000000`) |
| Subaddress `0` `spend_private` (`d_0`) | `e93541f0e430dd1c4d834b017fcf6048e108106b36a9e508a723aeaac78aaf07` |
| Subaddress `0` `spend_public` (`D_0`) | `443bce0a046f294277b85c048c77be86deacc6d1fd4a42a2e6a71a943e81263d` |
| Subaddress `0` `view_public` (`C_0 = a * D_0`) | `02e26fa5b86479b395d95aaa9c4106def36b86ab17cab2c9d7d111cd2eab4712` |
| Recipient ML-KEM-768 keypair | `MlKem768KeyPair::from_seed(&[0x42; 32])` (`SHA256(ek_kem)` = `c26fd76b17dd6308177ad6836daebe1abcff186ac4b8fe8c1443432bf4ad9b34`) |
| Sender ephemeral scalar (`r`) | `Scalar::from(29u64)` (`1d00000000000000000000000000000000000000000000000000000000000000`) |
| Amount (`v`) | `1_250_000_000_000` picocredits (`u64` LE hex: `0054ce0923010000`) |
| Blinding scalar (`b`) | `Scalar::from(31u64)` (`1f00000000000000000000000000000000000000000000000000000000000000`) |
| Tag `0` (`origin` `41` B, `weight` `4` B) | `kind = 0x00`, `domain = [0x35; 32]`, `epoch = 0u64` (`0000000000000000`), `weight = 950_000` (`f07e0e00`) |
| Memo plaintext (`66` B) | `0200` + ASCII `"ct1-rev1-order:01234567-89ab-cdef-0123-456789abcdef"` (`51` B) + `13` zero bytes (`0x00`) |

### 4.2 Derived points, hybrid KDF intermediates, plaintexts, and AEAD boxes

| Intermediate / field | Exact hex value |
|---|---|
| `ephemeral_key` (`R = r * D_0`, `32` B) | `62f68be619e1b660754e2c1d7792ea5d0950cc33dd108e1706a8316d7f69037f` |
| `DH` (`compress(r * C_0) == compress(a * R)`, `32` B) | `fc1a5a8484ea0f7981ffaaa31e72a65cf4755a05d8de442845116de171730114` |
| `K_kem` (`ML-KEM-768.Decaps(dk, ct_kem)`, `32` B) | `7f391659e21b152cf18ced057bd264aa4091c02cf592e9a41a54ab32515218ca` |
| `s_stealth` (`32` B canonical scalar) | `9a933a05dd9790fe8e2b90f97b85cef65c1d0f0f954e570afda5ecbb3e09d70a` |
| `target_key` (`P = s_stealth * G + D_0`, `32` B) | `548d43b4dbdb82186c103ccd3d39fc414245ccc7186758d3b107e8666a406d5f` |
| `amount_commitment` (`C = v * H + b * G`, `32` B) | `eec937e7e1db3d7ed9d8d84b404cc13c0352ce1e728905c383275d741638f221` |
| `IKM` (`DH \|\| K_kem`, `64` B) | `fc1a5a8484ea0f7981ffaaa31e72a65cf4755a05d8de442845116de1717301147f391659e21b152cf18ced057bd264aa4091c02cf592e9a41a54ab32515218ca` |
| `PRK` (`HKDF-Extract(genesis, IKM)`, `32` B) | `411c6e9bbc62dc68e9f805b077ce3ac3377324030c26562fba148f0ecfae746a` |
| `core_AD` (`1,278` B) `SHA-256` | `12e5131d7e4d20656948544e36c59442dfd9f0b9b81e3139f1b6351540d27fc3` |
| `amount_key` (`32` B) | `8026c706c0ee4125951ac15bb35afbcffd28e69d6f6e4b208fc2241bc1470e47` |
| `amount_nonce` (`12` B) | `abc503a445d83a07e024089b` |
| `amount_plaintext` (`56` B) | `00000000000000000054ce09230100001f000000000000000000000000000000000000000000000000000000000000000100000001000000` |
| `amount_box` (`72` B = `56` B ct + `16` B tag) | `79dbc9a48f3c313360b105bd3870ac6952a983770220693d186d27b10da526872e24a9d527d1933ce264398e799958f17025083249142fc6ea1568ac017a067c14b1e1cc1f17ee21` |
| `memo_AD` (`1,368` B) `SHA-256` | `77e349dae99aea39f69420c6825eb1d0d85de1ff8581e2dd5ba737c00b574dc5` |
| `memo_key` (`32` B) | `5f3d1bee0be204dd3b79884d313c9bdee5be5bc48cf9e1a835b7a1e1e5241505` |
| `memo_nonce` (`12` B) | `7fc3607fe2713a10217525ae` |
| `memo_plaintext` (`66` B) | `02006374312d726576312d6f726465723a30313233343536372d383961622d636465662d303132332d34353637383961626364656600000000000000000000000000` |
| `memo_ciphertext` (`82` B = `66` B ct + `16` B tag) | `f95bfa0e9d82743bee00f157359e567acc507ac4187a800bad4d4b297afcdaa17279c9197893ea960303347f818c88239e4da04326a1c35a2760bce07e40bb2e6c79642d5449d77dae63dff5ffd30f0870c7` |
| Recovered one-time private key (`x = s_stealth + d_0 mod l`) | `96f58598a7655bc30512e4571c5b502a3e261f7acbf73c13a4c99a6606948602` (`compress(x * G) == target_key`) |

### 4.3 Complete 1,392-byte wire record (`SHA-256` = `681000855debdcf369e434a688e4d49cff0cf92d2e74f0bc20bad631c57708d0`)

Concatenating fields 1 through 11 (`target_key[32]` `0..32`, `ephemeral_key[32]` `32..64`, `amount_commitment[32]` `64..96`, `kem_ciphertext[1088]` `96..1184`, `amount_box[72]` `1184..1256`, `memo_mode = 0x02` `1256..1257`, `memo_ciphertext[82]` `1257..1339`, `tag_count = 0x01` `1339..1340`, `tag_0[45]` `1340..1385`, `context_length = 0x0005` `1385..1387`, `context = 00 01000000` `1387..1392`) yields the exact 1,392-byte wire encoding:

```text
548d43b4dbdb82186c103ccd3d39fc414245ccc7186758d3b107e8666a406d5f
62f68be619e1b660754e2c1d7792ea5d0950cc33dd108e1706a8316d7f69037f
eec937e7e1db3d7ed9d8d84b404cc13c0352ce1e728905c383275d741638f221
05f4e5e11d999a69801e24e9caa912551fbb8178a8e085efec417f8ba48374c0
f94371090931a95cc03fb4877ee3a4c39aeb1b08f877a88d9449581d587d65d1
22cf7ec656189a3197878c3365c234aefd6c0930323257c4b2b527d68e0c4c40
a4afd00ebfd2482dfc03e0eae82f7f74134e213b73e3bd4ea953c577358266a0
c12d5e0e28534baed13d68ab56b818b9b10ff00278a35b3e6f8170892c5ff1f8
3618c309f208b7da2c3b0df7f58a72c370eda85255b070426161771a644de86f
056543d3c773df031776eb3786b4232dc669d73630f2efc01f83e657bdef186c
75813a8ec6156caf239f7e1ede77cad722858174370754d8bfef0154ab96856e
3e4eb8b7972b7017099da2f3f782ca6f096390cb729d5e42dd97b166d934f656
6256d1fcdf4e9abd40f295e38a3e1e595ce3c7beba7b61b23f593a7ac0e351b7
d1ab5a924488fde6e15fb23f803ab11298d0e8b8474bce0712a6e721461ca305
c89deefbeb3052bf88688f7278c8c026249e7d5dccb7a89775b66dcda6e447eb
f933522d0815cacd296e477d3d8aef79a86334688dd7f04567de0f3b4514cc32
05ab243f00c623d403b408adacf9417b61946b29438774f03863a93f58802e5a
17a0669971b64c1e4207e8da35426738f77414b931b19c3c33b5d4bcdb1dd164
d12085aa1c241537211b82b5e23ad0eff043083e33606899fd06bacc5a19c5e1
8f56050b9faa054336ea1e765a8287f861918f061f513fa3a39dcaf3c8ff71a4
31c5e733caf953d6fab1bc4b04da5b1fbec62d5d043012ec458108524b69f9d7
a3d5ee8e08c17165e32b2914b041b2e4bcd5a5ed108fc35aa81d9f3f0acfa6dc
177b5c9a088820a2fac148581e4698bad93291793795f5fc6c458f9a70023675
529769550749a81e27e6e48994b07e489e3cbc2acd37e38748bc95cb1414f233
7cb9661a1026f8a01354f7079c8cbdc1403f5e7866839bd1f5be2ecf7abf772f
9b0f7fa7c6bc3dce247790e0a9cdb13bc921faf90e37458ce0bafbfd1144a523
b9ae51218af07d7d1c5f62b0b30038a377adb713fe75f1143773f7d8a57b7f7e
3c78ab6a19c455ad9b385a194193768af02b18747c3079a289fb847cf7dbb2e6
c30a5a97e9e9314e04e486d0c40a4bc129b9127a399503f841e8a84a0fe841de
9fbc5d356d4f6a66127a81236636f6ceebd32955882858e32a56d5add1605a42
99c25d987b7845abcd353c2876427e1c41a88f76efa5ebb0ec7b84947f266bf8
e3eab6609f423806345e92a286ef7fdf7e76eb2fa4620ed308aa6b1301279286
c1d3d39344673adcdd98ce873a1b96530a1fc877fc28ae876f6b80bfd1686627
aea467c129ead80d2018edc6afd4c59d5a8c55fb3e886e69296a32e0f937b5a3
c73390a5eec5e3830efeb986a2201c75e1145eef80898bc753c9567137f9ecd7
9bcfed626cfcdd9770086a9b657217ede2580d1cb138d69cedc234a48da22d91
81165995cd0c3a38927f4e85626bc7847c557158ab5cc1c515fcb6376b39bd6f
79dbc9a48f3c313360b105bd3870ac6952a983770220693d186d27b10da52687
2e24a9d527d1933ce264398e799958f17025083249142fc6ea1568ac017a067c
14b1e1cc1f17ee2102f95bfa0e9d82743bee00f157359e567acc507ac4187a80
0bad4d4b297afcdaa17279c9197893ea960303347f818c88239e4da04326a1c3
5a2760bce07e40bb2e6c79642d5449d77dae63dff5ffd30f0870c70100353535
3535353535353535353535353535353535353535353535353535353535000000
0000000000f07e0e0005000001000000
```

### 4.4 Expected recipient decode and commitment check

1. `Output::decode(&wire, &Context { network: 90, genesis: [0x35; 32], index: 1, bridge_domains: &[] })` consumes all `1,392` bytes, validates points, 1 domestic tag, `memo_mode = 2`, and ordinary context `00 01000000`.
2. `ViewScanner::new(&ViewAccountKey::from(&account), &kem_kp, &[0]).scan(...)` decapsulates `K_kem`, computes `D' = P - s_stealth * G == D_0`, matches subaddress `0`, authenticates `amount_box` against `core_AD`, checks `token == 0`, `original_index == 1`, `context_version == 1`, `b = 31 < l`, verifies `compress(1_250_000_000_000 * H + 31 * G) == eec937e7...38f221`, and authenticates `memo_ciphertext` against `memo_AD`.
3. `Opening::destination_memo()` confirms `memo_type == [0x02, 0x00]` and returns the exact 64-byte payload (`"ct1-rev1-order:01234567-89ab-cdef-0123-456789abcdef"` + 13 `0x00` bytes).
4. `recover_spend(...)` returns one-time private key `x = 96f58598...948602` satisfying `compress(x * G) == 548d43b4...406d5f`.

### 4.5 Companion cross-runtime binary fixtures

`scripts/research/ct-opening/tests/vectors/` (generated independently by Node OpenSSL + `@noble/curves` in `reference.cjs` and checked by `botho/tests/ct1_spec_vectors.rs`) exercises the codec boundary extremes under `(network = 90, genesis = [0x35; 32], view = 3, direct subaddress D = 5*G, C = 15*G, kem_seed = [0x42; 32])`:

| Fixture | Bytes | `SHA-256` | `j` | `amount` (`v`) | `blind` (`b`) | `memo_mode` | `tags` |
|---|---:|---|---:|---:|---:|---:|---:|
| `plain.bin` | `1,265` | `9fff98fda5dc99fa2a0507728d029b0410024409405b6b7b6b972e0d35f54153` | `0` | `9,007,199,254,740,993` | `19` | `0` | `0` |
| `zero.bin` | `1,265` | `467b697ef3436354f7afec6731524caee763ca25f4619940456196e3cc0e9e22` | `2` | `0` (`C = [0x00; 32]` identity) | `0` | `0` | `0` |
| `order.bin` | `2,787` | `fbb7859595111d5c7b2f2eb47f70fb171c6c3b7d106baff807f276b6ac8e3cb3` | `15` | `18,446,744,073,709,551,615` (`u64::MAX`) | `23` | `2` | `32` |

---

## 5. Independent cryptographic and API review record ([#2053](https://github.com/botho-project/botho/issues/2053))

**Review scope:** `docs/design/ct-transaction-contract.md` §5, `scripts/research/ct-opening/src/{lib,wire,boxes}.rs`, `scripts/research/ct-opening/tests/reference.cjs`, `crypto/ring-signature/src/{onetime_keys.rs,amount/commitment.rs,ring_signature/mod.rs}`, `transaction/clsag/src/{lib.rs,lottery_v2.rs}`, and consumer callers in `botho-wallet` (`ct1-wallet`) and `bridge/service` (`ct1_receiving`).

### 5.1 Findings and resolutions

| # | Area reviewed | Finding | Resolution / specification requirement |
|---:|---|---|---|
| 1 | Hybrid secret combiner (`DH[32] \|\| K_kem[32]`) | An early [#1308](https://github.com/botho-project/botho/issues/1308#issuecomment-5799294457) curation note sketched a double-HKDF step (`BOTHO_CT1_HYBRID_SECRET\0`), whereas `bth-ct-opening-reference` and the 5-runtime interop suite (`ct1-output-opening-20261120`) use single RFC 5869 `HKDF-Extract-SHA256(salt = genesis32, ikm = DH[32] \|\| K_kem[32])` followed by domain-separated `HKDF-Expand-SHA256`. Both `DH` and `K_kem` have fixed 32-byte widths (no concatenation boundary ambiguity), `genesis32` acts as a fixed 32-byte salt, `ephemeral \|\| target \|\| j` is bound in `HKDF-Expand` `info`, and `ct_kem` (`1,088` B) is authenticated in `core_AD` and indirectly in `target_key`. Under either ML-KEM-768 IND-CCA2 (against a quantum adversary solving discrete log for `DH`) or Gap-CDH / hash-DH (against a lattice break exposing `K_kem`), `PRK` is computationally indistinguishable from uniform in the dual-PRF / random-oracle model. | **Accepted and frozen as Revision 1.** Single `HKDF-Extract` + domain-separated `HKDF-Expand` is pinned in §2.2 and updated in `ct-transaction-contract.md` §5; the extra intermediate HKDF step is rejected to avoid redundant hashing and preserve all verified cross-runtime vectors. |
| 2 | Deterministic SHA-256 nonces and parent-height retries | `amount_nonce` and `memo_nonce` are deterministic hashes of `(domain, ephemeral_key, target_key, j)` without a separate random nonce field. Within a single `seal()` call, `amount_key != memo_key` and `amount_nonce != memo_nonce`. Across distinct outputs, fresh `(r, ML-KEM.Encaps)` makes `(key, nonce)` collision negligible (`< 2^-252`). However, if a wallet re-encrypts modified plaintexts, blindings, or tags across a parent-height retry ([#2070](https://github.com/botho-project/botho/issues/2070)) while caching `(r, ct_kem, K_kem)` at the same index `j`, ChaCha20-Poly1305 `(key, nonce)` reuse would occur. | **Accepted with mandatory API invariant (§2.2).** Production sealing APIs must keep deterministic part-injection private (`seal()` always samples fresh OS-random `r`, `b`, and `ML-KEM.Encaps`). On parent-height retries, wallets must either reuse the unchanged sealed `Ct1OrdinaryOutput` byte-for-byte or call `seal()` afresh. |
| 3 | Acyclic AAD and memo-stripping / splicing resistance | `core_AD` includes `memo_mode` (`0` vs `2`) while excluding both ciphertexts; `memo_AD` prepends `"BOTHO_CT1_MEMO_AD\0"` and appends `amount_box[72]`. Stripping a memo (`2 -> 0`) invalidates `amount_box`; splicing a memo onto another output or amount box invalidates `memo_ciphertext`; partial memo decryption failures abort `open()` entirely. | **Accepted.** No circular hash dependency exists, and `open()` is all-or-nothing. |
| 4 | Pedersen generator order and opening soundness | On-chain range/conservation proofs protect consensus supply, not recipient decryption availability. A malicious sender can encrypt arbitrary bytes, which could deceive a wallet that skipped commitment verification. Additionally, external implementations often swap `G` and `H`. | **Accepted.** §1.2 pins exact compressed bytes for `G` and `H` (`C = v * H + b * G`), and §3.1 requires canonical scalar check `b < l` plus byte-exact `compress(v * H + b * G) == amount_commitment` before crediting any balance. |
| 5 | ML-KEM-768 public-key modulus check and implicit rejection | Unreduced ML-KEM encapsulation keys (`coeff >= 3329`) violate FIPS 203 §7.2. On the receiver side, FIPS 203 decapsulation returns a pseudorandom rejection secret `K'` on tampered ciphertexts rather than an error. | **Accepted.** `seal()` enforces the 768-coefficient `< 3329` check before `Encaps`, and `ViewScanner` / `open()` treat `Decaps` output purely as key material authenticated downstream by subaddress recovery and Poly1305. |
| 6 | Secret lifecycle and process-memory zeroization | `Opening`, `IKM[64]`, derived `key[32]`, `plain[56]`, `memo[66]`, and `MlKem768SharedSecret` are zeroized on drop and omitted from `Debug`/`Clone`/`Serialize`. However, `hkdf@0.12` / `hmac@0.12` internal `Hkdf<Sha256>` blocks and `ml-kem` / `curve25519-dalek` stack temporaries do not guarantee complete RAM erasure. | **Accepted with documented limit.** Keep `Hkdf<Sha256>` and `ChaCha20Poly1305` short-lived stack locals; do not claim full process-memory erasure without OS/allocator hardening. |

### 5.2 Disposition and handoff to [#1308](https://github.com/botho-project/botho/issues/1308) and [#1309](https://github.com/botho-project/botho/issues/1309)

- **Disposition:** **CT1 Opening Format Revision 1 is frozen and accepted for inactive client implementation ([#1308](https://github.com/botho-project/botho/issues/1308)) and authenticated consumer/migration wiring ([#1309](https://github.com/botho-project/botho/issues/1309)).** No unresolved wire field or KDF ambiguity remains in this revision. Any future semantic change to a field width, label, AAD order, or generator assignment must increment `context_version` and `BCT1` policy `revision` rather than mutating Revision 1 in place.
- **Downstream checklist for [#1308](https://github.com/botho-project/botho/issues/1308) / [#1309](https://github.com/botho-project/botho/issues/1309):**
  1. Run the §4 worked vector and the 3-file boundary corpus (`plain.bin`, `zero.bin`, `order.bin`) across native Rust, `wasm32` (`web/packages/wasm-signer`), mobile (`mobile/rust-bridge`), and `bth-bridge-service`.
  2. Replace hardcoded legacy `ENCRYPTED_MEMO_SIZE = 66` wire/RPC/snapshot size assumptions under explicit version dispatch in [#1309](https://github.com/botho-project/botho/issues/1309), keeping legacy V1/protocol-10 decoding isolated to pre-CT1 records.
  3. Keep consensus activation disabled until combined-proof integration ([#1307](https://github.com/botho-project/botho/issues/1307)), economics sign-off ([#902](https://github.com/botho-project/botho/issues/902) / [#1306](https://github.com/botho-project/botho/issues/1306)), short-block multi-producer delivery ([#2070](https://github.com/botho-project/botho/issues/2070) / [#1310](https://github.com/botho-project/botho/issues/1310)), and external security review ([#616](https://github.com/botho-project/botho/issues/616)) close.
