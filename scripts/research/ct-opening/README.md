# Ordinary CT1 output openings

This research crate implements the ordinary output record in section 5 of the proposed CT1 contract. A sender creates fresh ephemeral and ML-KEM key material for every output, commits the amount with Botho's token-0 generator, encrypts the opening and optional memo, then opens both locally before returning the record and its private witness. The receiver checks ownership of its expected subaddress, authenticates the encrypted fields and recomputes the commitment. The live node, legacy wallets and bridge service continue to use their deployed formats. [Candidate contract](../../../docs/design/ct-transaction-contract.md) · [Implementation issue](https://github.com/botho-project/botho/issues/1308)

### Hybrid key derivation for review

The contract names a full hybrid secret and leaves its derivation interface for review. This prototype uses 64 bytes of HKDF input in a fixed order. The first 32 bytes are the compressed Ristretto shared point (`r*C` for the sender or `a*R` for the receiver). The next 32 bytes are the ML-KEM-768 shared secret. HKDF-SHA256 extracts with the genesis hash as salt. The amount and memo expansions use the separate contract labels, ephemeral key, one-time target key and little-endian output index. No reduced stealth scalar enters the KDF. The independent reference implements this same proposal. Approval of the combiner, its domain separation and the wire format remains with the independent reviewers.

The canonical output core supplies the associated data in wire order. It includes memo mode and the normal derivation context. The memo also authenticates the amount box. Each record binds the network, genesis and body index, and carries exactly one 1,088-byte encapsulation and one 72-byte amount box. A destination memo preserves the type bytes `02 00` and all 64 payload bytes. Clients may retain other authenticated raw memo types as opaque data. Only a recovered destination memo yields a payload through `destination_memo()`.

The enclosing BCT1 transaction must select this decoder and authenticate body membership, the parent origin registry, issuance epochs, signatures and conservation proofs. The caller passes its network, genesis, index and authorized bridge domains. The codec checks domain membership, canonical tag ordering and weight bounds. Ledger lottery and boundary issuance have separate record types. They cannot pass the ordinary output decoder with their public payout context. The prototype does not assign trust to a standalone record or perform ledger migration.

### Interoperability checks

Run the native tests from the repository root.

```sh
cargo test --release --locked -p bth-ct-opening-reference
cargo clippy --locked -p bth-ct-opening-reference --all-targets -- -D warnings
```

The three binary fixtures in `tests/vectors` come from the independent Node implementation. Their amounts are zero, 9,007,199,254,740,993 and 18,446,744,073,709,551,615 picocredits. The maximum-value fixture uses index 15, 32 tags and a binary destination memo. The zero fixture has the identity commitment. Rust checks both generator and commitment encodings, ownership, amount, blind, memo and byte-exact re-encoding. The shared runtime checks reject all 2,787 proper prefixes of the largest record, trailing bytes, invalid points, unsupported memo and context versions, invalid tag lists, wrong keys, network or index and altered encrypted fields. The native tests also cover correctly authenticated plaintext with a wrong token, noncanonical blinding, index, context version or commitment, independent key/nonce domains and binding a memo to its amount box.

The independent implementation uses Node 26 with OpenSSL ML-KEM-768 and ChaCha20-Poly1305, plus `@noble/curves` 1.9.7 for Ristretto. It derives the token-0 amount generator directly and compares the entire output encoding. The example and the JavaScript reference use public fixture keys. Use only the examples' disposable addresses to exchange test vectors.

```sh
cargo run --release --locked -p bth-ct-opening-reference --example interop -- /tmp/ct1-native.bin
node scripts/research/ct-opening/tests/reference.cjs /tmp/ct1-native.bin
```

Make the specified Noble package available to Node, e.g. by setting `NODE_PATH` to its containing `node_modules` directory. The three fixed fixtures are checked on every invocation. The optional file is a freshly created Rust record whose blind is recovered independently. The native example accepts additional filenames after its output path and checks each before emitting another fresh record. The `web_vectors` example exports the corresponding WebAssembly fixture operations. The native bridge-core test runs a freshly generated order through the codec and parses its recovered UUID with the existing bridge implementation.

### Wallet and bridge consumers

`ViewScanner` takes the account view key, the account-wide ML-KEM keypair and
the subaddress indices tracked by the wallet. It recovers the destination with
one decapsulation per output. A match returns the subaddress index, amount,
blinding and optional authenticated memo. The spender can then recover its
one-time key through `recover_spend`. The enclosing transaction supplies the
authenticated parent and output position.

The consumer tests generate ordinary records for published testnet v2 addresses.
The standalone wallet restores its encrypted file and scans default, change and
numbered subaddresses. The bridge loads reserve keys, opens deposits and sends
the resulting amounts and destination memos through its watcher and SQLite
order store. The bridge test supplies block delivery locally. CT1 admission,
public bridge issuance, historical migration and finality require separate tests.

```sh
cargo test --locked -p botho-wallet --test ct1_receiving
cargo test --locked -p bth-bridge-service --lib ct1_receiving
```

For browser-created outputs, set `CT1_BROWSER_DIST` to the absolute output
directory for the web package and make Playwright and Chromium available to Node. The browser receives only public destination
addresses, amounts and typed memos. To use installed Google Chrome, set
`CT1_BROWSER_CHANNEL=chrome`.

```sh
cargo build --locked --release --target wasm32-unknown-unknown -p bth-ct-opening-reference --example web_vectors
wasm-bindgen --target web --out-dir "$CT1_BROWSER_DIST" "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/examples/web_vectors.wasm"
cargo test --locked -p botho-wallet --test ct1_receiving restored_wallet_scans_browser_records -- --ignored
cargo test --locked -p bth-bridge-service --lib bridge_matches_opened_browser_records -- --ignored
```

The `wallet_interop` example exchanges ordinary records for a public BIP39 test
wallet across native and mobile runtimes. Its first argument is a fresh output
path. Subsequent arguments are records to check for the exact amount, all 66 memo
bytes, subaddress 7 and the corresponding one-time spend key. For a standalone
wallet exchange, set `CT1_RECORD_DIR` to a private fixture directory and run
`cargo test --locked -p botho-wallet --test ct1_receiving exchange_portable_wallet_records -- --ignored`.
The test writes `standalone.ct1` and verifies every `.ct1` record in that directory.

An independent Node/OpenSSL implementation derives the public test wallet from
its BIP39 phrase, decapsulates ML-KEM, recovers the destination, verifies both
ciphertexts and recomputes the token-0 commitment. With the Noble dependency
described above installed, run
`node scripts/research/ct-opening/tests/reference.cjs --wallet-records "$CT1_RECORD_DIR"/*.ct1`.
