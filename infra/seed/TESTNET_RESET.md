# Testnet Reset & Multi-Seed Bootstrap (operator runbook)

This document covers a **coordinated testnet reset** onto current `main`
(protocol `10.0.0`) and the **multi-seed fleet bootstrap** procedure. It
incorporates operational lessons across the testnet reset series:

- **#323** (protocol `2.0.0`): initial multi-input CLSAG reset
- **#606** (protocol `3.0.0`): H1 consensus fee floor
- **#605 / #626** (protocol `4.0.0`): log-domain fee curve, `u128` cluster
  wealth, and ratified cluster-wealth decay
- **v0.6.0** (protocol `6.0.0`, 2026-07-16): universal ML-KEM minting outputs
  (#968/#973), Path C lottery (#955), bridge-import cluster tagging, and the
  #925 downgrade charge — surfaced old-protocol zombie propose-gate stalls,
  degenerate `members = []` quorums, and relay wallet crash-loops
- **Reset #5** (protocol `8.0.0`, 2026-11-03, #1917): output cluster-tag
  validation (#1857) and median-time-past + 60-second future timestamp bounds
  (#1848) following the 2026-09-25 key-image halt — surfaced masked systemd
  units, leftover incident drop-ins, `consensus-failure.json` startup latches,
  and deploying from a `release.yml` `dry_run=true` workflow artifact verified
  by `gitCommit`
- **2026-12-23 relaunch** (protocol `10.0.0`; see
  [testnet-relaunch-2026-12-23.md](../../docs/operations/testnet-relaunch-2026-12-23.md)):
  exact 256-bit fee-floor weighted means (`9.0.0`, #1876), structural
  transaction consensus rules (`MIN_RING_SIZE = 20`, `MAX_OUTPUTS = 16`,
  `DUST_THRESHOLD`, #1684/#1772), amount-matched ring floor (#1686), input-read
  bridge-import floor + 95% tag retention (#1687/#1740), and continuous single-minter
  faucet operation (`pause_on_high_balance = false`, #2145)

> **Scope split.** The *code/config* prep (scripts, genesis reconciliation,
> multi-seed config, reproducible release workflow) lives in the repo. The
> *deploy/reset/DNS/faucet* steps below require AWS/DNS/SSH credentials and are
> performed by a human operator. Nothing in CI touches live infra.

## 1. Genesis, network parameters & live fleet inventory

Current `main` values that any reset must match:

| Parameter | Value | Source |
|-----------|-------|--------|
| Protocol version | `10.0.0` | `botho/src/network/discovery.rs` (`PROTOCOL_VERSION`, `MIN_SUPPORTED_PROTOCOL_VERSION`). Consensus-breaking resets require a **major** bump — `is_consensus_compatible` compares major only, so a minor bump would merely warn, not disconnect, old peers. |
| Crate version | `0.7.0` | `botho/Cargo.toml` (`version`). Surfaced as `version` / `nodeVersion` on RPC — **does not move in lockstep with `PROTOCOL_VERSION`** (see below). |
| Testnet genesis magic & hash | `BOTHO_TESTNET_GENESIS_V1` (`prev_block_hash`); block-0 hash `9ba39a7a724c…` | `botho/src/block.rs` (`TESTNET_GENESIS_MAGIC`) |
| Mainnet genesis magic | `BOTHO_MAINNET_GENESIS_V1` | `botho/src/block.rs` (`MAINNET_GENESIS_MAGIC`) |
| Testnet network magic | `BTHT` (`0x42 0x54 0x48 0x54`) | `transaction/types/src/constants.rs` (`Network::magic_bytes`) |
| Testnet gossip / RPC ports | `17100` / `17101` | `transaction/types/src/constants.rs` |
| Block timestamp bounds | `timestamp > MTP(last 11)` and `timestamp <= now + 60s` | `botho/src/ledger/mod.rs`, `botho/src/ledger/store/validation.rs` (#1848, protocol ≥ `8.0.0`) |
| RPC `network` string | `botho-testnet` | `botho/src/rpc/mod.rs` (`format!("botho-{}", network.name())`) |
| Data dir | `~/.botho/testnet/` (`ledger/`, `wallet/`, `config.toml`, `node_key`, `consensus-failure.json`) | `botho/src/config.rs` (`data_dir`) |

> **Crate/release version vs. protocol version are SEPARATE by design.** The
> crate version (`0.6.0` in `botho/Cargo.toml`, git tag `v0.6.0`) tracks the
> *software package*; the protocol version (`10.0.0` in `discovery.rs`) tracks
> *wire and consensus compatibility*. Untagged builds after `v0.6.0` (such as
> the protocol `8.0.0` Reset #5 build and the protocol `10.0.0` relaunch build
> `fefae12`) still report `"version": "0.6.0"` and `"nodeVersion": "0.6.0"` over
> RPC. Always verify a deployed build by **`gitCommit`** (in `node_getStatus` /
> `node_getIdentity`) and **`protocolVersion`** (in `node_getIdentity` /
> `getChainInfo`), never by `nodeVersion` alone.

A fresh genesis block (`9ba39a7a724c…`) is produced automatically the first time
a node starts with an empty `~/.botho/testnet/ledger/`.

### Live 5-node testnet fleet

A coordinated reset must touch **all five** hosts. Leaving regional relays on
the prior chain strands them on an incompatible ledger (#1114):

| Host | Region / Role | systemd unit | Minting | Wallet on host? |
|------|---------------|--------------|---------|-----------------|
| `faucet.botho.io` | US (`t4g.medium`) — SCP validator, sole testnet minter, public faucet | `botho.service` | `enabled = true`, `pause_on_high_balance = false` | **Yes** (`[wallet] mnemonic` in `config.toml`) |
| `seed.botho.io` | US (`t4g.small`) — primary seed & SCP validator/relay | `botho.service` | `enabled = false` | No |
| `seed2.botho.io` | US (`t4g.small`) — secondary seed & SCP validator/relay | `botho.service` | `enabled = false` | No |
| `eu.seed.botho.io` | EU Frankfurt (`t4g.small`) — regional seed relay | `botho.service` | `enabled = false` | No |
| `ap.seed.botho.io` | AP Singapore (`t4g.small`) — regional seed relay | `botho.service` | `enabled = false` | No |

## 2. Pre-reset systemd & unit hygiene

Before copying binaries or wiping data, audit systemd state on **all five**
hosts. Prior incident responses or temporary operational overrides leave state
in `/etc/systemd/system/` that will block startup or boot the node with stale
flags:

1. **Confirm the active unit name and check for `masked` units.** While some
   older repo scripts default to `botho-seed`, all five live hosts run
   `botho.service`. After an emergency halt (such as the 2026-09-25 key-image
   halt preceding Reset #5), operators may have `systemctl mask`ed the unit so
   reboots or timers could not restart it (`botho.service` symlinked to
   `/dev/null`):

   ```bash
   systemctl list-unit-files 'botho*'
   systemctl status botho.service --no-pager || true
   ```

   If `STATE` is `masked`, unmask it only when ready to perform the reset:

   ```bash
   sudo systemctl unmask botho.service
   ```

2. **Inspect and clean `/etc/systemd/system/botho.service.d/` drop-ins.** Print
   the effective unit + all active drop-ins with:

   ```bash
   systemctl cat botho.service
   ls -la /etc/systemd/system/botho.service.d/ 2>/dev/null || true
   ```

   Archive any incident or temporary drop-in into the host's root-only
   `/var/backups/botho-relaunch-<YYYYMMDD>/` directory (§4), remove it from
   `botho.service.d/`, verify `/etc/systemd/system/botho.service` has the clean
   `ExecStart`, and reload systemd:

   - **Incident recovery drop-ins** (e.g.
     `botho.service.d/99-incident-cohort-recovery.conf` from Reset #5) override
     `ExecStart` or environment flags for a one-off cohort recovery and must not
     carry over into a fresh chain.
   - **Temporary mint-window drop-ins** (e.g.
     `botho.service.d/50-mint-window-20261223.conf` passing
     `--testnet-mint-until <UNIX_SECONDS>` on `faucet.botho.io`): **`botho run`
     refuses to start if `--testnet-mint-until` is in the past** (an expired
     deadline aborts startup before RPC or networking comes up). Always remove
     expired mint-window drop-ins, set `pause_on_high_balance = false` in
     `faucet.botho.io`'s `config.toml` instead (§5), and run:

     ```bash
     sudo systemctl daemon-reload
     ```

## 3. Staging & deploying the binary (never build on the seeds)

The seed hosts are **t4g.small** (1.8 GiB RAM, 0 swap) and a `cargo build
--release` **OOMs** on them. Always deploy a prebuilt `aarch64-unknown-linux-gnu`
binary produced by `.github/workflows/release.yml` (`scripts/build-release.sh`).

### Path A: Tagged GitHub release exists

When cutting a versioned tag (e.g. `v0.6.0`), `deploy-botho.sh` downloads the
published `linux-aarch64` tarball, verifies `sha256sum -c`, installs
`/usr/local/bin/botho`, and restarts `SERVICE_NAME` (default `botho`):

```bash
RELEASE_TAG=v<X.Y.Z> SERVICE_NAME=botho ./infra/seed/deploy-botho.sh ubuntu@<host>
```

> **Non-blocking `Reproducibility Check` note (#996).** On tagged releases, the
> separate `Reproducibility Check` audit job has historically gone red on some
> tags without blocking platform artifact publication. Confirm the artifacts and
> `checksums-linux-aarch64.txt` are present (or check the workflow run) before
> proceeding.

### Path B: No tagged release yet (`release.yml` with `dry_run=true`)

Both Reset #5 (`8.0.0`) and the 2026-12-23 relaunch (`10.0.0`, workflow run
`51253873890`) deployed directly from `main` without cutting a GitHub release
tag by using `release.yml`'s `dry_run=true` mode:

1. **Trigger or locate a `Release Build` run on target `main`:**

   ```bash
   gh workflow run release.yml --repo botho-project/botho -f dry_run=true
   ```

   Wait for `Build (aarch64-unknown-linux-gnu)` (and `Verify and package release
   assets` / `Run packaged binaries (linux-aarch64)`) to pass. Note the target
   commit SHA (`GITHUB_SHA`).

2. **Download `binaries-linux-aarch64` locally and record its SHA-256:**

   ```bash
   STAGE="$(mktemp -d)"
   gh run download <RUN_ID> --repo botho-project/botho \
     -n binaries-linux-aarch64 -D "$STAGE"
   shasum -a 256 "$STAGE/botho"
   ```

   Cross-check the digest against `SHA256SUMS` / `release-checksums` from the
   same workflow run.

3. **Stage `/tmp/botho.new` and verify SHA-256 on EVERY host BEFORE stopping
   any service:**

   ```bash
   EXPECTED_SHA256="<64-hex-sha256-of-botho>"
   for host in faucet.botho.io seed.botho.io seed2.botho.io eu.seed.botho.io ap.seed.botho.io; do
     scp "$STAGE/botho" "ubuntu@${host}:/tmp/botho.new"
     ssh "ubuntu@${host}" "echo '${EXPECTED_SHA256}  /tmp/botho.new' | sha256sum -c -"
   done
   ```

   Verifying on all five hosts before stopping `botho.service` ensures a bad
   upload or truncated transfer cannot leave the fleet half-stopped during the
   cutover window.

4. **Verify post-start via `gitCommit` + `protocolVersion` (§8).** Because a
   `dry_run=true` build does not bump `Cargo.toml`, `nodeVersion` / `version`
   will still report `0.6.0`. Confirm every host reports the expected
   `gitCommit` SHA and `protocolVersion` (`"10.0.0"`) over local RPC after
   cutover.

### Fallback (emergency only): build once on faucet + distribute

Do **not** pass `--build-on-host` to `deploy-botho.sh` against the `t4g.small`
seeds (OOM). If GitHub Actions is unavailable, build once on `faucet.botho.io`
(`t4g.medium`, 3.7 GiB RAM + temporary 4 GiB `/swapfile`, requiring
`build-essential cmake pkg-config libssl-dev`), checksum the resulting
`target/release/botho`, and `scp` it to the four seeds (see
`infra/faucet/README.md`).

## 4. On-host backups & the wipe-vs-keep list

### Root-only on-host archive (`/var/backups/botho-relaunch-<YYYYMMDD>/`)

Before modifying `~/.botho/testnet/` or `/usr/local/bin/botho`, stop
`botho.service` across all five hosts and create a root-only backup directory
on **each** host:

```bash
STAMP="$(date -u +%Y%m%d)"
BACKUP_DIR="/var/backups/botho-relaunch-${STAMP}"

sudo systemctl stop botho.service
sudo install -d -m 0700 -o root -g root "$BACKUP_DIR"

# Archive the outgoing binary, unit file + drop-ins, ledger, and full data dir
sudo cp -a /usr/local/bin/botho "$BACKUP_DIR/botho.prev"
sudo cp -a /etc/systemd/system/botho.service "$BACKUP_DIR/" 2>/dev/null || true
sudo cp -a /etc/systemd/system/botho.service.d "$BACKUP_DIR/" 2>/dev/null || true
sudo cp -a ~/.botho/testnet/ledger "$BACKUP_DIR/ledger" 2>/dev/null || true
sudo cp -a ~/.botho/testnet/consensus-failure.json "$BACKUP_DIR/" 2>/dev/null || true
sudo tar -C ~/.botho -czf "$BACKUP_DIR/testnet.tar.gz" testnet
sudo chmod -R go-rwx "$BACKUP_DIR"

# Verify archived ledger + node_key digests match live files before wiping
sudo sha256sum ~/.botho/testnet/node_key "$BACKUP_DIR/ledger/data.mdb" 2>/dev/null || true
sudo bash -c "diff -q ~/.botho/testnet/node_key <(tar -xzOf '$BACKUP_DIR/testnet.tar.gz' testnet/node_key)"
sudo bash -c "test ! -f ~/.botho/testnet/ledger/data.mdb || cmp -s ~/.botho/testnet/ledger/data.mdb '$BACKUP_DIR/ledger/data.mdb'"
```

> **CRITICAL SECURITY RULE — keep backups strictly ON-HOST.** Each host's
> `testnet.tar.gz` contains `node_key` (its libp2p peer identity private key),
> and `faucet.botho.io`'s `config.toml` also contains the live faucet `[wallet]
> mnemonic`. Keep `/var/backups/botho-relaunch-<YYYYMMDD>/` `0700` owned by
> `root:root` on each host and **never offload or copy these archives to
> operator workstations or shared storage**.

### Exact `~/.botho/testnet/` wipe-vs-keep list

| Path in `~/.botho/testnet/` | Action on Reset | Why |
|-----------------------------|-----------------|-----|
| `ledger/` (`data.mdb`, `lock.mdb`) | **WIPE / move aside** (after root backup) | Old chain state is consensus-incompatible; starting with no `ledger/` generates a fresh genesis block (`9ba39a7a724c…`). |
| `consensus-failure.json` | **WIPE / move aside** (archive first if present) | Terminal consensus-halt latch (`botho/src/commands/consensus_failure.rs`). Even an empty or partial file causes `botho run` to **refuse startup** before loading `config.toml`. |
| `wallet/` and `pending_txs.bin` (on **seed relays** `seed`, `seed2`, `eu.seed`, `ap.seed`) | **WIPE / absent** | Seed relays run with `[minting] enabled = false` and carry no wallet. |
| `wallet/` and `[wallet] mnemonic` (on **`faucet.botho.io`**) | **KEEP `mnemonic` in `config.toml`** (wipe any stale `pending_txs.bin`; `wallet/` state resyncs cleanly from genesis) | Preserves the faucet's receiving/mining wallet across resets without re-initializing. |
| `config.toml` (`chmod 600`) | **KEEP** | Preserves ports, `bootstrap_peers`, quorum mode, `[faucet]` limits, and on `faucet.botho.io` `[wallet] mnemonic` + `[minting] pause_on_high_balance = false`. |
| `node_key` | **KEEP** | Sibling of `ledger/` (`node_key_path_from_config`). Preserves every host's stable libp2p `PeerId` so `seeds.testnet.botho.io` DNS TXT records and peer configs need no update. |

After verification of the backup archive on each host:

```bash
# On all 5 hosts (with botho.service stopped and backup verified):
rm -rf ~/.botho/testnet/ledger ~/.botho/testnet/consensus-failure.json ~/.botho/testnet/pending_txs.bin
# On the 4 non-minter relays ONLY (seed, seed2, eu.seed, ap.seed):
rm -rf ~/.botho/testnet/wallet

# Install the pre-staged, SHA-256-verified binary:
sudo install -m 0755 /tmp/botho.new /usr/local/bin/botho
rm -f /tmp/botho.new
```

### Helper scripts in `infra/seed/` (and when NOT to use them)

All helper scripts support `--help` and `--dry-run` (prints remote commands
without SSH):

- **`reset-chain.sh`** — stops the unit (defaults to `--service botho-seed`;
  pass `--service botho` on live hosts), deletes `~/.botho/<network>/{ledger,wallet}`
  while preserving `config.toml` and `node_key`, and restarts. **Caution:** it
  does **not** create `/var/backups/botho-relaunch-<YYYYMMDD>/`, does **not**
  clear `consensus-failure.json`, and deletes `wallet/` — use the explicit
  backup + move-aside sequence above for full fleet resets.
- **`reset-to-testnet.sh`** — on-host helper to purge an accidental
  `~/.botho/mainnet` directory and verify `network == botho-testnet` on
  `localhost:17101`.
- **`reprovision-relay.sh`** — single-host recovery command when **one**
  regional relay (`eu.seed.botho.io` or `ap.seed.botho.io`) was left behind on
  an old chain (#1114) and a tagged release exists: preflights `--service botho`,
  stops it, wipes `ledger/` + `wallet/` (keeping `config.toml` and `node_key`),
  delegates to `deploy-botho.sh`, and polls local RPC until `peerCount > 0` and
  `tipHash` matches `--validator-rpc`.

## 5. Quorum & single-minter faucet configuration

### Multi-seed fleet vs. genuine solo bring-up

A lone node cannot satisfy the default `recommended` quorum (`min_peers = 1`
needs ≥ 2 participating nodes), so minting waits at *"have 1, need 2"*.

- **5-node testnet fleet (the normal case):** every node uses
  `[network.quorum] mode = "recommended"`. Only `faucet.botho.io` mints; the
  four seed hosts run plain `botho --testnet run` with `[minting] enabled = false`
  (there is no `--relay` flag on `botho run`).
- **Genuine solo bring-up (1-node test environment only):** run with
  `--mint --mint-threads 1` and configure an explicit **single self-member**
  quorum containing the node's own `PEER_ID` — **never** an empty list:

  ```toml
  [network.quorum]
  mode = "explicit"
  threshold = 1
  members = ["<this-node's-own-PEER_ID>"]   # single self-member, NEVER []
  ```

### Configuration gotchas

- **NEVER set `members = []` with `mode = "explicit"`.** `threshold = 1` with 0
  members is a degenerate quorum that can never externalize a slot; the node
  sits in `NominatePrepare` forever producing zero blocks even while logging
  `"Submitting minting tx"`.
- **Relays MUST set `[minting] enabled = false`.** A relay with no wallet and
  `[minting] enabled = true` exits immediately with
  `Error: Cannot mine without a wallet` and crash-loops under systemd.
- **Set `[minting] pause_on_high_balance = false` on `faucet.botho.io` (#2145).**
  `pause_on_high_balance` defaults to `true` in `MintingConfig`, which pauses
  minting once the node wallet holds more than `10,000 BTH` and the mempool is
  empty. Because `faucet.botho.io` is the **only** minter on testnet (50 BTH /
  block), leaving the default `true` halts block production around **block
  ~200**, before recipients have enough blocks or age-similar decoys to spend!
  Confirm `faucet.botho.io`'s `~/.botho/testnet/config.toml` matches
  [`infra/faucet/faucet-config.toml.template`](../faucet/faucet-config.toml.template):

  ```toml
  [minting]
  enabled = true
  threads = 2
  pause_on_high_balance = false
  ```

  *(Note: `--testnet-mint-until <UNIX_SECONDS>`, capped at 82 hours ahead, is a
  temporary CLI override for nodes that still have `pause_on_high_balance =
  true`. Prefer `pause_on_high_balance = false` in `faucet.botho.io`'s
  `config.toml` so no systemd drop-in deadline can expire and block restarts.)*

## 6. Stale old-protocol peers & gossip firewall (`:17100`) — #998 / #1000 / #1117

During the `6.0.0` reset (#998), zombie nodes from an older protocol advertised
higher old-chain heights that held the minter's propose-gate closed before
disconnecting. **#1000 fixed that propose-gate bug in code** (height
advertisements from consensus-incompatible peers are excluded, and `Protocol
10.0.0` refuses `< 10.x` peers at the identify handshake — during the
2026-12-23 relaunch, un-firewalled old-protocol nodes did **not** prevent the
new chain from starting).

Two operational rules still apply whenever `:17100` iptables rules are in use:

1. **Decommission any operator-controlled old-protocol nodes before reset** to
   avoid unnecessary reconnect log noise.
2. **Never strand `eu.seed.botho.io` or `ap.seed.botho.io` behind an outdated
   `:17100` iptables lockdown (#1114 / #1117).** If you apply the optional
   defense-in-depth gossip peer allowlist (`gossip-firewall.sh` +
   [`gossip-peers.conf`](./gossip-peers.conf)) on the US validators, verify that
   both external regional relays (`3.77.150.19` for `eu.seed.botho.io`,
   `3.0.209.59` for `ap.seed.botho.io`) and all three US validators' current
   VPC IPs are `ACCEPT`ed:

   ```bash
   ./gossip-firewall.sh --dry-run apply   # preview
   ./gossip-firewall.sh status            # check whether :17100 is locked down
   sudo ./gossip-firewall.sh apply        # apply + persist allowlist (operator)
   sudo ./gossip-firewall.sh remove       # return :17100 to open SG default
   ```

   An AWS security group showing `0.0.0.0/0` on `:17100` does **not** mean the
   port is open if host `iptables` has a stale `DROP` rule — always check
   `./gossip-firewall.sh status` if a regional relay reports `peerCount == 0`.

## 7. Fleet startup order & wedge recovery

### Ordered fleet bring-up

Start the minter hub first, then the US seeds, then the regional relays:

```bash
for host in faucet.botho.io seed.botho.io seed2.botho.io eu.seed.botho.io ap.seed.botho.io; do
  ssh "ubuntu@${host}" "sudo systemctl start botho.service"
done
```

> **Expected first-block delay (~60–90s).** On a fresh boot, RandomX dataset
> initialization takes over a minute before the first block is mined. Every
> node may log **one** SCP stall warning on slot 1 and then recover once block
> 1 externalizes; idle blocks then arrive ~40s apart on average (8–63s range).

### Wedge recovery (if `chainHeight` stays frozen past ~3 minutes)

1. **Inspect local RPC (`node_getStatus`) on every host** (§8): check for
   `chainHeight` frozen, `scpSlotPhase = "NominatePrepare"`, `slotStalled = true`,
   or `mintingActive = false` on `faucet.botho.io`.
2. **Check `faucet.botho.io` minting state & balance policy:** confirm
   `mintingActive == true`, `pause_on_high_balance = false`, and no
   `consensus-failure.json` or expired `--testnet-mint-until` drop-in caused a
   restart loop (`journalctl -u botho.service -n 100 --no-pager`).
3. **Check quorum configuration & peer counts:** confirm no node has a
   degenerate `mode = "explicit"` + `members = []` config (§5), and confirm
   `peerCount >= 3` (if `0` on EU/AP, check `:17100` iptables per §6).
4. **Check clock skew (`chronyc tracking`) on all validators** (§8): under
   protocol ≥ `8.0.0` (#1848), a validator whose clock lags by > 60 seconds
   rejects honest blocks as future-dated (`timestamp <= now + 60s`).
5. **Clean restart in order** (`faucet.botho.io` first, then `seed`, `seed2`,
   `eu.seed`, `ap.seed`) and re-verify convergence on local RPC.

## 8. Post-reset verification checklist (LOCAL RPC + chrony + E2E)

**Always verify against each host's LOCAL RPC over SSH (`localhost:17101/rpc`),
never solely via public HTTPS** — nginx caching (`node_getStatus` /
`getChainInfo` TTLs) and DNS can mask a stale process or fork.

### 1. Build provenance, protocol version, genesis, mesh, and single tip

Run across all five hosts (`faucet.botho.io`, `seed.botho.io`,
`seed2.botho.io`, `eu.seed.botho.io`, `ap.seed.botho.io`):

```bash
for host in faucet.botho.io seed.botho.io seed2.botho.io eu.seed.botho.io ap.seed.botho.io; do
  echo "=== $host ==="
  ssh "ubuntu@${host}" '
    curl -s http://localhost:17101/rpc -H "content-type: application/json" \
      -d "{\"jsonrpc\":\"2.0\",\"method\":\"node_getStatus\",\"params\":{},\"id\":1}" \
      | jq -c ".result | {network, nodeVersion, gitCommit, gitCommitShort, synced, chainHeight, tipHash, peerCount, scpPeerCount, mintingActive, slotStalled}"
    curl -s http://localhost:17101/rpc -H "content-type: application/json" \
      -d "{\"jsonrpc\":\"2.0\",\"method\":\"node_getIdentity\",\"params\":{},\"id\":2}" \
      | jq -c ".result | {peerId, protocolVersion, minProtocolVersion}"
    curl -s http://localhost:17101/rpc -H "content-type: application/json" \
      -d "{\"jsonrpc\":\"2.0\",\"method\":\"getBlockByHeight\",\"params\":{\"height\":0},\"id\":3}" \
      | jq -r "\"genesis=\" + (.result.hash // \"missing\")"
  '
done
```

Every host must satisfy all checks below:

| Check | RPC Method / Field | Expected Value |
|-------|--------------------|----------------|
| Network | `node_getStatus` → `network` | `"botho-testnet"` |
| Exact build SHA | `node_getStatus` → `gitCommit` | Exact target commit SHA on all 5 hosts (remember `nodeVersion` stays `"0.6.0"` on untagged builds) |
| Protocol version | `node_getIdentity` (or `getChainInfo`) → `protocolVersion`, `minProtocolVersion` | `"10.0.0"` on all 5 hosts |
| Genesis block | `getBlockByHeight({"height": 0})` → `hash` | `9ba39a7a724c…` (identical across all 5 hosts) |
| Chain advancing & converged | `node_getStatus` → `chainHeight`, `tipHash`, `synced` | `chainHeight` climbing between polls, `synced == true`, and **one identical `tipHash` across all 5 hosts** at the same height |
| Mesh connectivity | `node_getStatus` → `peerCount` | `>= 3` on every host in the 5-node fleet |
| Minting posture | `node_getStatus` → `mintingActive` | `true` on `faucet.botho.io`; `false` on `seed`, `seed2`, `eu.seed`, `ap.seed` |
| SCP slot health | `node_getStatus` → `slotStalled` | `false` after block 1 externalizes |

### 2. Clock skew well under the 60-second future bound (`chronyc`)

Since protocol `8.0.0` (#1848), consensus enforces `timestamp > MTP(last 11)`
and shrinks the future timestamp allowance from 2 hours to **60 seconds**
(`timestamp <= now + 60s`). Verify NTP synchronization on all five hosts:

```bash
for host in faucet.botho.io seed.botho.io seed2.botho.io eu.seed.botho.io ap.seed.botho.io; do
  echo "=== $host ==="
  ssh "ubuntu@${host}" "chronyc tracking | grep -E 'Leap status|System time|Last offset|RMS offset'"
done
```

Confirm `Leap status : Normal` and `System time` / `Last offset` is within a
few milliseconds (well under `< 1s`, leaving wide margin below the `60s`
consensus rejection bound).

### 3. End-to-end faucet payout + CLI wallet spend verification

Verify that external clients can both receive from the faucet and spend under
protocol `10.0.0` node-quoted fee floors (#2001, #2144):

```bash
WALLET_DIR="$(mktemp -d)"
WALLET_FILE="$WALLET_DIR/wallet.dat"

# 1. Create a fresh testnet CLI wallet and read its receiving address
botho-wallet --wallet "$WALLET_FILE" init --testnet
ADDR="$(botho-wallet --wallet "$WALLET_FILE" address | tail -n 1)"

# 2. Request 1 BTH from the public faucet
curl -s https://faucet.botho.io/rpc -H 'content-type: application/json' \
  -d "{\"jsonrpc\":\"2.0\",\"method\":\"faucet_request\",\"params\":{\"address\":\"$ADDR\"},\"id\":1}" | jq .

# 3. Wait ~1-2 blocks, sync the wallet, and verify the 1 BTH balance
botho-wallet --wallet "$WALLET_FILE" sync
botho-wallet --wallet "$WALLET_FILE" balance --detailed

# 4. Once matured (10 confirmations + >= 19 age-similar decoys on chain for the
#    20-member ring), verify a CLI spend quotes, signs, and confirms:
botho-wallet --wallet "$WALLET_FILE" send "$ADDR" 0.1 --yes
botho-wallet --wallet "$WALLET_FILE" status <TX_HASH>
```

*(Note: on a brand-new chain right after genesis, step 4 requires enough blocks
for both the 10-block spend maturity and 19 age-similar decoy outputs in the
ring builder's sampled window — around ~25+ blocks on a mint-only chain.)*

## 9. Multi-seed bootstrap discovery (`seeds.rs` & DNS TXT)

Bootstrap peer resolution (`NetworkConfig::bootstrap_peers_async`) runs in order:

1. Explicit `bootstrap_peers` in `config.toml` (if non-empty).
2. DNS TXT discovery (`seeds.testnet.botho.io` / `seeds.botho.io` in
   `botho/src/network/dns_seeds.rs`).
3. Hardcoded fallback list in **`botho/src/network/seeds.rs`**, unless
   `network.fallback_seeds = false` (#1578).

- **Testnet regional seeds are LIVE and enabled by default (#613):**
  `fallback_seeds(Network::Testnet)` unconditionally returns `seed.botho.io`
  plus `us.seed.botho.io`, `eu.seed.botho.io`, and `ap.seed.botho.io` on port
  `17100` (with dynamic peer-ID resolution), matching the
  `seeds.testnet.botho.io` TXT records. Because keeping `node_key` across a
  reset (§4) preserves each host's `PeerId`, existing DNS TXT seed records stay
  valid across resets.
- **Mainnet regional seeds remain scaffolding:** gated off by default behind
  `BOTHO_REGIONAL_SEEDS=1` in `botho/src/network/seeds.rs` until mainnet
  regional infrastructure is provisioned.

## 10. End-to-end operator reset summary

1. **Pre-reset hygiene (§2):** On all 5 hosts (`faucet`, `seed`, `seed2`,
   `eu.seed`, `ap.seed`), verify `botho.service` is not `masked`
   (`sudo systemctl unmask botho.service` if needed), archive and remove any
   incident or expired `--testnet-mint-until` drop-ins under
   `/etc/systemd/system/botho.service.d/`, and run `sudo systemctl daemon-reload`.
2. **Stage & verify binary before stopping (§3):** Obtain the `linux-aarch64`
   binary from the tagged release or `release.yml` (`dry_run=true`, artifact
   `binaries-linux-aarch64`), copy to `/tmp/botho.new` on all 5 hosts, and pass
   `sha256sum -c` on **every** host before stopping any service.
3. **Stop, root-backup, wipe & install (§4–§5):** Stop `botho.service` on all 5
   hosts; archive the outgoing binary, unit files, and `testnet.tar.gz` into
   root-only `/var/backups/botho-relaunch-<YYYYMMDD>/` (strictly on-host; verify
   `node_key` and `ledger/data.mdb`); remove `ledger/`,
   `consensus-failure.json`, and `pending_txs.bin` (plus `wallet/` on the 4
   non-minter relays only); keep `config.toml` + `node_key` (and on
   `faucet.botho.io` confirm `pause_on_high_balance = false`); install
   `/usr/local/bin/botho`.
4. **Ordered start (§7):** Start `faucet.botho.io` first, then `seed.botho.io`,
   `seed2.botho.io`, `eu.seed.botho.io`, and `ap.seed.botho.io`.
5. **Post-reset verification (§8):** Confirm via local RPC (`localhost:17101/rpc`)
   on all 5 hosts that `gitCommit` matches, `protocolVersion == "10.0.0"`,
   block-0 genesis is `9ba39a7a724c…`, `peerCount >= 3`, and all 5 hosts report
   one advancing `tipHash`; confirm `chronyc tracking` clock offset is `< 1s`
   (well under the 60s future bound); run the faucet payout + `botho-wallet`
   spend check; verify `botho-metrics` (`https://faucet.botho.io/metrics-api/health`)
   and web status/explorer endpoints.
