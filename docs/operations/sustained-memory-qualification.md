# Isolated sustained memory qualification

Issue #1452 contributes tools to #1437. A fixture passing these tools is not a
live qualification result, campaign acceptance, or recovery of #1440.

The read-only Linux sampler observes existing production processes. It does not
launch nodes, send payments, pause miners, modify a ledger, or access remote
hosts. A separately reviewed runner owns isolation, process launch, workload,
RPC observations, immutable deadlines, and teardown. Use dedicated qualification
hosts without Loom workers. Preserve historical incident hosts, markers, ledgers,
wallets and journals unchanged; do not reuse their signed intents or deadlines.

## Fixed profiles

The manifest's explicit phases are validated against these profiles. Changing a
deadline, phase, threshold or identity requires a new experiment, not a resumed
baseline. All samples carry the canonical manifest SHA256.

| Profile | Warmup | Sustained measurement | Follow-up | Total | Result scope |
|---|---|---|---|---|---|
| `minting` | 30 min | 4 h continuous minting | 2 min settling + 30 min verified idle | 5 h 2 min | `limited_minting` |
| `payments` | 30 min | 4 h sustained payments | 3 × (10 min active, 10 min idle) | 5.5 h | `sustained_payments` |

The first minting profile has **one** idle period. The production miner has no
pause/resume RPC, so the runner must arrange its normal pause condition at the
original 4.5-hour mint deadline. Do not invent three cycles, restart processes,
or suspend consensus with signals. Every declared producer must report
`mining=true` during warmup and measurement and `mining=false` during idle.
Relays must report `mining=false`. A fixed 120-second settling phase follows the deadline. It covers the normal miner
control's ten-second balance tick and the one block that mints already
pending in consensus can still externalize about a slot (40 s) later
(#1966; memqual7 saw it at +45 s). Preserve all settling observations;
no mining-state or height gate applies during those 120 seconds. Every subsequent
idle observation must report mining disabled, with no further observed height advance. A missed deadline or
continued minting yields `incomplete`; never rebase the measurement window.

For payments, every fixed five-minute active window requires the predeclared
minimum block and confirmed-transfer increments on every node. Idle means no
confirmed-transfer increment after a fixed fifteen-second boundary allowance; mining can
continue. Confirmed transfers must come from canonical chain/RPC observations,
not submission or acceptance counts. The runner must verify this provenance.
The minting profile permits a transfer minimum of zero and cannot qualify
payment behavior or authorize a 72-hour campaign.

## Manifest and runner integration

Start with [the example manifest](../../scripts/stress/sustained-memory-manifest.example.json).
Replace every placeholder and list every node, including relays. Set a distinct
campaign and chain identifier, the reviewed source commit, and the exact binary
SHA256. The artifact-to-source correspondence is a runner/build provenance
obligation; the sampler verifies executable bytes, not the build history.

1. Start the isolated production processes in individual cgroup v2 units. Use
   explicit private peer membership and external network isolation. Separate
   local directories alone do not establish a distinct cryptographic network.
2. Verify all expected nodes are ready, connected to the intended cohort, and
   using the intended source artifact. For each process obtain its actual
   identity with `python3 scripts/stress/sample_sustained_memory.py --identity PID`.
   `process_start_id` is Linux boot ID plus `/proc/PID/stat` start ticks;
   `host_id` is `/etc/machine-id`. Copy `cgroup_path` into each node entry too;
   every node on a host must have a distinct process cgroup.
3. Capture `started_at_unix_s` once at the first measurable baseline after
   readiness, then write the manifest once. Align the runner's predeclared
   miner deadline to that baseline; readiness delays cannot shorten warmup.
   Use a five-second cadence and a maximum fifteen-second gap. Retain the
   original manifest, source/build evidence, launcher configuration and clock
   synchronization evidence. Never overwrite them with a later baseline.
4. For each node and tick, obtain fresh read-only RPC observations and write a
   local observation JSON file. It must contain:

   ```json
   {
     "observed_at_unix_s": 1790000000.0,
     "pid": 12345,
     "process_start_id": "BOOT_ID:START_TICKS",
     "chain_id": "ISOLATED_CAMPAIGN_CHAIN",
     "chain_height": 100,
     "chain_hash": "0000000000000000000000000000000000000000000000000000000000000064",
     "confirmed_transfers": 0,
     "mining": true,
     "errors": []
   }
   ```

   `scripts/stress/rpc_sustained_memory.py` builds this file from one
   `node_getStatus` reply (see [x-series integration](#x-series-runner-integration)).
   It binds `mining` to `mintingActive` (the same lock
   `minting_getStatus.active` reads) and tip height/hash to the same
   `chain_state` read in that one reply, not independent non-atomic RPC reads. Tie
   the endpoint to the intended process/chain before the experiment. An RPC
   timestamp must be no older than fifteen seconds, and cannot be in the
   future. Record RPC failures in `errors`; never synthesize success counters.

5. Collect one row, appending stdout to an append-only raw file:

   ```sh
   python3 scripts/stress/sample_sustained_memory.py \
     --manifest manifest.json --node n1 --observation n1-observation.json \
     >> observations.jsonl
   ```

   Collectors read local `/proc` and cgroups; a multi-host runner invokes one
   on each host and gathers their raw files without changing rows. Preserve
   per-node order. Do not use `set -e` to silently discard error rows: sampler
   exit 2 can include a valid JSONL row describing missing evidence. Retain
   stderr and exit status too. The sampler never substitutes zero for a
   failed read. Its CLI requires Linux cgroup v2 and Python 3.10 or newer.

6. Stop collection at the fixed profile end and enforce an independent hard
   six-hour lab deadline. Keep node processes alive through the idle period.
   Missing nodes, interrupted collection, restarts, failed idle transitions,
   or insufficient workload require a fresh experiment if retried. Preserve
   the incomplete evidence instead of extending its deadline.

7. Analyze after collection:

   ```sh
   python3 scripts/stress/sustained_memory.py manifest.json observations.jsonl \
     > assessment.json
   ```

   With one raw file per host, pass every file unchanged, in any fixed order:
   `sustained_memory.py manifest.json n1.jsonl n2.jsonl ...`. The report then
   lists each file and its SHA256 under `observation_files` (a single file
   also keeps the top-level `observations_sha256`). A node whose rows are
   missing, duplicated across files or out of order is incomplete.

   The analyzer also requires the collector's own completion record (see
   [collector completion rule](#collector-completion-rule)). Files assembled
   by hand from step 5 have none, so they are diagnostic and can never pass.

   Analyzer exit codes: 0 `passed`, 1 `failed`, 2 `incomplete`. Check `scope`
   even on exit 0. Raw data is never rewritten. Archive the result together
   with raw observations, manifest and their hashes. Do not publish private
   operational artifacts automatically.

## Fixed-schedule collector

Steps 3 to 6 are tracked in `scripts/stress/collect_sustained_memory.py`
(stdlib only, Python 3.10+). It has three subcommands.

- **`schedule`** prints the absolute timeline, so the producer's
  `--testnet-mint-until` and t0 agree before anything starts:

  ```sh
  python3 scripts/stress/collect_sustained_memory.py schedule --mint-until MINT_UNTIL
  # or: ... schedule --started-at T0
  ```

  For the minting profile, `mint_until = t0 + 16200` (warmup plus sustained),
  the profile ends at `t0 + 18120`, and the independent lab deadline is
  `t0 + 6 h`. `recommended_node_end_unix_s` is the profile end plus 15 min,
  so the nodes outlive the last tick.
- **`manifest`** writes the manifest exactly once from the
  `sample_sustained_memory.py --identity PID` JSON each host printed:

  ```sh
  python3 scripts/stress/collect_sustained_memory.py manifest --out manifest.json \
    --campaign-id RUN_ID --source-revision COMMIT --chain-id RUN_ID \
    --started-at T0 --min-blocks MIN_BLOCKS --producer n3 \
    --node n1=n1-identity.json ... --node n5=n5-identity.json
  ```

  `MIN_BLOCKS` is a floor on the block-height increase in **every** one of
  the 48 fixed 300 s sustained windows, on every node. A single window below
  the floor makes the run `incomplete`. Derive it from a cadence soak
  measured on this fleet just before the manifest is built (see
  [choosing `MIN_BLOCKS`](#choosing-min_blocks)), never from a target, a
  mean, or an older run. The floor only proves the workload is active. It is
  not the memory test, so raising it gains nothing. `validate_manifest`
  requires at least 1.

  It refuses a t0 in the past (a readiness delay may never shorten warmup),
  a t0 more than an hour ahead, differing artifact hashes, shared cgroups, an
  unknown producer, a relaxed threshold (`--slope-limit` and
  `--net-growth-limit` may only tighten) and an existing output file. It
  prints the canonical `manifest_sha256`. Copy the same file to every host.
- **`collect`** samples the named local nodes on the fixed grid
  `t0 + k * 5 s` until the profile end:

  ```sh
  python3 scripts/stress/collect_sustained_memory.py collect \
    --manifest manifest.json --node n1=http://127.0.0.1:19090/rpc \
    --expected-network NETWORK --out n1.jsonl 2> n1.collector.log
  ```

  Before writing anything, it checks each named process against the
  manifest (PID, start ID, host, cgroup and executable SHA256) and refuses on
  any mismatch. It also refuses an existing output file, a profile that has
  already ended and a t0 more than an hour ahead. Each tick makes one
  read-only `node_getStatus` call per node through `rpc_sustained_memory`,
  then one local sample through `sample_sustained_memory`. Every row,
  including error rows, is appended to the new file, and each tick is
  fsynced. A tick more than half an interval (2.5 s) late is skipped and
  logged, never replayed. A late start, a slow tick, an RPC outage or a
  process restart therefore stays visible as a missed tick or an error row.
  SIGTERM or SIGINT stops it after the current tick and keeps every row.
  Collection ends at the profile end or the hard deadline, whichever comes
  first. Only when it has sampled the final profile tick without
  interruption does it append one terminal record as the file's last line,
  then fsync it:

  ```json
  {"record": "collector_terminal", "schema": 1, "manifest_sha256": "...",
   "nodes": ["n1"], "started_at_unix_s": 1790000000, "first_tick_unix_s": 1790000000,
   "ticks_expected": 3625, "ticks_written": 3625, "ticks_missed": 0,
   "rows_written": 3625, "error_rows": 0, "finished_at_unix_s": 1790018120.4,
   "complete": true}
  ```

  An interrupted, crashed or hard-deadline run writes no terminal record. A
  run that finishes after a late start or a skipped tick writes one with
  `ticks_missed > 0` and `complete: false`. The final JSON summary on stdout
  gives rows, error rows, skipped and missed ticks, `interrupted`,
  `terminal_record_written` and the file's SHA256. Exit 0 only for a
  complete, error-free collection starting at t0; otherwise exit 2. A
  collector exit is never a qualification verdict: run the analyzer on the
  files. The analyzer applies the collector completion rule below.

Run it as the node's own service user (or root): `/proc/PID/exe` and the
cgroup files must be readable. **Local mode:** on a single Linux host, give
one `--node` per local process (for example five loopback-only nodes in
separate cgroups) and use one output file. Same-host results keep the
topology limits below.

## Gate and interpretation

### Collector completion rule

The analyzer reports `incomplete` unless **every** raw file passed to it
ends with exactly one `collector_terminal` record, and that record:

- carries the manifest's canonical `manifest_sha256` and `schema` 1;
- names only manifest nodes, each once, and every row in the file belongs
  to one of them;
- has `ticks_expected` equal to the profile's grid tick count,
  `ceil(profile_s / sample_interval_s) + 1` (3625 for minting, 3961 for
  payments), with `ticks_written` equal to it and `ticks_missed` = 0;
- has `rows_written` = `ticks_written` × its node count, `error_rows` = 0,
  `first_tick_unix_s` exactly t0 and `complete: true`.

Every manifest node must be covered by exactly one such record. Each node's
observation count must equal the written ticks. Nothing may follow the
record in its file. The record is the collector's own account of its run,
so this rule is separate from the evidence checks below and adds to them.

**Threat model.** The terminal record is unauthenticated: it has no MAC or
signature, and anyone who can write the file can forge or edit it. It
detects incomplete collection and operator error, such as a late start, a
skipped tick, a restart, an interrupted run, a truncated, missing,
duplicated or extra file, or a stale manifest. It does not detect deliberate
fabrication. A hand-built record over clean rows, or one edited row
timestamp with the count unchanged, still passes. Integrity rests on what
is captured at collection time and archived: each raw file's SHA256, the
collector's stdout summary (which carries `out_sha256`) and stderr log, its
exit status, and the manifest (see step 7 and
[qualifying an x2 candidate](#qualifying-an-x2-candidate), step 5). Treat a
raw file whose hash differs from the one recorded at collection time as
untrusted.
It closes a gap: a 15 s gap tolerance alone admits a 4 s or 12 s late start,
one 9 s stall, or a collector restart with an 8 s gap (two files), although
the collector already knew each of those runs was incomplete (#1902).
Each now comes out `incomplete`. The tolerance never rebases a baseline or
replays a tick.

### Observation evidence

Every node must have complete coverage of the original warmup, measurement and
follow-up windows, with boundary error and inter-sample gaps at most fifteen
seconds. That fifteen-second tolerance applies to the timestamps of the
evidence. On its own it is not the completeness rule; the collector completion
rule above also applies. Counter regressions and PID/start changes make the run incomplete.
Source, artifact, host, cgroup, chain or manifest identity changes fail it. Malformed
or missing observations are incomplete, never implicit zeros or a pass.

For a complete node trace, the four-hour measurement uses ordinary least squares
over elapsed hours. Both **RSS + process swap** and **anonymous RSS + process
swap** must have slope ≤10 MiB/hour and end-minus-start growth ≤64 MiB.
A manifest may **tighten** either gate with `slope_limit_mib_per_hour` or
`net_growth_limit_mib` (positive, at most the defaults). They are part of the
hashed manifest, so they are fixed before t0, and the report echoes the active
values under `thresholds`. Relaxing a gate is rejected at validation; a looser
gate (one that could admit the historical 49 MiB/hour retention) needs a
separately reviewed code change, not a manifest edit.
The first measurement observation is the fixed memory baseline. Follow-up
endpoint growth also must remain ≤64 MiB against that same baseline. No moving
minimum, warmup reset, outlier deletion or later baseline selection is used.
Growth statistics from an incomplete four-hour measurement remain diagnostic.
A complete valid four-hour measurement that exceeds the growth limits fails
even if later idle coverage is missing; both findings remain in the report.
Any incomplete phase prevents a pass. A restart cannot turn a newly lower RSS
into a successful baseline.

RSS already contains anonymous RSS; do not add them together. Cgroup memory
and cgroup swap are separate aggregate diagnostics, never added to process
RSS. Explicit optional manifest limits `rss_plus_swap_limit_bytes` and
`cgroup_memory_plus_swap_limit_bytes` are absolute failure gates. Increases in
cgroup `oom` or `oom_kill` also fail even when collection is incomplete.
Resource failures take precedence over `incomplete`, whose reasons remain in
the report. Cgroup `high`/`max`, CPU time, throttling, and raw CPU/memory/I/O PSI
are retained for pressure diagnosis; pressure alone is not a configured memory
failure. Hashing each executable and collecting telemetry add observer overhead;
retain `sample_duration_s` and report the sampling setup with results.

The analyzer compares hashes only at identical chain identity and height.
Different-height tips are not evidence of a fork. A matching sampled overlap
does not prove absence of forks or complete consensus history. Five processes
on one host exercise production binaries but share hardware, kernel, caches and
failure domains; they do not establish equivalent dedicated-host performance.
State the actual topology and workload, never relabel a same-host minting pass
as full payment/campaign qualification.

## X-series runner integration

The x-series controller (`scripts/stress/controller.py` with
`scripts/stress/runtime.py`) is the real production-process runner. It reads
`node_getStatus` from every host on each monitor tick, and it pulls a resource
ring from the restricted `observer.py` export. The controller uses that ring
for its live halt gates (`runtime.check_resources`): restarts, binary, config
or node-key changes, disk headroom, low host memory and sustained swap.
**That ring cannot replace this qualification's evidence:**

- Since #1835 `observer.py` rows carry `rss_anon` and `rss_file` (bytes,
  from `RssAnon`/`RssFile`; `None` when absent, never an error row). They
  still have no cgroup memory, cgroup swap, `memory.events`, cgroup CPU or
  throttling, and no tip height or hash. `rss_anon` is the heap (the leak signal);
  `rss_file` is mostly the mapped LMDB ledger, which grows with the chain by
  design. `report.json` gives a per-node `heap_growth` (first versus last
  observer row); the final-24 h anon slope comes offline from the retrieved
  files, oldest first:

  ```sh
  python3 scripts/stress/reporting.py heap \
    n1=n1/resources.previous.jsonl,n1/resources.jsonl n2=n2/resources.jsonl
  ```

  Rows from pre-#1835 observers have no heap sample and report
  `unavailable`.
- The ring keeps about 150 s (`latest.json`). `resources.jsonl` rotates at
  64 MiB, and its process identity is systemd's monotonic start time, not
  the boot-ID start-tick identity this manifest binds.
- The controller's post-idle memory halt (`memory_cycle`) counts a cycle when
  a host, idle for five minutes after a write, sits more than 64 MiB and more
  than 1.2x above its launch baseline; three consecutive cycles halt the run.
  When both the latest row and the baseline carry `rss_anon` it compares heap
  to heap, so ledger growth in the mapped LMDB file never counts. If either
  lacks it (a pre-#1835 observer or launch baseline) it keeps the old
  total-`rss` rule. The journal key `rss_cycles_metric:<host>` and
  `report.json` `memory_cycles` record which metric each host's last cycle used.
- During degrade steps the controller deliberately re-baselines a
  scheduled restart (`check_resources` returns a new baseline). The
  sustained gate never re-baselines; any restart makes the run incomplete.

So a sustained qualification runs **alongside** the controller and never
inside its gates. On each tick, for each node:

1. On the controller (or any host with the node's RPC endpoint), write the
   observation from one read-only reply:

   ```sh
   python3 scripts/stress/rpc_sustained_memory.py \
     --manifest manifest.json --node n1 \
     --rpc-url http://127.0.0.1:17101/ --expected-network botho-testnet \
     --out n1-observation.json
   ```

   The endpoint must be explicit, with no credentials, query or fragment.
   Plain `http://` is accepted only to `localhost` or a loopback or
   private-lab (RFC 1918 / IPv6 ULA) address literal, with path `/` or
   `/rpc` (the node's JSON-RPC server answers POST on any path; `7101` is the
   mainnet default RPC port, `17101` testnet). Use `https://<host>/rpc` with
   `--ca-file` for the controller's pinned private TLS endpoints
   (`runtime.campaign_tls_context`): https requires the `/rpc` proxy path and
   a pinned CA. The file is replaced atomically. The timestamp is taken at reply receipt. A missing or
   malformed `chainHeight`/`tipHash`/`mintingActive`/`totalTransactions` is
   omitted and recorded in `errors`, never zeroed. A `network` that differs
   from `--expected-network`, or a known `gitCommit` that contradicts the
   manifest `source_revision`, is an error. The commit check needs at least
   seven lowercase hex characters on both sides. A shorter or non-hex
   `gitCommit` (or `source_revision`) is an error, never a prefix match.
   An `unknown` or absent `gitCommit` (a dev build) is not checked. The process and chain identity
   always come from the manifest. The RPC reply can only contradict it.
   Exit 2 still writes a valid observation file that describes the failure,
   including HTTP protocol failures such as a bad status line or truncated
   reply.
2. On the node's host, run `sample_sustained_memory.py` (above) against that
   file and append its stdout to the raw JSONL. The sampler keeps the
   adapter's `errors` in the row verbatim.
3. Archive the raw JSONL next to the controller's own journal and observer
   `resources.jsonl` for cross-reference. Do not merge or rewrite them.

For a minting manifest, `confirmed_transfers` is bound to
`node_getStatus.totalTransactions`, the cumulative chain-state transaction
counter (`ChainState::record_block` adds every block's transaction count).
That counter is enough for the minting profile, whose transfer minimum is
zero. It counts every transaction on the chain, not only the declared
transfer workload, so the adapter refuses it for a payments manifest. A payments
run must pass `--transfer-source FILE`, a JSON file written by a separately
reviewed canonical transfer counter for the declared workload on that chain:

```json
{
  "source": "REVIEWED_COUNTER_ID",
  "observed_at_unix_s": 1790000000.0,
  "chain_id": "ISOLATED_CAMPAIGN_CHAIN",
  "confirmed_transfers": 17
}
```

Its `chain_id` must match the manifest node. Its timestamp must be no older
than `max_gap_s` at reply receipt and not in the future. Without a valid
source, a payments observation omits `confirmed_transfers` and records an
error, so the run is incomplete rather than counted. `--transfer-source` is
refused for a minting manifest. Submission or acceptance counts from the
controller journal are never transfer evidence.

### Qualifying an x2 candidate

For a memory run intended to qualify a formal campaign, choose the node
revision before paying for the eight-hour fleet. The campaign accepts a
node built at the selected upstream harness commit or one of its ancestors.
The node reports its full build commit in `gitCommit`. A squash merge
can preserve every source file while assigning a new commit. In that case,
build the resulting upstream revision and use that Linux x86-64 executable
for both fleets. The memory verifier checks its SHA-256 against the five
collectors' manifest.

In a clean checkout of the chosen campaign harness, set `COMMIT` to the
full node revision. Both ancestry checks must succeed. Also confirm that
the campaign template, controller and selected node use the same protocol.

```sh
git fetch --no-tags https://github.com/botho-project/botho.git refs/heads/main &&
  git merge-base --is-ancestor HEAD FETCH_HEAD &&
  git merge-base --is-ancestor "$COMMIT" HEAD
```

The 72-hour x-series run cannot provide this evidence. Its producer mints
until `node_end` (no idle period), and degrade steps restart nodes on
purpose. So qualify the exact x2 node artifact on a **separate, dedicated
cohort** before the x2 fleet is provisioned:

1. Freeze a rehearsal-lifetime fleet under its own run id, for example
   `qYYYYMMDD-x2-memqual`, with `fleet_provision.infrastructure_plan(...,
   execution_mode='rehearsal_only', lifetime=8 * 3600)` and the same
   instance types as x2. Do not start a controller, observers, prefunding or
   wallet traffic.
2. Choose t0 after expected staging plus cold readiness, then run
   `collect_sustained_memory.py schedule --started-at T0`. Render the
   validators with `fleet_nodes.py render`. Its profile takes the optional
   `mint_until` key (the schedule's `mint_until_unix_s`) and a `node_end` no
   earlier than `recommended_node_end_unix_s` and inside the host lifetime.
   With `mint_until`, the producer gets `--testnet-mint-until mint_until` and
   every node still runs until the `node_end` stop timer. Without it, the
   producer mints until `node_end`, as before.
3. Before t0, start the five units. Verify quorum, peers and genesis.
4. With the producer minting, run the cadence soak and choose `MIN_BLOCKS`
   ([choosing `MIN_BLOCKS`](#choosing-min_blocks)). Do not continue if the
   soak fails its start condition. Then on each host run
   `sample_sustained_memory.py --identity $(systemctl show -p MainPID
   --value botho-RUN.service)`. Save the five records as
   `ident/n1-identity.json` through `ident/n5-identity.json`. For an
   x-series fleet, use the detached collectors below. For a manual run,
   build the manifest once with
   `collect_sustained_memory.py manifest --started-at T0 --min-blocks
   MIN_BLOCKS`, and archive the soak data with it. Then start one
   `collect` per host against `http://127.0.0.1:19090/rpc` (the
   `fleet_provision.RPC_PORT`), in a transient unit or `nohup`. Record each
   collector's stdout summary and stderr log as it runs.
   **Early abort:** if any 300 s window during warmup shows 0 blocks on any
   node, stop. Remeasure instead of spending the remaining ~5 h on a run that
   cannot pass, and use a new t0 and a new manifest.
5. After the profile end, copy each host's `n*.jsonl`, collector log, stdout
   summary and exit status, run `sustained_memory.py manifest.json n1.jsonl
   ... n5.jsonl`, and archive everything with hashes. Check each file's
   SHA256 against the `out_sha256` its collector printed. Then let the stop
   timers and host deadline run out.

#### Detached collection on the five validators

On November 11 the operator laptop rebooted before its scheduled arm job.
The five running validators reached their deadlines without taking a sample.
After the cadence soak and identity capture in step 4, arm the measurement
while the laptop is still connected. `FLEET` is the directory with the
frozen infrastructure plan, render profile, binary pin and pinned SSH config.

```sh
python3 scripts/stress/arm_sustained_memory.py \
  --fleet "$FLEET" --identities "$IDENT_DIR" --min-blocks "$MIN_BLOCKS"
python3 scripts/stress/arm_sustained_memory.py \
  --fleet "$FLEET" --identities "$IDENT_DIR" --min-blocks "$MIN_BLOCKS" --execute
```

The first command prints the fixed times and package hash. The second
checks the run, role, host deadline and live process identity on each host
before starting its systemd service. Wait for all five `armed` receipts.
If the connection drops during installation, repeat the command with the
same inputs before the five-minute cutoff. Each service builds its manifest
at T0 minus five minutes and samples the local RPC through the final tick.
The operator can disconnect once all five services are armed.

For step 5, each validator's evidence directory is
`/var/lib/botho-memqual-RUN/`. Preserve `manifest.json`, `manifest-receipt.json`,
`nN.jsonl`, `nN.summary.json`, `nN.collector.log` and `nN.exit-status` from
each host. Check that the five manifests match, each status is zero and
each raw file matches its summary hash before accepting the analyzer result.
The files persist on the original disks after the host stop timer fires.
Export and verify a copy before retiring those disks.

#### Choosing `MIN_BLOCKS`

The manifest is hashed before t0, so warmup data cannot set its floor.
Measure the cadence first.

1. **Soak.** After quorum is verified and before building the manifest, let
   the producer mint for at least 30-60 min. Poll `node_getStatus`
   `chainHeight` every 5 s on every node. Compute the height delta over
   consecutive fixed 300 s windows. Archive the raw polls and the deltas
   alongside the manifest.
2. **Start condition.** Do not start the qualification if any soak window on
   any node shows 0 blocks, or if the mean is below about 7 blocks per
   window.
3. **Choose** `MIN_BLOCKS = max(1, floor(min_window / 2))`, where
   `min_window` is the smallest soak delta on any node. Then lower it, but
   not below 1, until the chance that all 48 sustained windows meet it is
   at least 95% at the measured mean `λ`, assuming random (Poisson) arrival:
   `(1 - P(X < MIN_BLOCKS; λ))^48 >= 0.95`.

| mean blocks / window | floor 1 | floor 2 | floor 3 |
|---|---|---|---|
| 2.5 | 1.6% | ~0% | ~0% |
| 5 | 72% | 14% | 0.2% |
| 7 | 96% | 70% | 24% |
| 7.5 | 97% | 80% | 37% |
| 10 | 99.8% | 98% | 88% |
| 15 | ~100% | ~100% | 99.8% |

Blocks are paced by the consensus slot, not by PoW: the default slot is 20 s
and the idle tier is 40 s. A continuously minting producer with no wallet
traffic should therefore make about 7.5-15 blocks per window, more regularly
than random arrival would. Expect `MIN_BLOCKS = 1`. Use 2 only if the
soak's minimum window is at least 4 and its mean is at least 10. A fleet
below the start condition cannot be memory-qualified by this gate at any
allowed floor. Diagnose the cadence instead of starting.

The 2026-09-27 run (height about 4 to 47 in about 1.5 h, about 2.5 blocks
per window) is **not** a valid reference. It came from a near-genesis chain
with older consensus issues. At that cadence even `MIN_BLOCKS = 1` passes
about 1.6% of the time.

Treat x2 as memory-qualified only if this assessment is `passed` with scope
`limited_minting` for the same node SHA256 that x2 deploys. `passed` already
implies every host's collector finished with zero missed ticks (the
[collector completion rule](#collector-completion-rule)). A collector that
exited 2 can never yield `passed`, so a collector exit 2 means rerun. `incomplete`
means rerun as a new experiment, not a longer one. `failed` blocks x2 on a
leak fix. After expiry the producer pauses only under the normal
high-balance, empty-mempool policy
([bounded minting](bounded-testnet-minting.md)). If it keeps mining, the
idle gate is incomplete, not passed. During x2 itself the controller's
`memory_cycle` gate and `reporting.py heap` remain the long-horizon signal.
They do not replace this qualification. A sustained-payments profile still
needs #1437's reviewed transfer counter.

#### Verify the payment fleet binary

From the rehearsal harness checkout, replay the archived collector files
against the Linux executable selected for the next fleet.

```sh
python3 scripts/stress/verify_x2_memory.py "$MEMORY_ARCHIVE" "$NODE_BINARY"
```

For a run exported by the detached controller, use its `outcome/` directory.
Older archives keep `manifest.json`, the five sample files and their collector
summaries at the top level. The verifier hashes the executable, reruns the
memory analyzer, and checks the raw-file digests against the summaries. It
also checks the archived verdicts and checksum index when present. A successful
receipt identifies the qualification run, source revision, binary, manifest
and five sets of samples.

The x2 operator's `provision.py execute` accepts `--memory-evidence` and
`--node`. It checks the recorded instance types against the planned five
validator roles and saves `payment-memory-qualification.json` before its
first provider call. It reads `inventory.json` from the archive or the
operator's qualification fleet directory. On a fresh operator, a recovered
`outcome/` can use the copy beside its verified `final-receipt.json`.
A retry replays the retained inputs. The node installer checks the selected
binary and the sealed package against the same digest before transfer. Use
the separate payment rehearsal and campaign reports to assess those workloads.

### Inference limits

- A passing result covers only the stated `scope` and topology, for one
  artifact on one isolated chain. It is not campaign acceptance, payment
  qualification (for `limited_minting`), or recovery of historical state
  (#1440).
- Trend gates detect sustained retention over four hours. They do not prove
  the absence of slower growth that becomes visible only over days, of
  growth triggered by workload the profile does not exercise, or of
  allocator behavior that differs on other kernels or hardware.
- RPC fields are self-reported by the measured node. Sampled same-height
  hash agreement shows the sampled tips agreed. It does not show the absence
  of forks between samples. Height alone never implies agreement.
- `gitCommit` is a build-time string, and `unknown` is accepted. The
  executable SHA256 that the sampler verifies on every row is the binding
  artifact identity.

## Offline checks

```sh
python3 -m unittest discover -s scripts/stress -p '*sustained_memory.py'
python3 -m unittest discover -s scripts/stress -p 'test_fleet_nodes.py'
python3 -m unittest discover -s scripts/stress -p 'test_*.py'
ruff check scripts/stress/*sustained_memory.py
ruff format --check scripts/stress/*sustained_memory.py
```

The collector tests run the real loop with a fake clock and a scripted
`node_getStatus` over the whole five-hour minting profile. A constant trace
passes. The 49 MiB/hour trace and a tightened gate fail. A miner that never
pauses, a late start, a stalled tick, an RPC outage, a process restart and an
interrupt all come out incomplete. Per-host files join in the analyzer.
The #1902 cases keep every gap within fifteen seconds and still come out
incomplete only through the collector completion rule. They are a 4 s and a
12 s late start, an 8 s collector restart into two files, a single 9 s stall,
and a missing, non-final, duplicated, forged or wrong-manifest terminal record.
Preflight, output-reuse and configuration refusals are also covered. One run
reads real `/proc` and cgroup fixture files each tick. The rest replace only
the sampler's three filesystem readers, so they stay fast.

Synthetic controls include constant and warmed plateau traces, the historical
49 MiB/hour growth rate, swap-only growth, missing/restarted processes, altered
identities, insufficient workload, resource failures, phase deadlines and
same-height hash comparisons, and tightened/relaxed thresholds. Synthetic
`node_getStatus` series fed through the RPC adapter repeat the plateau pass,
49 MiB/hour failure, RPC outage, network drift, unpaused miner and divergent
same-height tip controls. Linux filesystem fixtures exercise the real
sampler's unit conversion, cgroup reads and process identity parsing. These
checks provide no live five-hour observation.
