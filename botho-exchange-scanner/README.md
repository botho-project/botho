## botho-exchange-scanner

A client-side deposit detection tool for exchanges integrating with the Botho
blockchain. It scans chain outputs against precomputed subaddress lookup tables
to detect deposits, with resumable sync state.

### Selecting the chain

Set `network = "botho-mainnet"` or `network = "botho-testnet"` in the scanner
TOML. New scans default to mainnet. For local testnet nodes, also set
`rpc_endpoints = ["http://127.0.0.1:17101"]`. Each batch checks the node's
network name and block-zero hash before requesting outputs. The scanner tries
the configured endpoints in order and records the genesis hash in its checkpoint.

To resume a checkpoint from an older version, confirm which chain produced it
and set that network explicitly in the configuration. The next verified connection
binds the checkpoint to that chain while keeping its height and counters.
Use a separate state file for each network. A failed single-pass scan exits
with a nonzero status.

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
