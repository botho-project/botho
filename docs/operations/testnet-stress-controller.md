# Bounded testnet stress controller

Implementation tracker: #1404. Design: #1401/#1403. Offline native signer: #1402/#1405.

For a formal 72-hour x-series run, select the reviewed harness on upstream
`main` and verify that the protocol in its `scripts/stress/x-series-plan.json`
matches the qualified validator binary before provisioning. The September
schedule uses a different manifest. The x-series section covers the five
validators, rehearsal, offered load and recovery criteria.
[X-series plan](#degrade-phase-plan-x-series) · [Qualification tracker](https://github.com/botho-project/botho/issues/1576)

## Operation

The controller runs as a dedicated unprivileged systemd user service (lingering enabled) on `loom-worker-1`, separately from all five testnet nodes. Its state is `/home/ubuntu/.local/share/botho-stress-1404`. Code and the signer are installed under a versioned `/home/ubuntu/.local/lib/botho-stress-1404-*` directory with source hashes checked at startup. Local recovery material is protected outside the repository under `~/.local/state/botho-stress-1404/`.

The launch configuration pins the node and signer hashes, controller source file digests, endpoint identities, wallet allowlist and setup start. The durable SQLite journal pins its configuration digest and every submitted intent. Signed artifacts, wallet-linked inventory and private recovery material are not public evidence.

Setup has eight hours, at most 24 ordinary one-BTH grants spaced 15 minutes apart, and at most 64 bootstrap self-transfers. The first grant is not a proof of wallet spending. Bootstrap transactions split wallet outputs as eligible inputs become available. Setup must establish four mature outputs per wallet, production decoy availability, successful native four-input preparation probes, full rescan agreement and exact accounting. It then records immutable T0/end timestamps and automatically starts the 692-offer, 72-hour schedule. If these gates cannot be met, the run stops as incomplete.

Input selection spends the smallest sufficient eligible output in deterministic
order (#2023; before it, the largest-value outputs), see "Payment shape under
protocol 10.0.0" below.
For a payment or four-input readiness probe, every ring must retain at least 19
canonical, age-matched decoys after excluding **all selected real target keys**.
The per-wallet inventory count describes individually eligible outputs; it does
not establish that a four-input selection is feasible. Setup checks all eight
complete selections before any probe and repeats that check after its full
rescan, using the refreshed height. An insufficient pool waits within the
original eight-hour deadline without signing or paying for redundant splits.
Several inputs are searched only among the largest sixteen eligible outputs. The native signer
remains the final gate; unrelated signer failures still stop the run.

No missed-slot replay or automatic transaction rebroadcast occurs. A crash after the submission marker retains the hash, inputs and fee reservation and reconciles by hash. A crash before the marker can make its first submission only after querying all five nodes and only within its original slot. Orphaned/partial prepared files cause a hold. Uncertain grant responses consume their funding slot.

The public recovery stage restores a clean wallet profile and exercises controller exits after durable preparation and after recorded acceptance. The latter keeps acceptance evidence; an actually lost HTTP response is tested in the journal recovery tests and remains a hold during public operation. No public node outage, partition, miner change, CT activation, wallet application deployment or chain reset is performed.

## Observation and stop behavior

Each node runs `botho-stress-observer-1404.service`, independently of RPC. It samples resources every five seconds, exports the last 30 records, and retains bounded rotated local logs. This is deliberately more frequent than the design's idle minute: resource collection makes no RPC calls, and its measured overhead is recorded in the launch evidence. Collection expires after 82 hours.

The controller holds only a dedicated SSH key restricted to the fixed observer export command. The unit requests a private user/mount namespace and home masking, but the worker did not apply that isolation (the live process retained the host mount namespace). Files are therefore protected by owner-only permissions under the existing Ubuntu account; this is not a separate OS security principal. No operator private SSH key is present on the worker or copied by deployment; outbound observer SSH uses `IdentitiesOnly=yes`. Shared per-endpoint RPC quotas include all controller reads/writes and persist across restarts. Every 15 seconds it checks node identity, independent resources, sync and common-height block hashes. Receipt polls run every 30 seconds. All money arithmetic uses integers.

**Observer SSH diagnostics and transient tolerance (#1946).** An 80-hour run
executes about 96,000 restricted SSH observer exports (`5 hosts × 4 ticks/min ×
80 h`). Every failed export attempt—including transient ones that recover—is
recorded as an `observer_export_failed` journal event carrying `host`,
`attempt`, `consecutive_failures`, `returncode`, `stderr_tail` (UTF-8 with
replacement, control characters collapsed to spaces, bounded to 512 UTF-8
bytes), `retry`, `phase`, and `at` (plus `error` on timeouts or malformed
zero-exit output, and `expected_down` / `step` when an active degrade step
names the host). Non-faulted hosts use a two-layer fail-closed tolerance policy:

- **In-tick immediate retry:** A non-zero SSH/export exit or 10-second timeout
  retries once immediately after a 1-second backoff
  (`OBSERVER_RETRY_BACKOFF_SECONDS`), except during initial `setup` before a
  host has a baseline when `latest.json` is not yet written (`EX_TEMPFAIL`,
  exit 75), which retries twice at 10-second intervals. If the retry succeeds,
  all five hosts are observed on that tick and the host's failure counters
  reset to zero.
- **Cross-tick bound (`MAX_CONSECUTIVE_OBSERVER_FAILURES = 2`):** If both
  in-tick attempts fail on a non-faulted host that already has a verified
  baseline and a fresh (`<= 60 s`) `latest:<host>` sample, `monitor()` allows
  at most **one** missed 15-second tick for at most **one** host while at least
  `QUORUM_THRESHOLD` (4 of 5) validators supply fresh observer samples.
  `latest:<host>` keeps its genuine prior timestamp, `observer_export_tolerated`
  is journaled (`host`, `consecutive_failed_ticks`,
  `max_consecutive_failed_ticks`, `attempts`, `returncode`, `stderr_tail`,
  `last_sample_at`, `phase`, `at`), and when the next tick succeeds the
  observer's 30-record (150-second) local ring still checks every 5-second
  sample across the missed tick and resets the counters. Two consecutive failed
  ticks on a host (`>= 2`), any failure before a baseline exists or with a
  stale `latest:<host>`, simultaneous failures dropping below 4 observed hosts,
  or any zero-exit malformed/oversized payload raise `Gate` fail-closed with
  the host, attempt/consecutive-tick count, return code, and bounded `stderr`
  tail. Hosts named by an active degrade step keep `tolerate()`'s single-shot
  `expected_down_unreachable` handling.

A health/accounting/identity failure pauses admission and requires explicit investigation. A signed payment unresolved for 15 minutes, the eight-hour setup deadline, or the 72-hour end stops admission. Read-only reconciliation is bounded to another 30 minutes. A stopped run cannot silently move its end or refill missed events. The service itself has an 82-hour runtime ceiling and bounded CPU/memory; the controller also checks its own disk headroom.

Accounting records `legacy_lottery` evidence when distinct owned outpoints share
a key image and at least one is a lottery award in the checked output history.
It reports affected outpoints, award amounts, spent status and the subtotal of
awards whose shared image is already spent. The original exact `difference`
remains unchanged. Aliased awards block qualification even when that difference
is zero, because their values are not independently spendable. Reports containing
this evidence cannot mark final reconciliation verified. Archived reports without
the new field retain their existing interpretation; absence is not proof that
legacy payouts were checked. This diagnostic does not repair legacy claims or
activate LotteryV2 (#1286).

**V2 lottery awards (#1643).** On a V2 chain (protocol 7.0.0) a lottery row
carries `lotteryContext`, `cryptoOutputIndex` and `winnerOutpoint`. Its payout
has its own one-time key, so it is canonical campaign inventory that selection
may choose as an input; it is never counted as a ring decoy, matching the
signer. The chain row classifies each output. The signer's scan reports
`utxo.lottery_context`, and a V2 payout counts as inventory only when that
equals the row's `lotteryContext` exactly. It must be null on every other row.
The context is checked as strictly as the signer's: exactly the five frozen
keys (the signer rejects unknown keys), u8/u32/u64 ranges, and a nonzero tweak
below the group order. Accounting counts V2 awards as
lottery income in the same exact `difference`, and reports them apart under
`lottery_v2` (received and spent counts and picocredits, also summarized at the
report's top level). Completeness gate: every V2 payout whose `winnerOutpoint`
is a campaign-owned outpoint must be in the winner's wallet, canonical, and
under a key image no other owned output shares. Otherwise accounting records
the payout under `lottery_v2.undiscovered` and raises `undiscovered lottery
award`, and the report cannot mark final reconciliation verified. Context-less
(legacy) rows keep the `legacy_lottery` hold above, unchanged. A row with a
malformed or non-V2 context holds the run.

**Spending V2 awards (#1681).** Value selection never reaches a V2 payout
(about 1.25e8 picocredits, below every payment plus the fee headroom; the
consolidation padding of #2023 skips V2 awards),
so a campaign would discover awards and never spend one. On the isolated
discovery profile, a free-shape payment (no pinned `input_count`) whose value
selection leaves room under `max_payment_inputs` (4) also spends the sender's
oldest eligible mature V2 award: lowest creation height, then id, and only if
every ring's complete-set decoy pool still holds. Its id is recorded as
`award_input` in the selection evidence. The award's value returns as change,
so the exact `difference` is unchanged. Pinned correctness shapes, readiness
probes and prefund splits are never widened. Campaign activation journals
`award_spend_policy` (`version`, `min_received`); the report's
`lottery_v2_spend_expectation` then fails, and the run cannot report
`complete`, when more than `min_received` awards were received and none spent
by campaign end. The threshold defaults to 16 and is pinned with the optional
plan block `"lottery_v2": {"min_received_for_spend": N}`. A journal without
the marker (an older harness) reports `not_evaluated`.

**Lottery preflight.** Before a campaign or a prefund starts, every node must
report `getChainInfo.lotteryRules == 2` and `protocolVersion == "10.0.0"`.
A mismatch holds setup before a transaction is signed. The result is
recorded once in the journal (`lottery_preflight`); afterwards the per-tick
identity check pins the same binary.

To stop admission, create an owner-readable `STOP` file in the state directory. Do not delete the journal, edit the launch manifest, rebuild a transaction, or restart the service as a means of clearing a hold. Review the evidence and create a separately identified decision/run if continuation is warranted.

### Controller behavior during a degrade step

With an x-series plan (`degrade_steps`, see "Degrade phase plan" below), the
controller keeps the campaign running on the healthy validators while a step's
named hosts are faulted. Everywhere else it still fails closed. One helper
decides this: `fault_view(now)` returns the step active for
`fault_start <= now < window_end` (absolute times from the journal `start`),
with its `expected_down` hosts (`target_hosts`) and `expect`.
`live_hosts(now)` is `HOSTS` minus `expected_down`. With no active step, or
with no `degrade_steps` at all, `live_hosts()` is exactly `HOSTS` and every
check below behaves as before. A step relaxes nothing for a host it does not
name, and nothing outside its window.

- **Monitor.** It still reads every host. A failed `node_getStatus` or observer
  read from a named host is recorded as `expected_down_unreachable` and the
  host is marked `{expected_down: true}`. It is not a monitor error. Identity
  checks run on every reachable host. The unsynced timer is suspended for
  named hosts until `window_end`, and for **all** hosts during a `safe_halt`
  step. Finalized-hash agreement uses the common minimum height of every
  reachable host, so an isolated or netem'd host that is behind is still
  included.
- **Restarts.** A named host's observer ring goes to `check_resources()` with
  its step window (#1586). The one accepted restart is persisted as
  `baseline:<host>`, with `rebased_step` stored in the same row. That makes it a
  single journal write. A second non-`None` re-baseline in the same step is a
  `Gate`.
- **Rejoin deadline.** At the first monitor tick at or after `window_end`,
  each named host must be reachable, synced, and at or above the minimum
  height of the hosts that neither this step nor the active one names.
  Otherwise the run halts with `<step>: <host> failed to rejoin by window end`.
  The check is recorded once as `rejoin:<step>`.
- **Admission.** `gate()` ignores `synced` for named hosts. During a
  `safe_halt` step it raises `Quota` (a pause) for the whole window. New
  payments are hashed over `live_hosts()` and never routed to a named host. A
  row that is already `prepared` keeps its recorded ingress. Its prepared-row
  status check asks only the live hosts. A submit to an ingress that has gone
  down fails into `unknown` and halts as before.
- **Reads.** `sync()` output and spent-image reads, and `observe_fees()` block
  reads, rotate deterministically over `live_hosts()`. Scan and fee tips are
  the minimum over live hosts. `observe_fees()` skips named hosts and records
  `fee_quote_skipped` for each.
- **Confirmation (decision 6).** During a step a payment is `confirmed` when
  every live host returns `confirmed` with agreeing receipts. Load is not
  paused. Its named hosts are recorded in `info.deferred_hosts` and
  `deferred_step`. A spent-image check run during a step does the same. After
  the step's `window_end`, and while no later step names those hosts, the
  reconciler fetches each deferred host's `getTransaction` and
  `chain_areKeyImagesSpent`. These must match the saved receipts and spent
  state, including on rows already `reconciled`, or the run stops with
  `fleet transaction receipt disagreement` or `spent-input state disagreement`.
  The saved receipts and the hosts being checked must together cover all
  five validators. The agreed inclusion height must match the height in
  the journal. Verified rows record `deferred_verified` and drop `deferred_hosts`.
  Each validator's receipt for a controller-signed payment must include the
  signed transaction hash. Its fee, output count and total must match the
  signed payment, and each input's finalized spend height must match the
  receipt's block height. The same checks apply when resuming a saved receipt.
- **Halt timers.** The 300 s unconfirmed and 900 s unresolved ages exclude
  time inside `safe_halt` windows, and nothing else.
- **Phase boundary.** A payment still carrying `deferred_hosts` from a step
  whose window ended by the boundary is a `Gate`, not a drain wait. A step that
  opens with its phase (D1 at 48 h) is not yet due at that boundary.
- **Memory.** A named host's samples are never post-idle RSS evidence during
  its step. A stopped node's error row is not stored as `latest:<host>`.

## Results

- `report.json`: current sanitized status, phase counts, fees, accounting, latency, fleet and resource snapshots. The discovery controller publishes the file after checking signed fees and computing the workload verdict. If those checks fail, the prior report keeps its original timestamp.
- `report.json` `discovery.offer_deferrals` (v2, #1615): for `rehearsal` and
  `campaign`, the distinct due offers held back because their sender still had
  a pending spend (`sender_busy`), `max_inflight` was full (`inflight_cap`), or
  the admission pass ended before reaching them (`admission_backlog`, #1618:
  controller throughput, i.e. the per-tick wall-clock budget or attempt bound),
  `offers_deferred`, `skipped_after_deferral`, and `binding_limit` (the reason
  that held back the most offers; `null` when none). The rehearsal summary
  carries its own copy. Each deferral is journaled once per offer and reason as
  an `offer_deferred` event with its lag at first deferral.
- `reports/`: six-hour snapshots; the current report is also updated on hold, phase transition and completion.
- `activated.json`: exists only once setup actually passes; immutable workload start/end.
- `journal.sqlite`: durable intent/input/request/transition records (protected).
- `artifacts/`, `probes/`, `wallets/`, `inventory.json`, `blocks.jsonl`: protected operational state.
- `blocks.jsonl` (#1633): the checkpointed output history, one block per line
  in height order. It is appended after each sync validates new blocks and
  replaced atomically only when the in-memory history does not extend it. A
  torn final line from a crash is ignored and truncated by the next append; a
  corrupt or out-of-order whole line fails closed. A pre-#1633 `blocks.json`
  is still loaded when no log exists and is converted on the next write.
- `inventory.json` (#1633): evidence only; it is never trusted after a
  restart. Owned outputs omit the signer's `kem_ciphertext`, which stays in
  `blocks.jsonl` under the same output id. It is rewritten atomically on every
  full sync and otherwise at most every five minutes.
- Controller unit budget (#1633): `MemoryMax=3G`, no swap, `CPUQuota=100%`,
  `MALLOC_ARENA_MAX=2`; see `staging.py` for the measured basis.

The controller reports actual coverage. Native headless signing does not establish web wallet, MetaMask Snap or confidential-amount acceptance. The full showcase gates remain open.

## Verification before activation

`python3 -m unittest discover -s scripts/stress -p 'test_*.py'` includes offline plan validation, a fake-clock traversal of all 692 offers, input/fee/submission/RPC bounds, durable crash markers, missed-slot/phase holds, and resource/network breakers. The signer has separate production loopback RPC/mempool/ledger receipt → spend → restore → spend acceptance and protected artifact tests. A live read-only preflight verifies five identities/checkpoints, restricted observer access, full-chain scans and zero opening wallet balances.

The deployment script has explicit `observers` and `controller` operations. It uses operator credentials only on the local machine, refuses to overwrite an existing experiment journal, stages owner-only private files, and installs versioned units. Invoking its controller operation activates setup; it must follow the acceptance gates above.

### Running the degrade phase

`scripts/stress/faults.py` executes the `degrade_steps` schedule (D1–D5, see
[Degrade phase plan](#degrade-phase-plan-x-series)) against the **isolated
qualification fleet only**. For x1 it runs on the operator laptop over the
existing SSH access (`ssh -F <operator-ssh-config> <role> -- …`). The inventory
role name (`controller`, `n1`…`n5`) is the SSH alias.

```
python3 scripts/stress/faults.py dry-run --plan <staged x-series plan> \
    --inventory inventory.json --unit <node unit> [--start <T0>] \
    [--controller-stop controller:<controller state dir>]
python3 scripts/stress/faults.py run --plan <staged x-series plan> \
    --inventory inventory.json --ssh-config operator-ssh-config --unit <node unit> \
    --start <T0 from activated.json> \
    --controller-stop controller:<controller state dir> --journal faults.jsonl
```

`--start` is the campaign start in UNIX seconds, copied from the controller's
`activated.json`; the laptop cannot read the controller's SQLite journal. Review
the `dry-run` output, which lists every command with its absolute UTC time
(`T0+<s>` without `--start`), before launching `run`.

**Manual single step (rehearsal only, #1610).** A `rehearsal_only` plan
validates its `degrade` block but schedules nothing. `--only <step> --at now`
takes that one step from the plan, for example the rehearsal's single manual
D1, and runs it immediately. The step is re-validated by the planner's own
`expand_degrade()`, keeps its `fault_seconds` and `recovery_seconds`, and
starts 30 s after launch, after the same minting prechecks. It also gets the
same dead-man, stop confirmation, restore, verify and journal. Omit `--start`.
A campaign plan refuses `--only`, because it runs its whole schedule. The
rehearsal controller has no scheduled window for a manual fault, so use this
only on a rehearsal-only fleet:

```
python3 scripts/stress/faults.py run --plan <staged rehearsal plan> \
    --inventory inventory.json --ssh-config operator-ssh-config --unit <node unit> \
    --only D1 --at now --controller-stop controller:<controller state dir> --journal faults.jsonl
```

**Refusals.** Without `--only`, the executor refuses a plan without
`degrade_steps`, including a `rehearsal_only` plan whose `degrade_steps` is
`[]` (an empty schedule is never run as a schedule). It also refuses a target missing from the inventory or equal to the plan's
`producer_role`; an inventory hostname or alias that is a public
`runtime.HOSTS` name; a private IP outside RFC1918; and a malformed unit. At
launch, and again 30 s before each fault (so the check never eats into the
30 s late window), it reads `node_getStatus` on each target over the same SSH,
from `http://127.0.0.1:19090/rpc`: `fleet_provision.RPC_PORT`, the staging
renderer's `rpc_port` (override with `--status-url`). It **refuses to fault a
host that reports `mintingActive`**, or whose status cannot be read, whatever
the plan names as the producer. A refusal applies nothing and exits 2.

**Faults.** D1 is `systemctl stop` and records the unit's `Result` (`timeout`
means systemd had to SIGKILL). D2 is `systemctl kill -s SIGKILL`. D3 adds
iptables chain `botho-x-<step>` dropping tcp and udp port 17110 to and from the
**other n-nodes'** private IPs only; SSH, 443 and the controller stay
reachable. D4 adds a 4-band `prio` root qdisc on `--dev` (default `ens5`) with
netem on band 4 and `u32` filters for `sport` and `dport` 17110. D5 is D1 on
both targets together. Each step's start is `T0 + fault_start_offset`. A step
the runner reaches more than 30 s late is recorded as `skipped_late` and never
run late. An apply is never retried; a failed apply is restored at once.

**Stop confirmation (D1, D2, D5).** After the stop or kill, the runner polls
`systemctl is-active <unit>` every 5 s until it reports `inactive` or `failed`
(the units are `Restart=no`, so a SIGKILL leaves `failed`). It journals one
`stopped` line per target with `active_state` and `polls`. The stop must be
confirmed at least 60 s before `restore_at`, so the controller's restart gate
never sees the old process outlive the planned restore. If a target is not
confirmed stopped by then, the runner restores it at once and marks the run
incomplete (exit 1).

**Dead-man guarantee.** Before each fault, the runner arms an on-host transient
timer, `botho-x-restore-<step>-<role>` (one per target for D5), that runs the
same idempotent restore 120 s after the planned restore time. The node is
therefore restored even if the laptop, its SSH session or the runner dies. The
normal path runs **restore, then verify, then disarm**, per target. The verify
checks that the unit is `active`, that `iptables -S` shows no `botho-x`, and
that `tc qdisc show` shows no `prio` or `netem`. The runner disarms a target's
timer only after that target's restore and verify both pass. A failed restore
or verify leaves the timer **armed**, so the dead-man still runs its restore.
A late firing is harmless because the restore is idempotent. A failed
restore or verify also writes `STOP` in the `--controller-stop` directory
through the same SSH (`sudo -n touch <dir>/STOP`). The runner then prints the
manual restore commands, names the dead-man timers that are still armed and
when they fire, and exits 3.

**Manual restore**, on the target (replace `<step>`, `<unit>`, `<dev>`):

```
sudo systemctl start <unit>                               # D1, D2, D5
while sudo iptables -w -D INPUT -j botho-x-<step>; do :; done   # D3
while sudo iptables -w -D OUTPUT -j botho-x-<step>; do :; done
sudo iptables -w -F botho-x-<step>; sudo iptables -w -X botho-x-<step>
sudo tc qdisc del dev <dev> root                          # D4
sudo systemctl stop botho-x-restore-<step>-<role>.timer   # only after the verify passes
```

**Journal.** Every action appends one line to `faults.jsonl`:
`{step, role, action, phase, planned_at, at, ok, stderr_tail}` plus
`unit_result` on `result` lines, `active_state` and `polls` on `stopped` lines,
and `minting_active` on `precheck` lines. `phase` is `precheck`, `apply`,
`restore`, `verify`, `disarm` or `warn`.

**Laptop conditions warn, never stop** (the w9 lesson): low local disk, clock
skew against the controller and slow SSH are journalled as `warn` and the
schedule continues.

- **Keep the laptop awake** for the whole degrade phase: run under
  `caffeinate -i` on macOS. A sleeping laptop turns steps into `skipped_late`;
  the dead-man still restores any fault already applied.
- **SSH ControlPath** sockets must stay under 104 bytes (the w10 lesson). Use a
  short `ControlPath`, such as `~/.ssh/cm-%C`, in the operator SSH config.

## Fresh isolated campaign profiles

Historical launch files without `targets` retain the original five destinations.
A fresh profile must explicitly map all five **logical roles** in this order:
`seed.botho.io`, `seed2.botho.io`, `faucet.botho.io`, `eu.seed.botho.io`,
`ap.seed.botho.io`. These become journal role labels, not network destinations.
The faucet role must point to the new funded producer. Each entry is:

```json
{"role":"seed.botho.io","rpc_url":"https://n1.example.internal/rpc","observer_ssh_target":"botho@n1.example.internal"}
```

The five HTTPS URLs must be distinct and exactly equal `plan.endpoints` in order;
all five SSH targets must also be distinct. URLs cannot carry credentials,
queries, fragments or alternate paths. HTTPS supports an explicit port; observer
SSH uses port 22. Missing or partial explicit profiles fail before journal or
network access. Changing only `plan.endpoints` never retargets a legacy run.
New profiles disable environment HTTP proxies, retain redirect refusal and TLS
hostname/certificate verification, and include the actual mapping in reports.
They require `known_hosts_sha256` alongside `known_hosts`; strict host-key checking
and `IdentitiesOnly=yes` remain enabled. `tls_ca_file` plus `tls_ca_sha256` can pin
a private CA bundle for this process only; neither global trust nor TLS checks
are changed. Launch/profile digests still prevent editing an initialized run.

`deploy.py stage --profile /private/profile.json --output /private/fresh-bundle`
validates every input and prepares protected local bundles without SSH. Adding
`--execute` installs **inactive, disabled** services using explicit operator SSH
credentials; it never starts nodes, observers, controllers or funding. Both the
output directory and every remote campaign state/package/unit/control-file leaf
must be absent. **Staging retry (#1610).** sshd reads the observer key from the
fixed per-account file `/etc/ssh/authorized_keys/<user>`. A retry therefore
needs fresh run-scoped `state`, `package`, `unit` and `export_wrapper` paths,
for example with an attempt suffix, and it still collides on that one file.
`deploy.py stage --execute --replace-observer-keys` lets the installer replace
it atomically. It does so only if the existing file is a root-owned regular
file that contains nothing but staging-rendered
`restrict,from="…",command="/usr/local/libexec/…" ssh-ed25519 …` lines. Any
other content still refuses. Nothing else is ever replaced. Existing parent directories are allowed; control parents must
be root-owned and not writable by other users. Packages, units, authorized keys
and export wrappers are root-owned. State and wallets belong to the configured
service account. Operator credentials are never shipped. This mode cannot fall
back to the legacy deploy target or old binary pins. Legacy `observers` and
`controller` deployment commands retain their original behavior and are **not**
the fresh isolated launch path.

The deployment profile is version 1 and contains these fields:

- `run_id`: unique lowercase campaign name; every new state/package leaf and
  unit name contains it.
- `plan_file`, `signer`, `adapter_source`, `node_sha256`: reviewed local inputs
  and explicit source/artifact identities. Update the copied plan's `node_commit`
  and endpoint list for the new cohort; keep budgets, schedule and genesis honest.
- `setup_start`, `end`: fixed UNIX seconds. `end` is the independently enforced
  infrastructure cutoff and must leave 80.5–82 hours after `setup_start` for the
  eight-hour setup, 72-hour workload and 30-minute drain. If prewarming for 30
  minutes, `setup_start = cohort_activation + 1800`; freeze the host cutoff from
  provisioning and separately verify enough time remains. The preparer does not
  extend the host cutoff or deploy its enforcement.
- `targets`: the five ordered mappings above.
- `controller`: `deploy_ssh_target` (operator `user@host`), unprivileged service
  `user`, fresh `state`, root-owned `package` under `/opt/` or `/usr/local/lib/`,
  and fresh `.service` `unit`.
- `observers`: five entries in role order, with the same component fields plus
  `role`, `node`, `export_wrapper`, and `authorized_keys_file`. `node` contains
  **all** of `node_unit`, `binary_path`, `data_dir`, `config_path`, `node_key_path`.
  The observer service user must equal its configured SSH export user and must
  be able to read its own node's process/config/key metadata. Sharing the node's
  dedicated account permits this without sudo. Infrastructure must separately
  ensure the node unit can write only node data, not observer evidence.
- `operator_identity`, `operator_known_hosts`: local operator access only.
- `observer_key`, `observer_public_key`, `observer_known_hosts`: fresh restricted
  export credentials/trust. Verify the public/private key pair before staging.
  Staging installs a root-owned fixed export wrapper under `/usr/local/libexec/`
  and an exclusive root-owned authorized-keys file under `/etc/ssh/authorized_keys/`.
  The key is restricted to `controller_ip` and the wrapper; the controller passes
  no remote command. Infrastructure must configure sshd to use this authorized
  keys file, disable forwarding/TTY, and enforce the same fixed command. For
  x-series fleets, `fleet_provision.bootstrap()` already does the first two
  (see below). After staging, run `fleet_provision.observer_sshd_install(<export_wrapper>)`
  as root on each node to add `ForceCommand`.
- `controller_ip`: the private source address allowed for observer export.
- `hosts_file`: a private-address hosts file covering every RPC/SSH target name.
  Its hash is pinned and it is mounted read-only as `/etc/hosts` **inside the
  controller unit only**. No host-wide or public DNS aliases are changed.
- `wallets`: eight distinct `{address,key}` records for fresh owner-only mnemonic
  files. Staging never adopts old wallets, journals or signed artifacts.
- Optional `tls_ca_file`, `tls_ca_sha256`: the verified private CA described above.

OS accounts, private routing/firewalls, TLS servers, node deployment and absolute
host shutdown timers are infrastructure prerequisites, not effects of this
staging command. For x runs, validator configs, node units, node-stop timers,
nginx sites and this profile's `targets`/`observers[].node` are rendered by
`scripts/stress/fleet_nodes.py` (see "Validator staging for x runs" below). Verify the staged source/binary/profile hashes, forced export,
private TLS identities, five-node genesis/quorum readiness and zero opening
wallet balances before separately activating observer and controller units.
Activate before the frozen setup time; do not modify staged launch files or
reuse a missed attempt. The service's `RuntimeMaxSec` is defense in depth and
resets on restart; the independent absolute host deadline remains required.
Controller recovery-stage exits need `Restart=on-failure`, while a held journal
must remain held. A 72-hour run starts only when the existing inventory, decoy,
full-rescan, native four-input and exact-accounting gates pass.

A fresh isolated cohort with stock testnet genesis is a separate operational
campaign, not a new cryptographic network or historical-chain recovery. Its
results must identify the new endpoints and effective quorum. Continuous mining
does not establish idle-memory coverage; the existing observer/controller checks
must actually observe mining stopped. No unrelated issue-closure requirement is
introduced by this profile.

### Validator staging for x runs

x-series validators are staged from the tracked, stdlib-only renderer
`scripts/stress/fleet_nodes.py`, which replaces the config half of the untracked
w-series `stage-nodes.py`. It makes no SSH calls:

```sh
python3 scripts/stress/fleet_nodes.py render --profile profile.json \
  --inventory inventory.json --identities identity/ \
  --producer-mnemonic /private/producer.mnemonic --output /private/payloads
```

The output directory must not exist. It receives one `payload-<role>` directory
per validator (`config.toml`, `node.service`, `node-stop.service`,
`node-stop.timer`, `nginx.conf`, `paths.json`, all mode 0600) and
`staging-fragment.json`. The operator's untracked installer (rsync plus
`install.sh`, accounts, journald) consumes the payloads; TLS identities are
generated separately.

- **Profile:** exactly `run_id` (`qYYYYMMDD-xN-<label>`, validated by
  `fleet_provision.validate_run_id()`), `producer_role`, `node_end` and
  `rpc_requests_per_minute`, plus an optional `mint_until`. That is an
  integer epoch after now and strictly before `node_end`. It moves only the
  producer's `--testnet-mint-until` earlier, so a sustained-memory
  qualification cohort gets a real idle period while every node runs until
  `node_end`. See [the qualification runbook](sustained-memory-qualification.md#qualifying-an-x2-candidate).
  Campaign profiles omit it. Hostnames (`<role>.<run_id>.internal`), paths
  (`/opt/botho-<run_id>`, `/var/lib/botho-<run_id>`) and unit names
  (`botho-<run_id>.service`) are derived from `run_id`, so no token rename is
  needed.
- **Inventory:** all six roles with distinct RFC1918 `private_ip` values.
  Identities (`nodes.json`) give a distinct `peer_id` for each of `n1`..`n5`.
- **Ports:** `gossip_port`, `rpc_port` and `metrics_port` come from
  `fleet_provision.GOSSIP_PORT`, `RPC_PORT` and `METRICS_PORT` (17110, 19090,
  19100). The security group uses the same constant. RPC and metrics ports must
  differ, because the testnet default `metrics_port` collides with `rpc_port`.
- **Quorum:** explicit, `threshold = 4`, with the four other validators as
  `members` and never self. The node counts self in the quorum size, so this is
  4-of-5 with f = 1. The threshold is a module constant, not a profile knob.
- **Isolation:** `fallback_seeds = false`, `dns_seeds.enabled = false`, and
  `bootstrap_peers` are the four other validators' private
  `/ip4/<ip>/tcp/17110/p2p/<id>` addresses. No public seed hostname is ever
  rendered.
- **Producer:** only `producer_role` gets `[wallet] mnemonic`,
  `[minting] enabled = true` and `--mint --mint-threads 1
  --testnet-mint-until <node_end>`. The mnemonic is read from an owner-only
  regular file and appears only in that role's payload. Other roles get no
  `[wallet]` and `[minting] enabled = false`. No config has `ledger_rules`.
- **Exact keys:** every rendered config is parsed back with `tomllib` and must
  have exactly the reviewed key set at each table level. The node ignores
  unknown keys silently, so a typo is refused at render time.
- **Unit:** `Restart=no` (any restart not made by the fault executor is a
  failure), `TimeoutStopSec=30`, `RuntimeMaxSec` of 81.5 h, `IPAddressDeny=any`
  with `IPAddressAllow` for localhost and each inventory IP only. A separate
  node-stop timer stops the unit at `OnCalendar = node_end`.
- **nginx:** `location = /rpc` proxies to `127.0.0.1:<rpc_port>/rpc` and
  `location = /metrics` to `127.0.0.1:<metrics_port>/metrics`, the standalone
  metrics server. Everything else returns 404. The RPC listener's own
  `/metrics` lacks the node-loop histogram that the degrade recovery
  measurements read.
- **Staging fragment:** `targets` in `HOSTS` order (`n1`..`n5`, rpc URL
  `https://<hostname>/rpc`, observer SSH as `botho@<hostname>`) and
  `observers[].node` blocks. These are validated with `campaign_targets()` and
  `observer.node_config()`; copy them into the deployment profile above, and
  list the same URLs as the plan's `endpoints`.

The renderer refuses a public inventory address, a malformed `run_id`, self in
`members`, equal RPC and metrics ports, and a producer mnemonic file that is
not owner-only.

## Opt-in discovery campaign (schema 2)

`testnet-discovery-v2.json` replaces sparse endurance scheduling for **fresh,
isolated** campaigns. It does not alter, migrate, resume, or reinterpret retained
schema-1 journals. The purpose is finding failures under repeated work, mixed
transaction shapes, restored wallets, and changing load. A nominal schedule is
not a measured capacity result.

| Hours after T0 | Work |
| --- | --- |
| 0–1 | 4 payments/minute; explicit 1-, 2-, and 4-input probes at 1x/2x/4x fees |
| 1–24 | Continuous 4 payments/minute |
| 24–30 | The one long idle window; monitoring and receipt reconciliation continue |
| 30–42 | 12 payments/minute, with the final five minutes of each hour at 30/minute |
| 42–48 | 4 payments/minute after an independent wallet restore check |
| 48–72 | Repeat at 4 payments/minute, then final reconciliation |

The default expands to **22,680 campaign offers**, plus **540 rehearsal offers**.
A pinned integer seed chooses wallet order, recipients, amounts, and submission
ingresses reproducibly. Three adjacent fee-tier offers share their amount;
the first nine cover matched 1/2/4-input cohorts. Subsequent payments can combine
up to four inputs. A payment spends the smallest eligible output that covers the
amount plus `max_single_signed_fee`, plus up to two smaller outputs to
consolidate (#2023); only when no single output covers does the selector search,
at most 2,516 combinations among the largest sixteen canonical eligible outputs,
for the covering combination of least value. It excludes the entire selected
set from every ring and preserves the production ten-block age floor and 19
decoys. Structured selection evidence distinguishes maturity, unavailable or
reserved inputs, insufficient decoys, and value/complete-set failures. The seed,
intent, selected inputs, native artifact, and failure transition preserve a
counterexample for replay **offline**, never resubmission.

Phase boundaries allow up to 120 seconds for the preceding phase's natural
inflight tail to reconcile. Offers keep their original times; there is no
catch-up or clock shift. Missed offers, accounting differences,
unresolved spends, node identity changes, and disagreeing receipts still prevent
escalation.

**Start slots across a boundary (#1627).** A boundary gate drains the previous
phase, then runs a full sync and accounting (and, at 42 h, the wallet restore)
before it releases. On x1 that took about 197 s. The new phase's offers are
still journaled at their scheduled `offered` times while the gate waits, but:

- an offer whose phase gate has not released has no start slot yet, so it is
  never `generator_slot_expired` and cannot be prepared;
- once the gate releases, an offer's 120 s start slot (`start_slot_grace_seconds`)
  is measured from `max(offered, release)`, for `materialize()` expiry and for
  the prepare and submit deadlines alike. Offers made after the release are
  unaffected;
- the release time is written with `active_phase` in one transaction
  (`phase_release` in the journal, plus a `phase_gate_released` event with
  `gate_wait_seconds` and `gate_held_offers`). A restart before the release
  re-runs the gate from the top; a restart after it keeps the recorded time.
  A journal from before #1627 anchors already-released phases at their own
  boundary, which is the old rule;
- the `max_queued_intents` bound still counts gate-held offers. A gate wait
  longer than that many offers is reported as `generator_queue_limit`.

Lag is always measured from the immutable `offered` time: `offer_deferred`
`lag_seconds`, `offered_to_reconciled_seconds` and rehearsal lag. For an offer
made while its gate was closed, that lag includes the gate's wait. Its
`offer_deferred` event also carries `gate_held_seconds` (`release - offered`),
and `report.json` `discovery.phase_releases` lists each phase's `boundary`,
`released` and `gate_wait_seconds`. The previous phase stays strict: the drain
is still bounded, and an earlier failed or skipped row still holds the
boundary. Degrade verdicts still select offers by `offered`. D1, whose window
opens at the 48 h boundary, therefore counts its gate-held offers as in-window
payments, and they are delivered rather than missed. Existing journal crash/ambiguous-submit checks apply to both profiles.
V2 restores a wallet but does not automatically kill validators or restart a
controller; those fault semantics continue to have offline fault-injection tests.

### Degrade phase plan (x-series)

`x-series-plan.json` is the v2 plan with one scoped exception: a scripted
`degrade` phase that faults validators on the **isolated qualification fleet**
and checks recovery. It is **never** for the public testnet. Schema v1 (the
public-testnet format) rejects `faults.validator_degrade_phase` and any
`degrade` block, and v2 still rejects every `public_*` fault key, `isolated_only`
other than `true`, and public ingresses.

- **Opt-in.** `faults.validator_degrade_phase: true`, accepted only by the
  isolated v2 planner. An absent key means `false`. The opt-in and a top-level
  `degrade` block require each other.
- **Block.** `degrade.phase` names a plan phase, `producer_role` names the
  minting producer (`n3` on the qualification fleet), and `steps` lists the
  faults. Each step has exactly `id`, `action`, `targets`, `start_seconds`
  (from the phase start), `fault_seconds` (60–3600), `recovery_seconds`
  (300–3600), `offers` (`continue` or `none`) and `expect` (`progress` or
  `safe_halt`). Actions: `stop_restart` (`systemctl stop`, SIGTERM),
  `kill_restart` (SIGKILL), `isolate` (no restart), `netem` (also requires
  integer `loss_percent` 0–50 and `delay_ms` 0–2000) and `stop_restart_pair`.
- **Rules.** Steps are ordered and lie wholly inside the named phase, recovery
  included, so only one is active at a time. Targets are distinct `n1`–`n5`
  roles and never the producer. Single-target actions take one target;
  `stop_restart_pair` takes two and, being below the 4-of-5 quorum, must be
  `expect: safe_halt` with `offers: none`. For an `offers: none` step no
  campaign offer may fall in `[fault_start − 300 s, window_end)`, so in-flight
  payments confirm before quorum is lost.
- **Expanded schedule.** With the opt-in, the summary carries `degrade_steps`:
  `id`, `action`, `targets`, `target_hosts` (the `runtime.HOSTS` strings,
  `n1`–`n5` in order), `offers`, `expect`, the netem parameters on `netem`
  steps, and three integer offsets in seconds from campaign start:
  `fault_start_offset` (fault applied), `restore_offset` (= fault start +
  `fault_seconds`; the executor restarts, un-isolates or removes netem) and
  `window_end_offset` (= restore + `recovery_seconds`; the node must have
  rejoined and the step verdict is taken). This is the one schedule the
  restart gate, controller tolerance, fault executor and verdicts read.
  Without the opt-in the key is absent and existing summaries are unchanged.
  In `rehearsal_only` mode the block is still validated but `degrade_steps` is
  empty: no fault is scheduled.

The x-series plan keeps every v2 budget and the seed, and splits the old
48–72 `repeat` into `degrade` 48–54 and `repeat` 54–72. Since #1620 its peak is
**20/minute**, not v2's 30/minute: the rehearsal offers every 3 s (360 offers)
and each five-minute burst in hours 30–42 is 100 offers at 3 s instead of 150
at 2 s. x1 measured a controller ceiling of about 26/minute (median prepare gap
1.57 s), so a 30/minute rehearsal backlogs and holds; 20/minute leaves about 25 %
headroom, and 64 senders then recur every 192 s, above the ~170 s reconcile
maximum. That gives 21,880 campaign offers and a 22,240-write ceiling with
rehearsal. The degrade phase offers at 4/minute from 48 h (880 offers, last at
+13,185 s) and again from 52.5 h (360 offers), leaving D5 and its lead quiet:

| Step | Action | Target | Fault start → restore → window end (s after 48 h) | Offers | Expect |
| --- | --- | --- | --- | --- | --- |
| D1 | `stop_restart` | n1 | 0 → 1800 → 3600 | continue | progress |
| D2 | `kill_restart` | n2 | 3600 → 4200 → 6000 | continue | progress |
| D3 | `isolate` | n4 | 6000 → 7800 → 9600 | continue | progress |
| D4 | `netem` 20 % loss, 250 ms | n5 | 9600 → 11400 → 13200 | continue | progress |
| D5 | `stop_restart_pair` | n1, n2 | 13500 → 14100 → 15900 | none | safe_halt |

15,900–21,600 s is an in-phase soak, followed by the 54–72 h post-fault soak.
The producer `n3` is never faulted. `node_commit` and `genesis` are per-run
pins set in the staged copy, as are any netem adjustments.

### Rehearsal-only live qualification

Before committing to a new 72-hour campaign, use a **fresh** isolated v2 plan
and deployment profile with `"execution_mode": "rehearsal_only"` in both.
Set the plan's `setup_deadline_hours` to **1**. Keep the 72-hour phase blueprint
for validation; the planner returns **zero campaign events** in this mode and
budgets only the rehearsal's writes (540 with the default cadence).
Omitting `execution_mode` preserves the existing full-campaign behavior.
Unknown modes, a mode mismatch between documents, legacy rehearsal-only plans,
and the wrong setup duration are rejected.

Set the deployment profile's absolute `end` to **1.5–2 hours after `setup_start`**.
This allows at most one hour for admission/setup and a 30-minute failure drain;
controller and observer units receive that short runtime ceiling. Install an
independent absolute host shutdown deadline at the same infrastructure cutoff;
systemd runtime ceilings alone reset on a service restart and do not stop EC2
billing. Complete provisioning, prefunding, output maturity, signer installation,
RPC/observer access and artifact pinning **before** this short qualification
window. Stage into new run-specific paths/accounts, never an old journal.

The controller waits for each observer's first sample during setup. If the
restricted export reports that `latest.json` is missing (exit 75) and the host
has no recorded baseline, it retries twice at ten-second intervals. Each read
has a ten-second timeout. Hosts are polled in parallel and the first successful
fleet check still requires fresh samples from all five. Other unexpected
non-zero exits or SSH timeouts retry once after a one-second backoff within the
tick, and once a host has a recorded baseline and a fresh (`<= 60 s`) sample,
`monitor()` tolerates at most one missed tick on at most one non-faulted host
while at least four of five validators are observed, holding on two consecutive
failed ticks (`MAX_CONSECUTIVE_OBSERVER_FAILURES = 2`) or any malformed
zero-exit payload (#1946; see "Observation and stop behavior" above). Hosts
named by an active degrade step keep their single-shot expected-down handling.
The `observer_export_failed` journal event records `host`, `attempt`,
`consecutive_failures`, `returncode`, the sanitized 512-byte `stderr_tail`,
`retry`, `phase` and `at`, and `Gate` reasons include the return code and
bounded `stderr` tail.

All ordinary rehearsal gates remain: measured submission cadence and receipts,
exact full-scan accounting, post-rehearsal input/decoy inventory, fresh fee
observations from all five nodes, and the final health/admission gate. A pass
ends with `status: rehearsal_complete` and `qualification_status: passed`.
It creates no `start`, `end`, or `activated.json` and makes no campaign offers.
The controller exits cleanly; restarting it remains terminal. Reported campaign
`workload_delivery` is `not_requested`, and fee/72-hour `coverage_status` remains
`incomplete`. A failure remains held/incomplete and cannot become a qualification
pass merely because its payments later reconcile.

Promotion is a separate fresh full-campaign launch with its own fixed deadlines,
opening inventory and required rehearsal. Changing either document in a persisted
qualification journal fails its immutable digest check. A qualification pass is
initial generator evidence, not proof of sustained 72-hour capacity or production
congestion/priority coverage.

### Staging while prefunding is in progress

A protocol-10 rehearsal on November 11 finished funding 64 wallets before its deadline. The operator laptop restarted before staging, and the rehearsal window expired. An isolated prefunded rehearsal or campaign can reference the controller's prefund manifest before funding completes. The protocol-10 x2 campaign profile also needs the completed Part A fee evidence described below.

Use `prefund_handoff` in place of `opening_balances` in the staging profile. `local_manifest` names the operator's copy of the exact manifest bytes installed on the controller. Its internal paths refer to the controller. `remote_manifest` names that installed file. For example,

```json
"prefund_handoff": {
  "local_manifest": "/operator/fleet/rehearsal_only-prefund-manifest.json",
  "remote_manifest": "/var/lib/botho-prefund-example/manifest.json"
}
```

1. Stage the profile using the normal `deploy.py stage` command. Each of the six entries in `staging-manifest.json` names its service and timer. Staging installs both inactive.
2. Complete the observer SSH configuration. On each host, enable and start its named timer with `systemctl enable --now <timer>`. Each timer checks once at arming and again at the frozen UTC setup time. Services skip an early first check. If setup time has passed on first installation, the arming check starts the service immediately. Verify the six timers or their already-started services, then start the prefunder before its deadline. The operator laptop can disconnect once the prefunder is running and the timers or services are active.
3. At setup time the five observers start sampling. The controller waits for `funding-health.json` and `opening_balances.json` from the pinned prefunder. It checks the exact plan, wallet order, grant counts, per-wallet principal, accounting and completion time. It then publishes `launch.json` once. The controller performs its normal independent ledger scan, checks inventory and waits for the observers before admission.
4. A skipped controller start leaves a timestamped `prefund-handoff-held-*.json` in its state directory. A late initial start honors the original setup deadline. A restart checks the same launch and funding records. Retain the prefunder's state through the end of the run.

For the campaign, setup opens one hour after fleet creation. The five observers
can already be sampling while the controller waits for the final funding files.
If a wallet has enough unspent outputs but still needs mature inputs or more
eligible decoys, the controller rechecks it when the common chain height changes. The first
rehearsal offer waits for all wallets to pass the normal maturity and decoy
checks. The setup deadline and infrastructure end remain fixed. The controller
starts the 72-hour clock only after its own rehearsal passes with enough time
for the full campaign and drain.

### Check receiving-node timing after a rehearsal

Use the installed plan and a stopped, checkpointed copy of the controller
journal to bound the time each payment could have reached its ingress node.

```sh
python3 scripts/stress/rehearsal_arrivals.py payment-journal.sqlite rehearsal-plan.json
```

For each payment the request reservation precedes network transmission, and
the controller records acknowledgment after the ingress returns the signed
transaction hash. Both timestamps use the controller's wall clock. Their
interval bounds arrival assuming that clock advances normally during the
rehearsal. The audit checks the plan pin, the successful RPC, the original
offer clock and the five validator receipts. A rolling window is
`indeterminate` when the possible span crosses a tolerance boundary.
Use `--details` for each payment's bounds and the original marker verdict
for each window. The controller's recorded grade continues to use its durable
submission markers.

For each prepared rehearsal payment, the journal records when the controller
requested its wallet scan. When a preceding admission wait was observed,
`info.preparation_timing.admission_wait` also records the wall times
`requested_at`, `resumed_at` and `tick_started_at`. The requested sleep and
its measured monotonic duration are `requested_seconds` and `elapsed_seconds`.
A late wake includes time the event loop spent servicing other work. Multiple
payments admitted in one pass share its wake and tick times. Historical
journals and a process's first admission pass can lack the wait record.

### Inventory and short rehearsal prerequisites

Use the existing explicit `deploy.py stage --profile ... --output ...` path,
with the new plan file, `isolated_discovery: true`, and `opening_balances` containing
one exact integer balance per wallet. Provision **32 separate isolated wallets**
and their funds before launch. The controller scans the real chain, verifies the
pinned opening balances, includes them in exact accounting, and never invokes
the public faucet or manufactures funding outputs. All campaign packages,
including the new Python modules, are pinned by staging. Install a signer that
implements #1474's `fee_multiplier`, `baseline_fee`, and actual signed-fee
response before attempting this profile.

Every wallet needs at least sixteen mature, independently spendable canonical
outputs and a feasible four-input selection with **four spare decoys in every
ring after excluding all four real inputs**. This is initial headroom, not a
claim that a finite inventory can sustain 72 hours. Funding distribution must
also cover amounts plus the maximum signed fee; large balances alone do not
establish suitable denominations or age-band liquidity.

Before T0, the controller actually signs, submits, and reconciles 18 minutes at
30 offers/minute, followed by two minutes with no new offers and at most five
additional minutes of bounded receipt drain. All 540 offers must reconcile;
the controller then performs a full rescan, exact accounting, fresh fee reads
from all five nodes, and the inventory/headroom checks again. A failed rehearsal
records `generator_limited` and cannot activate a 72-hour clock, unless the v2
plan sets `rehearsal.generator_limited_acceptable: true` (#1576 decision 1,
#1613; schema v1 rejects the key). The opt-in accepts only cadence failures
(`submission_offer_lag`, `overall_cadence`, `rolling_cadence`,
`non_monotonic_submissions`). It requires a clean ledger: all offers
reconciled, nothing signed-unsubmitted or unsigned, and a checked artifact
directory with no orphaned or ambiguous signed artifacts. The controller
journals a `rehearsal_generator_limited_accepted` event and still runs every
post-rehearsal gate. Reports keep `status: generator_limited` and add
`accepted_as`; rehearsal-only qualification reports
`accepted_generator_limited`, never `passed`. The x-series plan opts in and caps
normal submissions at 40/min (wire budget 24 MiB) so that a backlog can drain
during its 20/min peaks (#1620). Calibration
checks the original offer timestamps and finite, ordered submission/receipt
records. Each submission must follow its offer by at most four seconds at the
default two-second cadence (in general, twice the interval, bounded to 1–5
seconds and never beyond offer grace). Every rolling approximately 60-second
submission span and the whole trial must match their nominal span within **one
second** of absolute jitter. This tolerance accommodates small RPC/scheduler
jitter; it cannot accumulate into a percentage throughput allowance. Reports
calculate achieved rate from actual first/last submission times and provide
rolling-window rates, maximum offer lag, cutoffs, and specific failure reasons.
A 2.2-second generator is measured at 27.27/minute and rejected even if every
receipt eventually arrives. Catch-up batches, changed offer times, non-finite
or future timestamps, and submissions beyond the immutable cutoff also fail.
Receipt drain time never enters the achieved generation-rate denominator.
Signed artifacts
and reservations remain preserved. Setup still has an absolute eight-hour limit,
and the 72-hour run plus final drain must fit the original infrastructure cutoff.

This synchronous, subprocess-based scanner/signer has **not been qualified at
30/minute on the dedicated hosts**. RPC quotas include all observation, scan,
receipt, and submission calls, using at most half each endpoint's advertised
quota. The old default of 50 calls/minute can therefore be the rehearsal's
limiting factor. A rehearsal failure is useful evidence about the generator,
inventory, or configured quotas; it is not evidence of network saturation.

For an isolated qualification deployment, each node can explicitly provision a
larger ordinary RPC quota in its `config.toml`:

```toml
[rpc]
requests_per_minute = 600
```

The default remains 100. Values must be integers in `1..=10000`; invalid values
fail configuration loading. This sets the actual default per-API-key bucket
quota, including the shared anonymous bucket, and the HTTP handler advertises
that same enforced value in `X-RateLimit-Limit`. It does not enable dev RPC or
change authentication. The existing explicit testnet dev-RPC override still
takes precedence when enabled; leave it disabled for qualification. Restart the
node to apply configuration and verify its response headers before rehearsal.
With 600 advertised, the controller still uses at most 300 calls/minute per
endpoint, subject to its own pinned profile limit. Increasing this quota does
not establish transaction throughput or congestion coverage.

Profile ceilings are enforced in expansion, admission, durable preparation,
submission, and RPC reservation: 64 wallets/inflight, 128 queued offers,
60 ordinary offers/minute, 100,000 signed attempts, 600 RPC calls per endpoint
per minute, 256 KiB per signed artifact, and 32 MiB wire bytes/minute. Actual
profile limits can be lower. Rehearsal consumes the same immutable write and fee
budgets; the planner reserves the worst-case fee for every offer. The shipped
profile caps individual fees at 1,000,000,000 picocredits, total fees at
100,000,000,000,000, and opening principal at 200,000,000,000,000.
Increasing workload requires a separately pinned profile, sufficient isolated
infrastructure and wallet inventory, and a successful rehearsal at its peak rate.
It cannot retrofit a stopped campaign or raise an existing journal's limits.

### Prefunding an isolated fleet

A v2 plan cannot fund itself. `expand_discovery()` requires
`funding.mode == "prefunded_isolated"` and zero grants and bootstrap transfers.
The controller also pins exact `opening_balances` and needs at least
`min_mature_utxos_per_wallet` eligible outputs per wallet before it rehearses.
`scripts/stress/prefund.py` builds that inventory with main's
`botho-stress-wallet`. It uses no faucet. Run it on the **controller host**, the
only host with a private route to the fleet RPC. The operator's untracked copy
step installs it; `staging.py` does not. The copy must include `lottery.py`
next to `prefund.py`, as staging's `CODE` does for the controller.

**Fleet hostnames (#1610).** The controller host cannot resolve the fleet's
`<role>.<run>.internal` RPC names: staging binds the fleet hosts file over
`/etc/hosts` for the controller *unit* only. Run the prefunder the same way, in
a transient unit with that file bound read-only. `prefund.py check --manifest M
--hosts H` checks that `H` gives a private address for every target and prints
the `unit_properties` to pass as `systemd-run --property=…`:
`BindReadOnlyPaths=H:/etc/hosts`, `ReadWritePaths=<state_dir>`, a read-only
system and IP egress limited to localhost and the five nodes. Before any RPC,
`prefund.py run` refuses if a target name does not resolve. With `--hosts H`, it
also refuses if a name resolves to an address other than the one in `H`.

The order for an x run is:

1. **Prefund.** Generate the campaign wallets with the signer's `generate`.
   Then run `prefund.py check --manifest M` (local checks only), followed by
   `prefund.py run --manifest M`.
2. **Stage.** Copy `opening_balances.json` into the deployment profile's
   `opening_balances`, then stage with `deploy.py stage`. Staging pins the
   balances into `launch.json`.
3. **Activate.** The controller's first setup tick full-scans the fleet. It
   holds unless every wallet's unspent principal balance, meaning its balance
   excluding lottery awards, equals its pinned value.

`opening_balances` is principal only (#1643). Campaign wallets do win V2 lottery
awards, during prefunding or between prefund completion and the first setup
tick. Those awards are not principal and do not count against
`max_principal_picocredits`. The first setup tick counts every award it finds
as opening lottery income (`opening_lottery`), so the accounting stays exact.

The manifest is an owner-only JSON file with exactly these keys:

- `schema_version` (1);
- `plan_file` and `plan_sha256`, pinning an x-series v2 plan;
- `targets`, `tls_ca_file` and `tls_ca_sha256`, with the same shape as the
  staging profile;
- `signer` and `signer_sha256`;
- `producer_role`, the logical role of `n3`, the sole producer;
- `funding_wallet` `{address, key}`, the producer's `[wallet]` mnemonic. It is
  not one of the campaign wallets;
- `wallets`, the `wallets.count` fresh campaign `{address, key}` entries;
- `grants_per_wallet` and `grant_picocredits`;
- `state_dir`, `deadline` and `infrastructure_end`. `infrastructure_end` must
  be the same value as the deployment profile's `end`, which staging writes into
  `launch.json` as `infrastructure_end`. The prefunder cannot read the profile
  and does not cross-check it, so the deadline rule below is only as good as
  this value.

Every key file must be owner-only. The prefunder refuses a manifest if:

- `grants_per_wallet` is below `min_mature_utxos_per_wallet`. There are no
  bootstrap splits, so each grant output becomes exactly one future input;
- `grant_picocredits` is below the largest transfer plus
  `max_single_signed_fee_picocredits`;
- `count × grants_per_wallet × grant_picocredits` exceeds
  `max_principal_picocredits`;
- the worst-case fees (`ceil(count × grants_per_wallet / 15)` batches times the
  batch fee cap) exceed `max_signed_fee_picocredits`. The batch fee cap is the
  plan's `prefund.max_batch_fee_picocredits` when the plan pins a `prefund`
  block, otherwise `max_single_signed_fee_picocredits`;
- the plan pins a `prefund` block (#2023) and `grants_per_wallet` or
  `grant_picocredits` differs from it.

For x1, 32 grants of 10^11 per wallet gave a principal of 1.024×10^14, and
until #2023 the x-series manifest used 32 grants of 5×10^10. Since protocol
10.0.0 the x-series plan pins its shape instead (`"prefund"` in
`x-series-plan.json`, checked offline, see "Payment shape under protocol 10.0.0"
below): **40 grants of 2×10^10 per wallet**, 2560 grants in 171 batches, a
principal of 5.12×10^13, and a batch fee cap of 10^11 (1.71×10^13 of
worst-case batch fees; the funding wallet needs 6.83×10^13, two coinbases).

**Deadline rule.** No grant is prepared or submitted at or after `deadline`.
The prefunder refuses any `deadline` later than:

```text
infrastructure_end − 72 h − 1800 s − rehearsal.duration_seconds
                   − rehearsal.drain_seconds − 3600 s
```

This leaves an hour for output maturity and staging, plus the rehearsal, before
the 72-hour campaign must start (`discovery.py`). Plans with
`execution_mode: rehearsal_only` drop the 72-hour term.

**Opening snapshot.** Before the first grant, the prefunder checks:

- all five nodes are synced, report `gitCommit == node_commit` and the plan
  genesis;
- `mintingActive` is true only on the producer;
- no campaign wallet has any on-chain output. With fresh wallets on a fresh
  chain, this detects reuse directly;
- the funding wallet's verified spendable balance covers the principal plus
  worst-case fees.

On a fresh chain the producer's coinbase outputs are not mature yet: a
prefunder started at height 0 used to hold at once with "funding wallet balance
cannot cover principal". Nothing is at stake before the opening (#1610), so it
now **waits** instead. It rescans every 60 s (`FUNDING_WAIT_SECONDS`), journals
`prefund_funding_wait` with `height`, `spendable` and `needed`, and prints the
same line to the unit's log. It holds with that message only when the
write `deadline` arrives with the balance still short. The node and wallet checks
above still hold at once.

The snapshot is saved once, to `opening.json`.

**Grant batches (#1937).** Grant *N* goes to wallet `N % count`. Grants are
signed in batches of up to 15 (`GRANTS_PER_BATCH`): one transaction pays the
next 15 grants, in grant order, as outputs `0..14`, with change as output 15.
That is consensus `MAX_OUTPUTS` (16). Batch *B* is the main signer's
prefund-only `prepare_grants` request, checked with `inspect_grants`. Campaign
transfers keep the one-recipient `prepare` and `inspect`, unchanged; `inspect`
still refuses more than two outputs. The batch fee follows the same rule as a
campaign transfer at multiplier 1, for 16 outputs, and must not exceed the
batch fee cap: the plan's `prefund.max_batch_fee_picocredits` when the plan
pins a `prefund` block (10^11 for the x-series, #2023), otherwise
`max_single_signed_fee_picocredits`. Since protocol 10.0.0 the node quote
(below) prices a batch at about 1.06×10^9 at one hop from a fresh coinbase and
up to about 3.5×10^10 against the prefunder's worst ring; see "Payment shape
under protocol 10.0.0". A 16-output batch is 22 to 24 KB with one or two
inputs.

**Node fee quote (#2001).** The local estimate above does not include the
10.0.0 class-exit charge (#1685) or input import floor (#1687), which depend on
node-side cluster wealth and the draft's ring. Every grant batch and campaign
transfer is therefore signed, quoted with RPC `estimateFee` (`tx_hex`), and,
if the signed fee is below the quote's `settleFee`, moved to `underpaid/`
(never submitted) and re-signed with the signer's `min_fee` at `resignFee`
(`fee_quote.sign_priced`, at most 8 passes). The record keeps
`fee_floor_quote` and `underpaid_drafts`. A quoted fee above the cap holds the
run: `max_single_signed_fee_picocredits` for a campaign transfer, the batch fee
cap above for a grant batch. Large inputs that change
class can owe a few tenths of a percent of the value moved, so the operator
must size `max_single_signed_fee_picocredits` (ceiling 1 BTH) and the fee
budget for the plan.

In the campaign controller the discarded draft goes to `artifacts/expired/`
and is counted in `expired_unsubmitted`, together with #1635 quarantines. The
`artifact_quarantined` event's `reason` tells them apart: `underpaid_draft`
(a draft below the node's quote), `signing_timeout` (signing ran past
`MAX_SIGNING_SECONDS`), `unprepared_retry` and `unprepared_restart` (a
leftover never-prepared artifact found before re-signing or at restart). The
whole pricing loop shares the 120 s signing allowance: a pass can cost a 90 s
signer run plus a 10 s quote, so 8 passes are not guaranteed to fit, and the
loop stops before a re-sign that would start past the commit deadline. The
intent is then skipped, never held.

**Node fee quote (#2001).** The local estimate above does not include the
10.0.0 class-exit charge (#1685) or input import floor (#1687), which depend on
node-side cluster wealth and the draft's ring. Every grant batch and campaign
transfer is therefore signed, quoted with RPC `estimateFee` (`tx_hex`), and,
if the signed fee is below the quote's `settleFee`, moved to `underpaid/`
(never submitted) and re-signed with the signer's `min_fee` at `resignFee`
(`fee_quote.sign_priced`, at most 8 passes). The record keeps
`fee_floor_quote` and `underpaid_drafts`. A quoted fee above
`max_single_signed_fee_picocredits` holds the run. Large inputs that change
class can owe a few tenths of a percent of the value moved, so the operator
must size `max_single_signed_fee_picocredits` (ceiling 1 BTH) and the fee
budget for the plan.

In the campaign controller the discarded draft goes to `artifacts/expired/`
and is counted in `expired_unsubmitted`, together with #1635 quarantines. The
`artifact_quarantined` event's `reason` tells them apart: `underpaid_draft`
(a draft below the node's quote), `signing_timeout` (signing ran past
`MAX_SIGNING_SECONDS`), `unprepared_retry` and `unprepared_restart` (a
leftover never-prepared artifact found before re-signing or at restart). The
whole pricing loop shares the 120 s signing allowance: a pass can cost a 90 s
signer run plus a 10 s quote, so 8 passes are not guaranteed to fit, and the
loop stops before a re-sign that would start past the commit deadline. The
intent is then skipped, never held.

Why batches: since #1809 an input is spendable only when the thinnest
random-offset window of its age band holds 19 decoys. A fresh chain has about
one decoy-eligible output per block, so the first funding input is spendable
around height 220, and then about one more per block. One grant per input
needed 2048 inputs, about a day; 137 batches fit the window. A batch's 16
outputs are decoys for each other, so the grant outputs and the change sit in
dense blocks. The change is spendable again about 20 blocks later.

**Funding order (#2023 review).** Each batch uses `selection.choose()` over
the funding wallet for the batch principal plus the batch fee cap, in the
prefunder's own order (`Prefunder.funding_rank`, never the payments'
smallest-cover): mature coinbases first, then the change of earlier batches,
shallowest first, largest value first within each. A coinbase is depth 0, a
batch is one deeper than its deepest input, and its change keeps the batch's
depth; change at `MAX_FUNDING_DEPTH` (2) and lottery awards are never funding
inputs. Smallest-cover would spend a batch's change (about 4.97×10^13) before a
fresh 50 BTH coinbase and chain one coinbase cluster through batch after batch.
Cluster wealth only accumulates, so that cluster would reach 262 to 393 BTH,
and the value-weighted ring floor would price a fresh coinbase's batch against
it: past the 10^11 cap at about 450 BTH, before the rehearsal could see it.
With this order each funding cluster holds at most
50 × (1 + 0.95 + 0.95²) = 142.6 BTH, the ring bound the offline gate prices.
At the #1937 pace of one batch per block a coinbase is always eligible, so no
batch spends change at all.

**Batches and the never-resubmit rule.** The inputs of every unconfirmed batch
are passed as `reserved`. For each batch, the prefunder:

1. inspects the signed artifact;
2. creates `grants/batch-NNNN.json` exclusively, listing the grants it covers
   (`index`, `recipient`, `amount`, `output_index`);
3. creates the exclusive `grants/batch-NNNN.submit` marker;
4. calls `tx_submit` exactly once, on the producer.

On restart, the prefunder checks each marker's transaction hash and timestamp
before opening the journal, including after funding has completed. Only a
batch still in `prepared` state can lack a marker. If a check fails, compare
the batch and its marker with the retained backup before resuming.

A batch with a marker is **never prepared or submitted again**. An uncertain
reply marks the batch `unknown` and holds the run. A batch left unconfirmed for
15 minutes after its submission also holds. Pacing follows the plan's
`max_inflight` and `max_normal_submissions_per_minute`, counted in
transactions. Nothing new is signed while any batch is uncertain or unsent.
For plans with a pinned `prefund` shape, all five validators must confirm one
funding batch before the prefunder prices the next. An earlier batch can change
the cluster wealth used to calculate the next batch's fee floor.

The producer's request budget (the same per-endpoint count and `Retry-After`
backoff that `Rpc` enforces) is checked before signing, with room for
`fee_getRate`, `estimateFee` and `tx_submit`. The prefunder checks again before
each re-sign. If the quote itself is rate-limited, the signed draft goes to
`unquoted/` for audit and the next tick can price a new draft.
The budget is checked again just before the marker is
written. If that second check defers the grant, its record stays `prepared` with
no marker. Nothing was sent, so every later tick retries it, as
`Controller.admission_tick()` does: once all five nodes report its hash
`unknown`, it is submitted once. A deferred, unsent grant is not subject to the
15-minute hold. Only the write deadline bounds it.

The prefunder confirms a signed grant batch when all three checks pass.

- Each validator names the signed transaction hash and agrees on the inclusion
  height, signed fee, output count and total output value.
- Each validator locates every signed key image at that inclusion height.
- A scan finds every grant output in its recipient wallet and the change in
  the funding wallet.

The batch record retains the transaction and input-spend replies from all
five validators. On restart the prefunder checks these records. Older batches
that lack the spend replies are checked again with read-only RPC calls. A
completed run keeps its original funding-health and opening-balance files
so the staged controller can still verify their digests.

The funding wallet must account exactly:
`opening + coinbase/lottery inflow − remaining − principal − fees == 0`.
Any other transfer into the funding or campaign wallets holds the run.

**Resume.** Restarting the prefunder is safe:

- it reloads every batch record and verifies each artifact's SHA-256;
- it holds if a batch's grants are not exactly the next grants in order, as
  the batch was made;
- it holds on a per-grant `grant-NNNN` state directory from before batching;
  use a new `state_dir`;
- it holds on any orphan artifact or marker that has no record;
- it holds on a leftover `batch-NNNN.json.tmp`, which an interrupted record
  update leaves behind. The record still holds its previous state. Review the
  `.tmp` against it, then remove the `.tmp`;
- it requires `state_dir`, `grants/` and `artifacts/` to be owner-only
  directories, including directories that already exist;
- it restore-scans the chain instead of trusting persisted inventory;
- it re-queries every unconfirmed grant before offering anything new.

A record without a marker is a crash or quota deferral between signing and
submission. It is submitted once, but only if all five nodes report its hash
`unknown`; otherwise the run holds. A failure writes `held-*.json` and stops; the operator
reviews it before restarting. `STOP` in `state_dir` stops the prefunder.

**Output.** When every grant is confirmed and the accounting is exact, a final
full scan writes two files:

- `opening_balances.json`: the per-wallet unspent principal (grant) sums,
  excluding lottery awards, which is exactly the profile's `opening_balances`
  list. `funding-health.json` reports any awards separately as
  `opening_lottery_balances`;
- `funding-health.json`: grants, batches, fees, the accounting difference,
  per-wallet grant-output counts, and per-wallet `choose()` readiness evidence
  at the current height.

The prefunder then stops. Outputs that are still maturing show as
`maturing_or_generator_limited`; the controller rechecks readiness before
rehearsal.

### Payment shape under protocol 10.0.0 (#2023)

Since 10.0.0 a spend owes the class-exit charge on the whole value it moves,
change included, from block 1 (#1685), and the harness pays the node-quoted
floor (#2001). A payment that spends a whole 1 BTH grant owes about 2×10^8 to
3.4×10^9 picocredits, above the x-series `max_single_signed_fee_picocredits` of
10^9, and the plan's budget check (attempts × `max_single` ≤ 10^14) allows no
more than about 4.4×10^9. So `max_single` stays at 10^9 and each payment moves
less value:

- **Prefund** pins 40 grants of 2×10^10 per wallet (`plan["prefund"]`), so the
  largest output a campaign wallet holds is 2×10^10.
- **Selection** (`selection.cover`) spends the smallest eligible output that
  covers the amount plus `max_single`, then pads with up to two smaller outputs
  (never V2 awards, never past `max(output, 2 × need)`) so receipts and change
  do not strand the wallet's value in dust. Several inputs are used only when
  no single output covers, each then below `need` (and never a V2 award; only
  `award_input` adds one). A free-shape payment therefore moves at most
  `max(largest output held, 4 × need)`. The largest output held is not a
  grant: the pinned 2- and 4-input probes (three of each in the rehearsal and
  the campaign) leave change up to about 7.7×10^10, which a later one-input
  payment spends as its smallest covering output. The replay below finds 20
  such payments moving 7.68×10^10. So every payment shape is priced at
  8×10^10 (a four-input probe of four grants), not 4.4×10^10.
- **Prefund batches** spend a whole 50 BTH coinbase, which owes about 1.06×10^9
  to re-sign even at one wallet hop in a 50 BTH cluster: over `max_single`. The
  plan's `prefund.max_batch_fee_picocredits` (10^11) caps batches instead;
  campaign payments keep `max_single`.

`plan.py` runs `payment_shape.preflight` for any plan with a `prefund` block
(`python3 scripts/stress/payment_shape.py --plan …` prints the same report):

- **Fees.** Every planned shape (one-input payment, free shape, 2- and 4-input
  probes, prefund batch) is priced with the real fee function: the rows of
  `scripts/stress/fixtures/fee-shape-golden.json`, which
  `cargo test -p bth-cluster-tax --test stress_fee_shape` generates from
  `consensus_fee_breakdown`, the relay floor at the dynamic base's ceiling and
  `resign_fee`, and pins (CI job `fee-shape-golden`). At every fee tier
  (1/2/4×), `tier × resign_fee` times 2 must fit the cap for every cluster
  wealth from 50 BTH to 1M BTH at one wallet hop (5% tag decay). A prefund
  batch is also gated at its **ring** downgrade: a batch spending a fresh
  coinbase claims one hop from a 50 BTH cluster (47.5 BTH) while the
  ring-floor wealth sits at the largest funding-cluster wealth the prefunder
  can build (142.6 BTH, see "Funding order" above; priced at the
  150 BTH golden row). The floor takes each input's maximum effective wealth
  over members matching its pseudo amount (all members if none match), then
  their pseudo-amount-weighted mean before applying the curve. The bound on
  every member therefore bounds this mean too. Full exits to background are reported
  (`exit_fits_cap_to_wealth_bth`), not gated, as are ring rows past the bound
  (2.4×10^11 at 1k BTH: why prefund must not chain change). For the pinned
  plan the gated payment worst case is 4×10^8 (tier 4, the relay minimum times
  four, margin 2.5), every payment shape priced at 8×10^10 moved; a one-input
  payment of that size survives a full exit from a 200 BTH cluster at tier 4.
  A batch's worst hop fee is 4.24×10^10 (margin 2.36) and its ring fee
  3.51×10^10 (margin 2.85).
- **Coverage.** The rehearsal and the whole 72 h schedule (22,240 payments)
  are replayed through `selection.cover`, paying twice the gated fee bound and
  holding every output for 3600 s before it is spendable again. Every payment
  must find inputs; 32 grants per wallet is the least that does. The replay
  is a gate, not only a drain model: a spend whose gated fee (twice the tier
  times the hop row, at its own input count and value moved) exceeds
  `max_single` fails it (never clipped), and so does a spend that moves more
  than every priced shape with at least as many inputs. For the pinned plan
  the largest values moved are 7.68×10^10 (one input), 4×10^10 (two),
  2.2×10^10 (three) and 8×10^10 (four), all within the 8×10^10 priced; the
  worst replayed gated fee is 8×10^8.
- **Prefund pace.** The 171 batches at the #1937 fresh-chain pace (first
  funding input at about height 220, then one per 40 s block) must fit 75% of
  the prefund window `latest_deadline` leaves in an 80.5 h lifetime: 391
  blocks (15,640 s) against 17,775 s, a margin of about 53 blocks (2,135 s). Grant
  batches are 16-output blocks, so grants are decoys for each other: the
  eligible-input rate is the coinbase rate, unchanged from #1937, and the
  ring-20 (19 decoys plus `decoy_headroom`) window rule (#1692) is unchanged
  by 10.0.0.

**Fee tiers now multiply the exit charge.** The signer's fee is the tier
(1/2/4×) times the node's re-sign quote, and that quote is mostly exit charge
on the value moved, not congestion. x2's fee-tier evidence
(`fee_evidence`, `raw_wire_density`) therefore measures a mix of congestion
and exit pricing; `baseline_fee` is the node quote.

**Freeze the plan from the rehearsal.** Use the settling quotes from the
completed Part A on the pinned build. For each signed payment the node
quotes the same economic charge at two fee bases. `consensusFeeFloor`
includes the size charge at the fixed consensus base. `relayFeeFloor`
includes it at the current relay base. The economic charge uses the sum
of the outputs, including change. The signed inputs less the paid fee
give that value exactly.

Rank the payments by `(consensusFeeFloor + 1) / output_value` and take the
nearest-rank p99. The extra picocredit accounts for integer rounding when the
node subtracts the two charges in a class downgrade. Multiply that ratio by
the larger of the planned maximum (80 billion picocredits in x2) and the
largest input total actually observed in Part A, and round up. This includes
any additional value from a lottery award.

Add the largest size charge for the planned input counts, at two outputs,
zero memos, maximum cluster factor and maximum congestion base. The
Rust-generated fee table prices this at 7,416,000 picocredits for x2. The
observed ratio already includes the small fixed-base size charge. This
allows for the target size and peak congestion independently of the
congestion at the time of measurement. Apply the wallet's
`resign_fee` to the resulting raw floor, including its fixed 100,000,000
minimum. Multiply the result by the highest tier (4) and the safety margin
(2). It must fit the 1,000,000,000 payment cap. Compare the p99 absolute
batch `resignFee` directly with the separate prefund cap.

This projects the economic rates sampled in the rehearsal. A change in ring
wealth, class mix or age distribution can change those rates during the full
campaign. Every individual signed fee remains subject to its plan cap.

```sh
python3 scripts/stress/payment_shape.py --plan rehearsal_only-plan.json \
  --rehearsal-report report.json --funding-health funding-health.json
```

Use the original staged plan. The command checks each report's plan digest
and the number of observations, and exits successfully when both measured
bounds fit. A funding report alone shows the batch result. A rehearsal report
missing the raw consensus observations yields an incomplete payment measurement.
The numbers can be reconstructed from the signed rows in the original journal.

For the 72-hour candidate, add `--campaign-plan campaign-plan.json` and
`--campaign-pin pin.json`. The command compares the node and signer hashes in
the installation pin with Part A, checks its wallet, funding and payment
settings, and replays the candidate's full workload. The resulting receipt
identifies the exact candidate plan by its file digest. Each fleet supplies
its own deployment endpoints and genesis.

Campaign staging checks the SHA-256 of the funding file against the digest
the Part A controller received at launch. For an older controller report
that predates this field, supply the original controller journal snapshot
(`payment-replay/snapshot.json`) with `--rehearsal-snapshot PATH` when running
`payment_shape.py` and `assemble.py deploy-profile`. Assembly freezes its
path and digest with the fee inputs. Both forms of `deploy.py stage` then
read it from the saved profile. An explicit `--rehearsal-snapshot PATH` on
staging can select a byte-identical copy or supply the snapshot for an
older profile that only records the three fee files. The snapshot identifies the attempt,
setup time, staged plan and funding file. The campaign receipt records the
funding digest, its source and the snapshot digest when supplied. A fee
projection from legacy reports alone is labelled `plan_only`. Campaign
staging requires the matching controller record.

When assembling the protocol-10 x2 campaign deployment profile, supply the
three original Part A files. The operator's `assemble.py deploy-profile`
accepts `--part-a-fees REHEARSAL_PLAN REPORT FUNDING_HEALTH` and records
their absolute paths and SHA-256 digests, plus the candidate plan digest, in
`part_a_fee_evidence`. The local and executing forms of `deploy.py stage`
recompute the decision using the actual signer bytes and the configured
node digest before writing bundles or contacting the hosts. A successful
stage puts the exact campaign plan and the resulting `part-a-fees.json`
in the controller state directory. The receipt includes the digests of the
Part A inputs frozen in the profile and the fee decision for each cap. Both x2 deployment
modes check the plan's protocol against the protocol its controller expects
from all five validators at startup.

The report also shows the former total-quote projection for comparison.
Scaling a fixed 100,000,000 minimum from a 20-billion input to an 80-billion
input produced a 3.2-billion projection at tier 4 with margin 2. The wallet
applies that minimum once per transaction. The fixed minimum contributes
800,000,000 picocredits at that tier and margin.

The November 21 two-second rehearsal illustrates the difference. Its
payment requirement was 800,000,000 picocredits against a 1,000,000,000
cap. Scaling the entire re-sign quote would have projected 21,333,333,334.

### In-flight accounting and measured ramp ceiling

`max_inflight` counts only work that is not yet confirmed on every host:
`prepared`, `submitting`, `accepted`, and `unknown` (`Journal.inflight()`). A
payment that is `confirmed` or `recipient_verified` but not yet `reconciled` is
waiting on the batched wallet scan. It no longer occupies the cap, but it stays
pending for every other purpose: phase-boundary gates, accounting, drain, its
input reservations, and the per-sender guard. That wallet is therefore not chosen
as a sender again until its change has been scanned. Before #1551, those rows
did count against the cap. Bursts filled it between the 2.5-3 minute reconcile
batches and skipped offers (`generator_slot_expired` / `generator_queue_limit`,
or `queue budget` on the legacy plan).

The W12 fleet scheduled 810 payments per hour during campaign hours 30–42.
Each hour comprised 660 offers five seconds apart and 150 offers two seconds
apart. Its controller (`b5b76009`, `max_inflight=64`, before #1551) observed
all-five confirmations for **6,284 payments in the eight complete hours**, or
**785.5 per hour**. It observed another 482 before admission stopped at hour
38.71. Across the scheduled ramp, 160 offers missed the signing deadline and
64 signed payments remained unresolved. Neither archived validator ledger
contained any of those 64 hashes. The remaining 2,730 slots were either
still planned or never recorded.

Two later fleets used the merged in-flight and minter fixes, and offered 760
payments per hour for all 12 hours. The October 31 fleet (`a0325daa`) observed
9,105 confirmations within that window. The November 6 fleet (harness
`4606a66f`, node `8d085a3a`) observed 9,107. Both reconciled all 9,120 scheduled
payments with zero skips. For an 810/hour rerun, the two-second burst also
requires a two-second Part A rehearsal with 540 offers.

On November 21, a local two-second rehearsal reconciled all 540 payments.
The proxy received each within four seconds of its offer. Sixteen of the
510 rolling windows fell outside the 59–61 second band. Wallet scan time
showed the largest difference between the first and last payment in each
of those windows. The plan accepted the result as `accepted_generator_limited`.
A second local run funded 64 fresh wallets and recorded the funding file
hash in the controller report. Staging verified both fee shapes against
their caps for the 23,020-offer plan. All 540 payments reconciled again,
and 489 of 510 rolling windows met the timing target. The hosted 12-hour
measurement at 810 offers per hour remains open.
[Qualification evidence](mainnet-readiness.md#isolated-endurance-qualification-2026-11-19) · [Ramp measurement issue #1568](https://github.com/botho-project/botho/issues/1568)

### Degrade-step recovery verdicts and measurements

Every step in `degrade_steps` gets a recovery verdict and a set of
time-to-rejoin measurements. These are the per-step checks of #1576 and the
inputs to the ramp ceiling work in #1568. Evidence is kept in the journal under
`degrade:<step>`. The monitor (inherited by `DiscoveryController`) records a
sample on every 15 s tick from the first tick at or after `fault_start`. With no
`degrade_steps`, or with a rehearsal-only plan (`degrade_steps: []`), nothing
is read or recorded.

**Restore clock.** The fault runner and its `faults.jsonl` live on the operator
laptop, so the controller cannot read them. Every time below is therefore
measured from the **planned** `restore_at`. Milestones are absolute in the
journal and reported as seconds from `restore_at`. They are taken at 15 s
monitor resolution.

**Measurements**, per named host:

- `first_reachable_at`: the first tick at or after `restore_at` when the host
  answers `node_getStatus`.
- `synced_at_tip_at`: the first such tick with `synced` true and
  `chainHeight` at or above the live-fleet height. The live-fleet height is the
  minimum `chainHeight` over reachable hosts the step does not name. That is
  the same convention as `fleet_height()` and the rejoin gate.
- `first_ballot_at`: the first such tick where `lastExternalizedSlot` has
  advanced past its last value before `restore_at` (or, if no value was seen
  before `restore_at`, past the live-fleet height at `restore_at`), or where
  `scpBallotCounter > 0` on an `scpSlotIndex` above the live-fleet height at
  `restore_at`.
- `first_coinbase_at`: always `null` in x1. Only the producer mints, and
  decision 4 never names it.
- `catchup_blocks_per_second`: blocks the host gained from
  `first_reachable_at` to `synced_at_tip_at`, divided by that interval. It is
  `null` when either milestone is missing or they coincide.

Per step, `outage_blocks` is the change in the live-fleet height from the
first tick at or after `fault_start` to the first tick at or after
`restore_at`.

**Continuous block agreement.** On each monitor tick, reachable validators
that report the same finalized height must report the same 32-byte tip hash.
At their common minimum height, each block response must identify the
requested height and agree with the reported tip there. A scheduled target
may be temporarily unreachable. The journal records which validators supplied
the block. When a validator returns or advances, the monitor checks the
common block even if the slowest validator stays at the same height.
Unchanged, fully checked tips need no new block reads. A recognized process
restart invalidates that validator's cached check and triggers a fresh
genesis comparison. Genesis verification completes
when all five validators identify the configured block at height zero.

The monitor writes the checkpoint height, hash and responding hosts in one
journal transaction. When resuming a journal from an earlier harness, it
rechecks the checkpoint and genesis once before reusing them.

**Loop stalls.** The controller reads `botho_node_loop_iteration_seconds` and
`botho_node_loop_delayed_total` with `Rpc.metrics(host)`, which is a read-only
GET of `<rpc_url minus /rpc>/metrics`. Only the node's standalone metrics
server on `metrics_port` serves those families (the global `REGISTRY`). #1589
proxies `= /metrics` to that server. The RPC listener's own `/metrics` lacks
both families, and a response without them is a `Gate`. The read uses the same
TLS context, redirect refusal, 8 MiB bound and shared per-endpoint quota as
`Rpc.call` (method `metrics`). Samples are taken from every host at the step's
start and again over the last 45 s before `window_end` and at the verdict.
That way a host the next step stops at the same instant still has an end
sample.

- Iterations over 1 s are `Δcount(le="+Inf") − Δcount(le="1")`. The Rust
  encoder prints the 1.0 bound as `"1"`. This count is **recorded and reported
  per host, and never fails a step** (decision 7). There is no plan knob for it.
- The ≥ 5 s counter `botho_node_loop_delayed_total` is a **hard signal**. Any
  increase on any host within the step fails the verdict.
- A node restart resets both counters. When the step re-baselined the host,
  when its start sample is missing because it was already stopped, or when any
  counter went backwards, the delta counts from zero to the post-restart
  value.

**Fault observed.** For restart actions, `fault_observed` is true only if the
step accepted a re-baseline (#1586) for every target. For `isolate`, it is true
only if the target reported `scpPeerCount == 0` or `peerCount == 0` at least
once in `[fault_start, restore_at)`. For `netem` it is `unknown`. A step the
runner skipped (`skipped_late`) or failed to apply therefore records `false`
and fails as `fault not exercised`.

**Verdict.** At the first tick at or after `window_end` (after the rejoin
gate), each of the following must hold. Otherwise the run halts with
`<step>: recovery check failed: <which>`:

- One tip: every reachable host returns the same `getBlockByHeight` hash at the
  common minimum `chainHeight`. Only a host that a later, active step names may
  be absent.
- No `botho_node_loop_delayed_total` increase on any host, and a start and end
  loop sample for every host.
- `fault_observed` is not `false`.
- For `expect: "safe_halt"`: no two hosts reported different `tipHash` at the
  same height during the window. The closing common block must exceed every
  tip observed from the last pre-step sample through the first live-fleet
  sample at or after `restore_at`. D5 records that highest known height as
  `resume_height_floor`. Validators catching up to an existing block can
  agree there while production is still stalled.
  When resuming an older open journal mid-window, the controller uses the
  highest height already recorded and waits for the next advance. If the
  window already closed under the old code and its verdict is still pending,
  the journal lacks the evidence to certify recovery.
- No campaign offer in `[fault_start, window_end)` is `skipped`, `unresolved`,
  `expired`, `rejected` or `aborted`.

Some evidence only exists after `window_end`, so the verdict stays `open` until
all of it is in place:

- every offer scheduled in the frozen plan for this window has a reconciled campaign row
  with the same intent ID, slot timestamp, sender, recipient and principal.
- the step's `deferred_hosts` receipts are verified (#1587);
- the first accounting snapshot at or after `window_end` shows difference 0.
  The verdict takes one itself whenever nothing is pending and the wallet
  inventory has been established by a sync, because accounting is only exact
  then. After a controller restart the inventory is untrusted until the first
  sync, so the verdict waits rather than failing on empty balances.

A missed payment or an accounting mismatch found while the verdict is open
fails it. An unverified deferred receipt never fails here, but it also never
passes: the phase-boundary gate (#1587) halts on it. If the controller did not
see a step start within 60 s of `fault_start` (for example because it was
down), the step is recorded as `unobserved`. That is not a halt, and it is
never a pass.

**Completion and report.** `workload_complete()` requires a stored `pass`
verdict for every planned step. A controller restart that missed a verdict
therefore cannot report `complete`. Open verdicts are settled once more after
the final drain accounting. Every report, including the 6-hourly snapshots,
has a `degrade` section with one row per step: verdict (`pass`, `fail`, `open`,
`in_progress`, `not_started` or `unobserved`), failures, the evidence still
awaited, `fault_observed`, the milestones in seconds from `restore_at`,
`outage_blocks`, the catch-up rate, and per-host `over_1s` / `delayed` loop
counts. `coverage.validator_degrade` is true only when there is at least one
step and every step passed. An empty `degrade_steps` is never vacuous coverage.

**Post-run review.** Correlate stalls with block applies using the node logs.
For D4, run the offline reviewer against the archived fleet directory.

```sh
python3 scripts/stress/review_netem.py "$FLEET_DIR"
```

It checks the controller report and activation against the frozen plan digest
and matches the runner journal by target, action order and scheduled times. Exit 0
requires both a passing D4 controller verdict and the runner's successful
setup, restoration, verification and disarm sequence. The campaign keeps its
own verdict. Supply `--dev` if the runner used a different interface.

The runner records a digest of each traffic-control setup command. Older
journals retain the action names alone. At the midpoint of a sufficiently
long D4 window, the runner requests the child queue's transmitted-packet and
drop counters. The sample covers that queue through the time of the read.
Drops can include queue overflow. A missing queue or a read timeout leaves
the counters unavailable. Restoration follows the original deadline.

From the repository root, run `python3 scripts/stress/recovery_receipts.py FLEET_DIR`
on the saved fleet directory. It reads the frozen campaign and infrastructure
plans, campaign activation, inventory, operator journal and controller report. If several final
reports exist, use `--report PATH` to select the attempt.

Each step shows the controller verdict, the completeness of the operator
receipts and the elapsed time between apply and restore receipts on the
operator clock. D4 includes the command hash check and any recorded kernel
queue counters. Legacy journals retain action names and times. Measuring
packet loss or latency experienced by a peer requires network observations.
The controller's rejoin milestones retain their original clock and resolution.
Historical operator journals identify steps by role and scheduled time and
depend on the fleet archive for run identity. Exit status 0 means all scheduled
recoveries have supporting receipts and passing controller verdicts, 1 means
one or more are outstanding, and 2 means the inputs could not be validated.

### Fee evidence and honest coverage

The signer receives a 1x, 2x, or 4x multiplier **after** the production minimum
fee is applied. Reports distinguish the baseline, multiplier, actual signed and
paid fee (which can absorb dust), and raw serialized-byte density. Raw wire
fee/byte is **not** production mempool priority density: production also uses
estimated size and the cluster factor. The controller quotes the actual chosen
ingress before signing, observes `fee_getRate` on all five nodes, and journals
per-block transaction counts/hashes and bounded observation gaps. For each
controller-signed payment, the controller checks the validators' reported fee,
output count and total output value against the signed transaction. Wallet
scans verify the recipient and change. Each validator reports whether the
selected inputs have been spent.

These are separate claims:

- Signed fee tiers require reconciled matched input/output-shape cohorts.
- Dynamic activation requires observed 3-second slots, EMA fullness above 75%,
  active adjustment, and a quote above its floor.
- Quote recovery requires a later block on the **same node**, reduced fullness,
  and the baseline quote. One hot node and a different cold node cannot pass it.
- Nodes with committed pricing context return the height, block hash and effective
  slot duration in `fee_getRate.pricingContext`. These fields describe the
  commit that updated the quoted rate. The controller records them alongside
  the quote. A null context means the node has yet to process a pricing sample.
  New nodes also report `historyBlocks`, the number of consecutive committed
  blocks used in the relay's 512-block replay window. After a UTXO snapshot
  restore, the node can have just the snapshot's tip block. Until it has
  `min(height, 512)` samples, the controller counts those observations in
  `partial_history_samples` and excludes them from fee activation and recovery.
  To resume a fee campaign immediately at a busy tip, restore a consistent full
  ledger backup with the recent block bodies.
  Reports list the hosts that activated and recovered with committed context.
  Older journals retain their status-poll evidence. Recovery requires two
  observations of the same kind and the same baseline rate.

- Priority remains **not exercised** without a trace proving that competing
  transactions were available in the same proposal opportunity. Different fees
  or different confirmation latencies do not establish priority.

For a qualification validator running from its configuration file, set
`RUST_LOG=warn,botho::consensus::fee_selection=trace,botho::consensus::fee_handoff=trace`
before startup.
`Accepted local proposal transfer selection` records the checked parent, SCP
slot, mint hash and eligible transfers when the slot admits the full proposed
set and the proposer must omit a transfer. Each of up to 256 candidates carries
its hash, raw fee and selection flag. Larger candidate sets have counts only.

The producer also records the mempool ranking for a mint when the queue exceeds
its transfer capacity. For up to 256 pending transfers, each row gives the hash,
paid fee and production fee density. The selected prefix fills the available
slots, with ascending transaction hash breaking density ties. The verifier pairs
this record with the same process's admitted proposal digest, parent and mint.
It calculates the digest over the sorted 32-byte transfer hashes and checks the
selected set against each closed ledger. Conflicting rankings for the same mint
cannot identify its competitors. Larger queues provide counts only.

After the campaign closes, use its retained validator and controller archives
and an earlier canonical checkpoint to check the decisions offline.

```sh
cargo build --locked --release -p botho --example fee_selection_ledger
python3 scripts/stress/proposal_selection.py --fleet PATH_TO_FLEET_ARCHIVE \
    --reader PATH_TO_BUILT_FEE_SELECTION_LEDGER --checkpoint PATH_TO_CHECKPOINT/data.mdb
```

The fleet directory contains `campaign-start.json` and `final-evidence/`.
The verifier reads the stopped controller journal and the five validator
archives. It uses temporary ledger copies under `TMPDIR`. Supply a checkpoint
at or before the first parent being priced. The ordinary block commit path
advances its copy to each requested parent. Campaigns with no matching proposals
can be checked without a checkpoint.

For each complete trace the verifier compares the parent, mint and exact set of
selected transaction hashes and fees with the finalized block on all five
validators. Each comparison requires signed 1×, 2× and 4× transfers from one
scheduled cohort, valid at that parent, with matching wire shape, output-derived
factor and effective factor after ring and import floors. A higher tier earns
a preference observation when it makes the cutoff and the lower tier misses
it. The supplemental report requires all three pairwise comparisons and reports
any observed raw-fee inversion. It reads production fee activation and recovery
from the original journal's quotes. The JSON includes source hashes and the
block and signed transfer hashes for each witness.

Default production capacity is 100 transactions/slot. Sustaining >75% fullness
at three seconds requires roughly **25+ transactions/second**. Even this
controller's 60/minute hard ceiling is insufficient. Raising the JSON rate does
not solve it: a separately reviewed, parallel generator and enough mature
age-matched inventory, proposer-side contention/selection instrumentation, RPC
capacity, and resource headroom are required. Production integration coverage
in #1476 complements these observations but cannot establish live coverage.
Fee quotes can also rise without changing signed fees because `MIN_TX_FEE`
(100,000,000 picocredits) masks the change.

Reports separate workload delivery, discovery coverage, and node health. If all
22,680 payments finish but required production fee behavior is unexercised, the
workload delivery says complete while overall coverage and run status remain
**incomplete**, with the missing behavior explained. A healthy fleet or a larger
signed fee never silently passes unexercised fee tests. A new report derives
planned/offered/submitted/reconciled/skipped counts from the actual manifest and
journal, including separate rehearsal results; it does not use the legacy 692
constant.

The report's `campaign_payments` counts missing slots, unexpected intents, changed
payment terms or slot times, and unfinished scheduled payments. Phase changes and
the final delivery verdict check the same fields. When resuming an older journal,
the controller checks stored recovery passes against the schedule and reopens
a pass if payment evidence is missing.

Run all offline checks with:

```sh
python3 -m unittest discover -s scripts/stress -p 'test_*.py'
python3 scripts/stress/plan.py --plan scripts/stress/testnet-discovery-v2.json
```

CI runs this entire suite. It includes sparse-decoy/value starvation replay,
complete-selection exclusion, input reuse and crash-marker faults, quota and
fee-budget overruns, skipped-offer and inflight phase boundaries, seeded
reproducibility, stale/missing fee evidence, and one-picocredit accounting faults.
No live rehearsal, fee activation, or new 72-hour campaign is established by
these offline checks.

### Retaining evidence without retaining whole EC2 disks

Stopped EC2 instances still incur EBS storage charges. For disposable
qualification fleets, use `scripts/stress/cloud_retention.py` after archival.
The default mode writes a plan. With `--apply`, the tool terminates eligible
stopped instances and deletes their released disks. Provide the AWS account,
profile, region, evidence directories, backup directory and a new output
directory. Repeat `--state-root` for each fleet directory or parent directory
of fleets. Include the memory archive roots as well as the controller archives.

```sh
python3 scripts/stress/cloud_retention.py \
  --profile "$AWS_PROFILE" --region "$AWS_REGION" --account-id "$AWS_ACCOUNT_ID" \
  --state-root "$BOTHO_RUN_STATES" --state-root "$BOTHO_RUN_ARCHIVES" \
  --backup-root "$BOTHO_ARCHIVE_BACKUP" \
  --output "$BOTHO_RETENTION_RESULT" --min-age-hours 24
```

Eligible fleets carry `project=botho` and `Purpose=qualification`, or the
legacy `Project=botho-qualification` tag. All six stopped instances and their
disks must match the local run inventory and recorded final state. The newest
fleet in the region stays available for diagnosis. The default retention
window is 24 hours. Before termination the tool verifies a second copy and
rechecks cloud state, tags, disk attachments and archive identity.

The following records establish what happened to a deployed fleet.

- A completed or supervisor-held campaign has the six checksummed host
  archives and its terminal record.
- For a campaign held before T0, the tool reads the run and role markers in
  all six archives. Each controller attempt must have a terminal report with
  an empty campaign start. If staging stopped before any attempt, the fleet
  stays on hold until the operator records that decision.
- A memory run has a manifest, the analyzer result, and five collector logs
  and summaries bound by SHA-256. The detached driver also seals the contents
  of `outcome/` in `final-receipt.json`. Older flat archives use their local
  checksum index. The analyzer's original qualification result is preserved,
  including a failed or incomplete result.
- When an operator declares a deployed run lost or aborted, record who made
  the decision, the reason, what the disks contained, and which files were
  recovered. The local command below records that decision once, bound to the
  six instance IDs. Use a path relative to the run directory for each
  additional file to preserve. Available host archives and collector output
  are included automatically.

```sh
python3 scripts/stress/cloud_retention.py record-disposition \
  --root "$RUN_DIR" --state lost_after_deployment --decided-by "$OPERATOR" \
  --reason "$OBSERVED_REASON" --disk-contents "$DISK_INVENTORY" \
  --preserve "$RECOVERED_LOG"
```

The other disposition states are `aborted_after_deployment` and
`held_before_t0`. A recorded hold requires all six host archives. A later
instance launch invalidates the earlier terminal proof. Review the resulting
plan and the preserved files before applying it.

For periodic operation, run the same command with `--apply` from the operator
host, using a unique output directory each time. A lock in each state root
prevents overlapping cleanup processes. The operator must be awake and have working AWS
credentials. Archive checks or unavailable credentials stop deletion; review
`plan.json`, `execution.json`, and `result.json` in each output directory. If
execution stops partway through, inspect the recorded instances and disks;
do not assume that the entire plan completed. Do not delete local archives
when releasing AWS disks.

A fleet aborted before deployment may instead provide `retirement.json` with
remote verification of all six hosts: matching run IDs, completed bootstrap,
no node service, and no controller data. Local deployment markers must also
be absent. That proof is copied and verified before deletion, and a later EC2
launch invalidates it. This exception cannot substitute for archives once a
workload has been deployed.

### x-series tags and host bootstrap

x-series qualification fleets are provisioned from tracked renderers in
`scripts/stress/fleet_provision.py`. It is pure and makes no AWS calls; the
operator's untracked `provision.py` imports it and keeps only the `aws`
invocations and the files it persists between retries.

Run ids have the form `qYYYYMMDD-xN-<label>`, for example
`q20261101-x1-endurance`. `run_id()` and `validate_run_id()` require lowercase,
a real calendar date, a positive `N`, and at most 48 characters, and they refuse
any `-w<digits>` token so w-series names are never inherited.

Every instance and its root volume carry the same tags, set at creation through
the `RunInstances` `TagSpecifications` (`tag_specifications()`):

| Key | Value |
|---|---|
| `Name` | `botho-<run>-<role>` |
| `project` | `botho` |
| `Purpose` | `qualification` |
| `SideProject` | `botho` |
| `Run` | the run id |
| `Role` | `controller` or `n1`..`n5` |
| `ExpiresAt` | `host_end`, epoch seconds |

The security group carries `project`, `Purpose`, `SideProject` and `Run`.
`project=botho` with `Purpose=qualification` is the scheme that
`cloud_retention.py` selects; a regression test builds a fleet with
`fleet_provision.tags()` and checks that retention selects it.

- **Never emit `Project=` (capital P).** It is forbidden by policy, not denied
  by IAM. IAM tag keys match case-insensitively, so `Project` collides with
  `project`. (A 2026-10-25 botho-deploy dry-run with `Project=botho-qualification`
  succeeded, #1610.) The renderer refuses any key that equals `project`
  case-insensitively unless it is exactly `project`.
- **`SideProject=botho` is set at creation**, not added later by another
  profile. botho-deploy passed a dry-run of `ec2:RunInstances` and
  `ec2:CreateSecurityGroup` with all three tags on 2026-10-24.

`security_group_rules()` returns the only allowed ingress: tcp 22 from the
operator addresses, and tcp 22, 443 and 17110 plus udp 17110 from the group
itself. Port 17110 is the gossip port the staging renderer uses. Operator
addresses must be explicit IPv4 `/32` hosts; `0.0.0.0/0` and wider ranges are
refused. **List every egress address the operator laptop can use.** A laptop
may alternate between egress IPs (dual-WAN, a VPN, a phone hotspot, or a
carrier NAT that rotates), and the SSH rule allows only the addresses in
`operator_cidrs`. `security_group_rules()` accepts several distinct `/32`s, so
freeze all of them in the plan rather than editing the group mid-run. Check the
current egress before each session, for example with
`curl -s https://checkip.amazonaws.com`. An SSH timeout, rather than a refused
connection, usually means the laptop has moved to an address that is not in the
list.

`bootstrap()` renders the EC2 user data in a fixed order: an absolute-stop
systemd timer whose `OnCalendar` is `host_end`, then the
`host_maintenance.bootstrap()` block that masks unattended APT maintenance,
then package installs, users and SSH hardening, then the role and run markers
under `/etc/botho-qualification/`. `infrastructure_plan()` returns the plan to
freeze before any launch: `host_end = created_at + 82h` (inside the 83 h
maintenance cap), `node_end = host_end − 30 min`, and the roles with their
instance types (`m6i.2xlarge` controller, `m6i.large` producer `n3`,
`c6i.large` validators). `launch_request()` renders one role's `RunInstances`
input from that plan and refuses a plan whose `host_end` was edited.

**Rehearsal lifetime (#1610).** A rehearsal-only fleet does not need 82 hours.
`infrastructure_plan(..., execution_mode='rehearsal_only', lifetime=<seconds>)`
freezes a shorter host lifetime, from 4 h (`MIN_REHEARSAL_LIFETIME`: prefund and
staging plus the 1.5–2 h rehearsal window) up to 82 h. The plan then records
`execution_mode` and `host_lifetime`. `node_end` is still 30 min before
`host_end`, and `prefund_end` never falls after `node_end`. A campaign plan
cannot shorten its lifetime, and its frozen plan is unchanged.

**Host prerequisites rendered at bootstrap (#1610).**

- **netem (D4).** On every node, bootstrap installs `iproute2` and `iptables`.
  It then smoke-tests the exact D4 qdisc stack on `lo`: a 4-band `prio` root,
  `netem` on band 4 and a `u32` filter on port 17110. If that fails, as it can
  on the `-aws` kernel, which ships `sch_netem` in
  `linux-modules-extra-$(uname -r)`, bootstrap installs that package, runs
  `modprobe sch_netem` and probes again. A second failure is fatal, so
  `bootstrap-complete` is never written. The modules are listed in
  `/etc/modules-load.d/botho-x-faults.conf`, and
  `/etc/botho-qualification/netem-ok` records the passing probe.
- **Authorized-keys directory.** `/etc/ssh/authorized_keys` is root-owned
  `0755`. sshd opens `AuthorizedKeysFile` as the target user, so the earlier
  `0700` made the observer key unreadable ("Could not open user botho
  authorized keys … Permission denied"). The controller then held with
  `restricted observer export failed`. The files inside stay root-owned.
- **Observer account.** The sshd drop-in ends with a `Match User botho` block.
  It limits that account to `/etc/ssh/authorized_keys/%u` (never `~/.ssh`,
  because the node runs as `botho`) and turns off TCP, agent and stream-local
  forwarding, X11, TTY, tunnels, user rc and gateway ports.
  `ForceCommand` needs the export wrapper path, which staging fixes, so it is
  added after staging. `observer_sshd_install(<export_wrapper>)` renders a root
  script that writes `/etc/ssh/sshd_config.d/41-botho-observer.conf`
  atomically, replacing an earlier attempt's copy, and validates it with
  `sshd -t`. It reloads sshd only after that check passes, and restores the
  previous drop-in on failure.

**SSH host keys.** Pinning is operator-side. At first boot the operator pins
each host from the ed25519 fingerprint in the EC2 console output. **After a
stop/start that console output is gone.** The keys on disk are unchanged, but a
host that was never pinned, or whose pin was lost, has no out-of-band source.
The tracked fallback scans over the VPC from a host that is already pinned,
never over the internet. `keyscan_argv(private_ips)` is the remote argv to run
on the pinned host through the operator SSH config. `parse_keyscan(output,
private_ips)` returns exactly one ed25519 key per expected address, and refuses
missing, extra, duplicate or non-ed25519 entries. Trust then rests on the
pinned host and the private VPC path. Record which host the scan came from. The
SSH ControlPath, which must stay under macOS's 104-byte socket path limit, also
remains operator-side.
