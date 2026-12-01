## botho-exchange-scanner

A client-side deposit detection tool for exchanges integrating with the Botho
blockchain. It scans chain outputs against precomputed subaddress lookup tables
to detect deposits, with resumable sync state.

### Selecting the chain

Set `network = "botho-mainnet"` or `network = "botho-testnet"` in the scanner
TOML. A hybrid scanner also checks the network encoded in its account address.
Older hybrid configurations use that address when the network setting is absent.
A classical scanner defaults to mainnet. For local testnet nodes, also set
`rpc_endpoints = ["http://127.0.0.1:17101"]`. Each batch checks the node's
network name and block-zero hash before requesting outputs. The scanner records the genesis hash in its checkpoint. It tries endpoints in
configuration order until one has enough confirmations for the next block. When
every verified endpoint is still confirming that block, the scanner waits.

Each checkpoint records the account, inclusive customer subaddress range and receipt
stream before the first delivery. Use a separate state file for each network and
scan scope. To cover newly issued addresses, run a second scanner with a fresh
`state_file` and the additional range, starting at or before the first possible
payment. You can also replay the full range into a fresh checkpoint and reconcile
previous credits by transaction hash and output index.

Older checkpoints omit the customer range, and some also omit the network. To
retain their height and totals, restore the original scanner configuration, set
its `network` explicitly if the checkpoint lacks a genesis hash, and run
`scan --once --adopt-legacy-scope`. Subsequent runs use the saved scope. If the
original account or range is unknown, use a fresh checkpoint and reconcile the
history. A failed single-pass scan exits with a nonzero status.

### Key modules (`src/`)

- `scanner` — the core output-scanning engine.
- `subaddress` — precomputed subaddress lookup tables (0 to 2^64 range).
- `deposit` — detected-deposit representation.
- `output` — output parsing/handling.
- `batch` — one scan pass: scans only blocks with `min_confirmations`, then
  checkpoints there, so each deposit is reported exactly once (#1779).
- `sync` — sync-state persistence for resumable scanning.
- `config` — scanner configuration (`main.rs` is the CLI entry point).

### Workspace fit

A standalone integration binary. It consumes the workspace's transaction and
crypto primitives to recognize outputs belonging to an exchange's subaddress
ranges, without running a full node.

### Scan hybrid deposits

Unlock the receiving wallet to export a private scanner configuration. The file
contains the classical view key, the dedicated ML-KEM scan subkey and public
address information. It lets its holder recognize deposits. The wallet keeps
the spend key and recovery phrase.

```sh
botho-wallet --wallet wallet.dat export-scanner --output scanner.toml
botho-exchange-scanner --config scanner.toml validate-config
botho-exchange-scanner --config scanner.toml derive-address --index 1
botho-exchange-scanner --config scanner.toml scan
```

The exported configuration selects the local RPC for the wallet's network.
Set the RPC endpoint, subaddress range, confirmations and output handler in
the configuration as needed. Keep the file private. The scanner checks the
account address against both its scan keys and the connected node's network.

If your exchange issued addresses with the historical Rust
`pq_public_address()` or `QuantumSafeAccountKey::from_mnemonic()` helpers,
export a second scanner configuration from the same wallet. Start it at
or before the first block that could contain a payment to those addresses.

```sh
botho-wallet --wallet wallet.dat export-scanner --historical-pq --output historical.toml
botho-exchange-scanner --config historical.toml scan --from-height 0
```

The historical scanner uses `scanner_state_historical_pq.json` and the
wallet's configured customer range. After the first start, omit
`--from-height` to resume. Keep it running alongside the regular scanner
if customers may reuse old addresses. Reconcile any previously booked
deposits by transaction hash and output index. Use the regular configuration
to issue new customer addresses.

A classical scanner pauses before a batch containing hybrid outputs.
`scan --once` exits with an error if the batch fails. When upgrading from an
older checkpoint, choose a fresh `state_file` and replay from the first
height your exchange needs. Reconcile earlier credits by transaction hash and
output index before posting recovered deposits. The older scanner could
advance its checkpoint past an undetected hybrid deposit.

## Watch-only lottery receipts

A V2 lottery payout creates a new, independently spendable output for the winner.
Run `botho-exchange-scanner scan --lottery-payouts-only` with the delegated scanner
configuration to report these awards. For an existing account, the first run
starts at genesis or the supplied `--from-height`. The scanner saves its progress in
a sibling file with the suffix `.lottery-v2`. The ordinary scanner can continue
using its own checkpoint. Use `status --lottery-payouts-only` to inspect award progress.

Each payout event carries `lottery_payout: true`, the actual award transaction
hash (the paying block hash), output index, amount, target and owning subaddress.
The scanner reconstructs ownership using the original derivation index and the
cumulative V2 tweak supplied by the configured node. Use a node you operate.
The ordinary deposit stream excludes lottery rows. Legacy aliased awards cannot
produce an independently spendable receipt. A payout-only scanner sends events
to its configured output handler. Set its destination to the exchange's chosen
accounting consumer. De-duplicate retries by the award hash and output index.

The ordinary stream also recognizes hybrid mining rewards. Its event uses
the minting transaction hash and RPC output index `4294967295`. Ownership
uses derivation index zero. An operator who previously used the scanner to
receive mining rewards should replay from the first relevant block into a
fresh state file and reconcile by transaction hash and output index.
