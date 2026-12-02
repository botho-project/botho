# Spending an ordinary confidential output

This experiment joins the ordinary output codec to the protocol-10 split-rate Bulletproof and Botho CLSAG. It runs in the research crate's test harness. The signed transaction carries the recipient's encrypted outputs, one combined arithmetic proof and one ring signature per input. A public verifier resolves the input rings and reconstructs the statement from the transaction and its expected parent. It needs no wallet keys. A separate wallet check opens the recipient's outputs and memos and matches the payer's spent key images to the recovered amounts.

## Fixture

The parent snapshot holds 35 freshly encrypted outputs at height 880. Sixteen belong to the payer. Each fixture output is worth just over 2 BTH. Every first-generation ring uses one owned output and the same 19 decoys. This makes ownership and fees independently checkable. The repeated decoys and generous funding denominations preclude drawing anonymity or affordability conclusions from this workload.

The parent identifier commits to the snapshot and previous height. The version 3 fixture uses 11,000 BTH of domestic issuance, fully domestic funding and 95% domestic payment outputs. These are the public economic parameters observed at height 221 in the November 19 replay. At fixture inclusion heights 1000 through 1002 the holding rate is zero and the annual exit rate is 200 basis points. The experimental policy rounds the sum of the exact per-input charges up to two significant binary digits and adds a 0.25 BTH base per input. The sender divides the remainder across as many ordinary outputs as inputs. Each has an authenticated 66-byte memo.

The proof commits to a digest of the full unsigned body. That digest includes the parent, inclusion and expiry heights, public fee, sorted outpoints, key images, pseudo-outputs and every encrypted output. Each CLSAG covers the ownership statement and proof digest. The experiment uses the existing research Merlin domains and a dedicated policy identifier. The final transcript, accepted-ledger state lookup, key-image consumption, production wallet integration and economic policy still require separate work.

## Experimental arithmetic version 2

Each version signs with a distinct research policy identifier and combined arithmetic transcript. The verifier chooses a circuit independently for each input from its public factors, rates, elapsed blocks and settlement horizon. Versions 1 and 2 remain available in the combined proof fixtures.

Let `h`, `i` and `o` be the holding, input-exit and output-exit coefficients, all over the same public denominator `D`. Flooring and capping each term are monotone. If `o = 0`, the settled charge uses coefficient `max(h, i)`. If `i <= o` or `h >= i`, it uses `h`. Whenever the selected coefficient is at most `D`, no u64 amount can saturate its charge. Other inputs use the original three-term circuit, including the separate floors and caps.

For the single-term case the verifier reduces the public fraction to `a/d`. It enforces `value * a = charge * d + r` and `r + complement = d - 1`, range-checking all four wires against public widths. The unsigned amount and charge remain bound to their commitments. The maximum possible charge is `floor(u64::MAX * a / d)`. All equation sides undergo the same scalar-field wraparound check as version 1. The full transaction still proves fee rounding, value conservation and ring ownership.

The version 2 background-recipient fixture selects `1/100`. This costs 136 multipliers per input, including the 64-bit amount, 58-bit charge and two seven-bit remainder wires. The wallet circuit also uses 64 multipliers per output and 136 for aggregate fee rounding. The paired experiment in `ct1-public-ratio-20261120` keeps the original funding snapshot and compares both policies' exact fees and recipient balances.

## Experimental arithmetic version 3

When the holding coefficient is zero and `0 < o < i <= D`, the charge is exactly the difference between two uncapped floors. For each division the verifier enforces its own remainder and complementary bound. The quotient in the output equation is `q_out`. In the input equation it is `q_out + settled`. Both equations use the same committed amount, and the bound charge wire represents the difference. Other public cases retain the version 2 circuit selection.

In the 95% output fixture the weighted factors are 1992 and 1942. An input of 52 picocredits illustrates the rounding requirement. Its capital terms are 1 and 0, giving a charge of 1. Applying the difference of the rates first would give 0. The file-driven `archived_exit_charge_proofs` runner also proves each archived amount and charge using synthetic commitments. The wallet benchmark uses fresh encrypted payments with the same public weighting and its own funded amounts.

## Running the test

```sh
cargo test --offline --locked --release -p bth-ct-demurrage-reference recovered_wallet_outputs_fund_a_verified_transfer
```

The test creates a fresh funding snapshot, spends an owned output and verifies the payer and recipient balances. It checks height expiry and binds the original proof to the memo ciphertext. The opening crate also checks the recovered one-time key against an independently encoded record.

The ignored native test `wallet_proof_files` accepts `CT_WALLET_DIR` and `CT_WALLET_MODE`. In `bank` mode it creates `parent.bin` in an empty directory. In `send` mode it reads that snapshot and produces one transaction for each of 1, 4 and 16 inputs at each successive height. The default is three heights. In `verify` mode it checks all `.tx` files in that directory. Each filename ends in the expected height. The browser harness exposes corresponding functions through wasm-bindgen.

Build the WebAssembly entry point with `cargo test --locked --release -p bth-ct-demurrage-reference --target wasm32-unknown-unknown --test wallet_browser --no-run` and pass the resulting module to `wasm-bindgen --target web`. The custom test entry point lets the browser time each exported function with its monotonic clock.

The dated evidence packet `ct1-wallet-proof-20261120` contains the build and device scripts, release test executables, funding snapshot, original transactions, runtime logs, and an independent Python check of their framing, funding outpoints and fee arithmetic. Browser and native timing starts after generator initialization. Sending includes wallet scanning, output encryption, witness construction, arithmetic proving, ring signing and serialization. Verification includes snapshot decoding, ring resolution, statement reconstruction and proof checks. Wallet reconciliation is outside the timer. The benchmark uses a fresh view of the same funding snapshot for each send. The measurements cover local serial processing on one host. Network propagation, mempool admission, proposer timing and physical mobile devices each require separate measurement.

## Spending outputs from a previous payment

The chained-payment fixture starts at height 1000 with the same 35 funding outputs. Each accepted payment creates ordinary outputs identified by its signed transaction ID and zero-based output index. The verifier resolves those outpoints from the preceding blocks, checks their creation heights and uses the largest origin weight in each ring to reconstruct the fee proof. A fixture wallet can recover its outputs at each index and spend them once ten intervening blocks have passed. It selects recent mature decoys to exercise rings made entirely of payment outputs.

The native research journal stores each serialized block and its head in one LMDB write transaction. Reopening the journal checks an independently supplied funding root and replays every block and proof. Disconnecting the expected head allows the previous branch to be replayed. The browser uses the same block verifier and checks an externally supplied head before signing. The fixture uses a fixed domestic origin, constant issuance and the first rate epoch. Production consensus, wallet synchronization and later rate epochs require their own integration tests.

The retained rehearsal spent 16 inputs in each of four successive payments, counting 64 spent key images across 34 blocks. Independently built Linux and macOS verifiers recovered the same balances after an interrupted write, a committed write whose acknowledgment was lost, and a switch between two signed payments with the same parent. Chromium replayed the first 33 blocks and signed the final transfer. Its rings drew all 320 members from prior payment outputs. Matching input and output factors yielded the 4 BTH base fee for its 16 inputs.

Run the ordinary restart and disconnect test with `cargo test --release --locked -p bth-ct-demurrage-reference --lib chained_payments_survive_reopen_and_disconnect`. The separate process and browser drivers, signed transactions, database copies and fee check are in the `ct1-chained-payments-20261121` evidence packet.

## Five-second payment inclusion

The browser signs a transfer for the announced parent, verifies it locally and sends the serialized transaction over loopback HTTP. A separate native process verifies the proof and stages the block in LMDB. A monotonic clock fixes the slot boundaries at five and ten seconds. At each boundary the native process commits a staged block or writes an empty block. If the first slot closes empty, the wallet finishes its outstanding attempt, checks the new parent and signs again. The receipt records both attempts and the reopened ledger.

The driver repeats each case three times in alternating order. Each trial starts with a fresh browser context. Warm trials load the module and prepare the generators before the slot opens, then wait 0, 2,500 or 4,250 milliseconds before signing. Cold trials load the module and prepare the generators after the opening announcement. Each configuration runs with one, four and sixteen inputs. All trials use the same public first-epoch funding and a warmed native verifier. The measured path covers one wallet and one verifier on the same machine. Production peer propagation, competing payments and mobile timing require separate trials.

Build the native test executable with `cargo test --locked --release -p bth-ct-demurrage-reference --lib --no-run`. Supply its absolute path, the directory containing the browser build's `proof.js` and `proof_bg.wasm`, the public fixture funding file and a new output directory. The retained run used Playwright 1.57.0 and its Chromium headless shell.

```sh
node scripts/research/ct-demurrage/rehearsal/slot-inclusion.cjs \
  "$NATIVE_TEST" "$BROWSER_ASSETS" "$FUNDING" "$OUTPUT"
```

## Spending after a standalone wallet restore

The native rehearsal uses the standalone wallet's encrypted file format and two
published BIP39 test phrases. The funding wallet sends one CT1 payment to the
first wallet's default address and one to subaddress 7. After ten intervening
blocks the rehearsal reopens the LMDB journal and the wallet file. It scans the
verified parent, finds both subaddresses and signs one transfer spending both
outputs to the second wallet's change address. Disconnecting and reapplying
that transfer must reproduce the receipts, spent key images and tip.

The address strings use the testnet v2 codec. The proofs use the experiment's
network 90 and fixture genesis. The native node and wallet CLI require separate
CT1 admission and synchronization work.

Run the native test with a new directory path to export the public blocks.
The optional JavaScript replay uses Playwright, the Noble dependency described
in the [opening reference](../ct-opening/README.md), and the browser proof
package described above. It opens each encrypted payment using Node/OpenSSL,
derives the two spent key images, checks the fee and balances, and verifies all
13 blocks using the browser package.

```sh
CT_RESTORED_WALLET_EXPORT="$NEW_BLOCK_DIR" cargo test --release --locked \
  -p bth-ct-demurrage-reference --features standalone-wallet --lib restored_standalone_wallet_spends_two_subaddresses
node scripts/research/ct-demurrage/rehearsal/restored-wallet.cjs "$NEW_BLOCK_DIR" "$BROWSER_ASSETS"
```

## Reading a rehearsal archive with the wallet CLI

Build `botho-wallet` with the `ct1-archive` feature. Use an encrypted testnet
wallet and obtain both the funding root and the desired block ID from a
trusted checkpoint. The directory contains `funding.bin` and numbered
`.block` files starting at height 1000.

```sh
cargo build --locked --release -p botho-wallet --bin botho-wallet --features ct1-archive
botho-wallet --wallet sender.wallet ct1-history ./blocks \
  --funding-root "$FUNDING_ROOT" --tip "$BLOCK_ID"
```

The command verifies the funding snapshot and each block through the selected
tip before prompting for the wallet password. It checks parent linkage, ring
ownership, the combined economic proof and spent key images. It scans the default address, change address, and the wallet's configured
customer range for both wallet key families. A phrase-only restore uses customer
indices 0 through 10,000 inclusive. Repeat `--subaddress` to add indices
outside that range. The JSON receipt lists the
transaction, output index, creation height, subaddress, amount and spent
status. Amounts and subaddress indices are decimal strings. The unspent total
is measured at the selected tip and includes immature outputs.

This format uses the first-epoch research rules on network 90. Consensus
activation, public-network finality and legacy-balance migration have separate
acceptance requirements.

### Read the same archive in a browser

From the web workspace, build the opt-in signer and run its receipt fixture.

```sh
pnpm --filter @botho/wasm-signer run build:wasm:ct1-history
pnpm --filter @botho/wasm-signer run test:ct1-history
```

The caller supplies the selected testnet wallet, its issued subaddress indices
and two trusted checkpoint hashes. Obtain those hashes independently of the
archive files. Pass blocks in height order through the selected tip. The
reader verifies the funding snapshot and each appended block locally. It
returns receipts only after reaching the pinned tip.

```ts
import { loadSigner } from '@botho/wasm-signer'

const signer = await loadSigner()
if (!signer.openCt1History) throw new Error('Build the signer with ct1-history')
const reader = signer.openCt1History('testnet', fundingBytes, fundingRoot, trustedTip)
try {
  for await (const block of blockFiles) reader.append(block)
  const history = reader.history(testWalletMnemonic, BigUint64Array.of(7n))
  displayReceipts(history)
} finally {
  reader.free()
}
```

The first-epoch archive reader uses the same account recovery, spend lookup and
decimal-string receipt format as the native command. Use it with a trusted
local application and a test wallet.


## Checking a detached transfer at a validator checkpoint

Build the offline verifier with `cargo build --locked --release -p botho --features ct1-audit --bin botho-ct1-verify`. Supply the accepted tip of a local protocol 10 ledger and the SHA-256 digest from an independently trusted confidential funding checkpoint.

```sh
botho-ct1-verify --network testnet --ledger /path/to/ledger \
  --parent "$accepted_block_hash" --funding funding.bin \
  --funding-sha256 "$trusted_funding_sha256" --transaction transfer.bin
```

The CLI opens LMDB read-only and calls the node library’s `Ledger::verify_detached_domestic_transfer` method. One read transaction covers the genesis, tip, domestic issuance and spent key images. Epoch zero uses the accepted gross issuance counter while the parent is in that epoch. For later parents the verifier sums accepted coinbases for the requested epoch, up to the parent. It checks header links and rebuilds the V2 body roots from stored payout contexts. Missing archival blocks or contexts return an error. Fees, burns and lottery redistribution do not contribute to domestic issuance.

The detached funding format begins with ASCII `Botho detached CT1 domestic funding v1`, a zero byte and the common creation height as a little-endian u64. It contains 35 canonical confidential outputs. Each carries a full-weight domestic tag for the ledger genesis and the epoch of that height. The funding checkpoint supplies their provenance. Protocol 10 stores no confidential output set.

The detached policy uses the four protocol network magic bytes, the actual genesis and accepted parent hash. Each input statement also binds the exact funding digest and gross epoch issuance. A successful result verifies one proposed transfer with 20-member rings and 95% domestic payment outputs. Production CT admission, on-chain confidential funding and general multi-origin transfers require additional implementation.

## Spending accepted mining rewards in a confidential transfer rehearsal

With the same opt-in verifier, pass `--coinbase` to resolve the transaction's
ring outpoints from the selected validator ledger.

```sh
botho-ct1-verify --network mainnet --ledger /path/to/private-rehearsal/ledger \
  --parent "$accepted_block_hash" --coinbase --transaction transfer.bin
```

Every member must be output zero of an accepted mining block with a direct
derivation context. The verifier recomputes that block's V2 body root and
matches the stored output to the mint. The commitment uses the miner's actual
payout with zero blinding. Gross domestic issuance sets the fee factor.
Each record retains its own creation height. The proof binds the oldest member
in each ring and the digest of all distinct referenced rewards. The verifier
checks input key images and new target keys in the same ledger read transaction.
Historical verification requires the referenced mining blocks and their payout
contexts. A snapshot that pruned a required block can use an archival ledger.

This local research policy supports up to sixteen inputs from one domestic
epoch and a 95% domestic weight on payment outputs. The standalone rehearsal
uses published test-vector wallets to sign against an isolated validator
database. It opens every resulting encrypted output and checks that payouts
equal received value plus fees. Consensus activation and ongoing storage of
confidential outputs require separate changes.

## Native settlement on an isolated candidate fork

Build `botho-ct1-ledger` with the node's `ct1-audit` feature. The tool copies
a pinned archival protocol 10 database and marks the copy with the candidate
schema. The destination must be a new directory on the same filesystem as
its temporary staging directory.

```sh
botho-ct1-ledger --network mainnet --ledger candidate fork --source validator-ledger --parent "$tip"
botho-ct1-ledger --network mainnet --ledger candidate apply 247.ctblock
botho-ct1-ledger --network mainnet --ledger candidate status
botho-ct1-ledger --network mainnet --ledger candidate output "$settled_txid" 0
```

The candidate block commits to the protocol 10 body root and the ordered batch
of signed payments and encrypted outputs. Admission verifies the native block
and proof of work, confidential proofs, and key-image uniqueness across both
payment formats. One LMDB transaction records the new tip, spent inputs,
encrypted outputs, and fee accounting. An output lookup authenticates its
birth block's body and transaction ID before returning the original ciphertext.

The wallet rehearsal exercises one domestic origin epoch. A wallet can spend
direct mining rewards or mature outputs of earlier confidential payments.
Public mining rewards and stored confidential outputs can share a ring. Each
payment binds its parent block and can require a new proof after the tip
moves. The rehearsal uses the production burn and lottery pool calculation.
Lottery candidate selection still uses public UTXOs. Confidential lottery
eligibility, peer consensus, snapshot migration, and production activation
remain open.

### Recovering a candidate ledger from archive peers

An operator with a trusted target height and header hash can recover the
confidential fork from a peer. On a node with the settled blocks, start the
archive service. It prints its listening multiaddress including its peer ID.
The default listener uses loopback. The archive keeps its transport identity
in the ledger directory across restarts.

```sh
botho-ct1-ledger --network mainnet --ledger archive serve --listen /ip4/127.0.0.1/tcp/7300
```

On the receiving node, fork the archival protocol 10 checkpoint once, then
supply the trusted candidate target and one or more archive addresses.

```sh
botho-ct1-ledger --network mainnet --ledger replica fork --source validator-ledger --parent "$fork_hash"
botho-ct1-ledger --network mainnet --ledger replica sync --peer "$archive" --height "$height" --tip "$tip"
```

Sync authenticates the header chain back to the receiver's current tip before
requesting bodies. Each body goes through normal candidate block validation
and an atomic ledger write. A restarted receiver continues from the last
committed block. Repeat `--peer` to supply additional archives. A completed
replica can serve the original signed blocks to another node. Selecting a
checkpoint through validator agreement and discovering peers automatically
remain separate release requirements.

### Agreeing on new confidential blocks

The candidate validator uses Botho's SCP engine with whole block hashes as
values. Each validator checks the complete block through a rolled-back ledger
transaction before nominating or accepting it. When SCP combines multiple valid
nominees it uses the production mining priority and mint transaction tie-break.
When two proposed bodies contain the same mint, the smaller block hash wins.
Validators sign their own SCP statements with their Ed25519 transport keys.
Each signature covers the committee, slot, parent and SCP topic.

Configure the same starting checkpoint, threshold and member identities on
each validator. A five-member rehearsal uses a threshold of four. To obtain
each member's peer ID, run the following command on its host.

```sh
botho-ct1-ledger --network mainnet --ledger validator-ledger validator-id --key-file validator.key
```

The committee JSON contains `anchor_height`, `anchor_hash`, `threshold` and
`members`. Each member is a libp2p multiaddress ending in its Ed25519 peer ID.
Start each validator on its own candidate fork at the common checkpoint. On
a proposing host, the proposals directory accepts a candidate block named
`HEIGHT.ctblock`. Other members receive its bytes over authenticated peer
connections.

```sh
botho-ct1-ledger --network mainnet --ledger validator-ledger validator \
  --committee committee.json --key-file validator.key \
  --listen /ip4/127.0.0.1/tcp/7300 --proposals private-proposals
botho-ct1-ledger --network mainnet --ledger validator-ledger certificate --committee committee.json 247
```

Enrollment binds the ledger to this committee. A subsequent write requires a
threshold of distinct signed SCP externalizations for its exact parent, height
and block hash. A single transaction stores the certificate with the block and
monetary state. A returning member requests missing certificates and bodies
from its configured peers and verifies each one at its own tip.

Keep the signer key and its adjacent `.ct1-vote` journal together. The signer
syncs its latest statement to disk before offering it to peers. After a crash
in an unfinished slot, the signer replays that stored statement and waits for
a verified certificate before voting in a new slot. If too many voters lose
in-progress state before producing externalizations, progress can halt. This
candidate uses static membership. Full network recovery, membership changes
and integration with the standard validator and miner need release qualification.
