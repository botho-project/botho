# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

While Botho is pre-1.0, the leading `0.` indicates the on-chain protocol is
still mutable. Within the `0.x` line, a `MINOR` bump (`0.X.0`) signals
consensus-breaking changes that require a coordinated network reset; `PATCH`
bumps (`0.X.Y`) are backwards-compatible.

## [0.7.0] - 2026-12-23

### Summary

Consensus-breaking release (requires a coordinated network reset). Ships
consensus **protocol `10.0.0`** — consolidating protocols `7.0.0`, `8.0.0`,
`9.0.0`, and `10.0.0` since `v0.6.0`. Crate/package version (`0.7.0`) tracks the
software release while `PROTOCOL_VERSION` (`10.0.0`) tracks wire and consensus
compatibility (#1919, #2149, #2154). `MIN_SUPPORTED_PROTOCOL_VERSION` is
`10.0.0`, so pre-`10.0.0` peers are refused at the identify handshake.

### Changed — Protocol 10.0.0 (consensus-breaking — active consensus epoch, #1683)

- **Wallets price against the node's fee floor (#2001).** Since 10.0.0 a
  spend owes the class-exit charge from block 1 (#1685) and the input import
  floor (#1687), which a wallet cannot compute locally (cluster wealth, ring).
  RPC `estimateFee` with `tx_hex` now quotes a signed draft through
  `Ledger::fee_floor_at_base`, the function `consensus_fee_floor` is, at
  `CONSENSUS_FEE_BASE` and at the node's relay congestion base, and returns
  `settleFee`/`resignFee` (`bth_cluster_tax::settle_fee`/`resign_fee`,
  floor/64 headroom). botho-wallet, the stress harness (prefund, controller,
  workload signer `min_fee`), the web wallet, claim links, the snap and the
  mobile bridge sign, quote and re-sign at `resignFee` until the fee settles
  (at most `MAX_FEE_PASSES` = 8). The tx-less `estimateFee` form is a display
  preview only. The stress signer's `MAX_FEE` and the
  `max_single_signed_fee_picocredits` ceiling rise to 1 BTH.
  The GUI wallets never sign above the fee the user approved: the pricing
  loop takes a `maxFee` (wasm-signer `buildSendTransaction`, mobile
  `price_send`), and a higher quote stops before signing with a typed
  `FeeAboveApprovedError` / `FeeAboveApproved { required_fee, approved_fee }`.
  The snap re-asks with a "Higher network fee" dialog, the web wallet and
  claim page with a browser confirm, and the mobile bridge's
  `send_transaction` (capped at `MIN_TX_FEE`) returns the error so the app can
  re-confirm and call `send_transaction_with_max_fee`. The draft quote checks
  the structural rules (`check_consensus_structure`, well-formed tags) before
  pricing. The stress controller's `artifact_quarantined` event carries a
  `reason` (`underpaid_draft`, `signing_timeout`, `unprepared_retry`,
  `unprepared_restart`), and the pricing loop stops at the signing allowance.
- **Structural transaction rules are consensus rules (#1684, #1772).** Ring
  size at least `MIN_RING_SIZE` (20), at most `MAX_OUTPUTS` (16) outputs per
  transaction, and no output below `DUST_THRESHOLD` (1,000,000 pico) were
  checked only at mempool admission, so a validator could include its own
  small-ring, dust or over-wide transaction in a block. Block application
  (`validate_ordinary_body`, new check C9, and the per-transaction
  `verify_transfer_for_block` used by the block builder and the SCP slot
  check) and SCP value validation (`validate_transfer_tx`) now reject them.
  All three call one predicate, `Transaction::check_consensus_structure`,
  which mempool admission also calls, so relay and consensus cannot drift.
  The constant values are unchanged. Coinbase (`MintingTx`) and lottery
  payouts are not `Transaction`s and are unaffected.
- **Single-block `/botho/sync/1.0.0` size bounds and bounded `SyncCodec` reads
  (#2065, #2158, #2181).** Block application, block construction, and SCP
  combining/value checks enforce `MAX_SYNC1_SINGLE_BLOCK_BYTES` (`10,485,746`
  bytes, `MAX_RESPONSE_SIZE - 1 - 13`), per-transfer `MAX_TRANSACTION_SIZE`
  (`102,400` bytes), canonical `ENCRYPTED_MEMO_SIZE` (`66` bytes), and
  `MAX_CONSENSUS_TRANSFERS_PER_BLOCK` (`99`), guaranteeing every consensus-valid
  block fits inside a 1-block `sync/1` response while `SyncCodec` replaces eager
  10 MiB buffer pre-allocation with bounded `io.take()` reads.
- **Bridge-import tag drop priced (#1687, #1740).** The drop now pays `F`
  once, read from the inputs. The retention floor does not stop it when the
  ring holds a same-amount decoy without the tag (see below). Under 7.x-9.x
  a spender could rewrite an import-tagged coin's output tags to nothing: C6
  only rejected tag *inflation*, and the ADR-0007 import floor `F` = 1.5x was read
  from the output tags, so the spend was charged at 1x (Lean
  `Botho.Tags.import_floor_invariant_refuted`). Per the operator ruling
  (options 1 + 4), three new consensus rules, enforced by block validation
  (`verify_transfer_for_block`, used by the block builder and the SCP value
  check, and `validate_ordinary_body`) and mempool admission through the same
  functions:
  1. *The import floor is read from the inputs*
     (`bth_cluster_tax::import_floor_factor_from_inputs`, via
     `ValidationReads::import_floor_factor_from_inputs` inside
     `consensus_fee_floor`). Each input's value, its pseudo-output amount, is
     priced at the largest import share among its *spend candidates* (the ring
     members whose amount equals the pseudo-output amount, which C3 and the
     balance proof bind the real member to), blended with 1x. The output-tag
     blend is kept as a further `max`. Output tags no longer lower `F`, and a
     decoy cannot dilute it.
  2. *Retained-weight floor* (`first_tag_retention_violation`, via
     `ValidationReads::verify_cluster_tag_retention`). Every output keeps at
     least 95% of each cluster's weight that every spend candidate of a ring
     carries (value-weighted over inputs, less a rounding slack of
     `inputs + 1`). 95% is the documented 0.95 decay per transfer
     (whitepaper Appendix, `docs/design/cluster-tag-decay.md`) the stock
     wallets already apply: no new constant. Required weights below
     `MIN_STORED_WEIGHT` are not checked, and an output with 16 entries, all at
     least the required weight, is excused (honest truncation). Settlements
     are exempt (they must be background and pay the capitalized charge).
  3. *`created_at_height` bound (#1740).* A transfer dated after the including
     block's height is rejected (`is_future_dated`); the block builder skips
     such transactions and relay refuses them against the next height.

  Known limits: a decoy of the coin's exact amount without the cluster lowers
  the candidates' minimum to zero, so the retained-weight floor does not bind
  (the drop then still pays `F` from the inputs); the floor limits decay per
  spend, not per unit of time. Lean: `import_floor_honoured₁₀`,
  `tag_shed_rejected₁₀`, `same_amount_decoy_drop₁₀`, DRT legs
  `cluster_tag_retention` and `import_floor_from_inputs`. The honest first
  spend of a lone 1,000-BTH import now pays 0.492% instead of 0.442%, because
  `F` is read from the undecayed input. Wallets: the web/snap/mobile signer
  (`bth-wasm-signer`) wrote empty output tags and would now be rejected
  spending any tagged coin; it now inherits its inputs' tags decayed 5% like
  the node and CLI wallets. `chain_getOutputs` gains an additive
  `clusterTagsDec` field (cluster ids as decimal strings) because JavaScript
  numbers round u64 cluster ids.
- **The ring floor cannot be diluted by decoys (#1686, #2016, #2017, #2032,
  #2033, #2170, #2176, ADR 0015).** The #925 downgrade charge floors the
  spender's declared factor at a factor read from the ring. Through 9.x that
  floor was `ring_centroid_implied_factor`, the value-weighted mean wealth over
  every member of every ring pooled, so high-value background decoys diluted
  it: a coin from a 10M-BTH cluster in a ring of 20 was floored at 4162, 1441
  or 1000 (1x) instead of 5745, and a 1 BTH coin among 100k-BTH decoys paid
  nothing. Per the operator ruling of 2026-11-10, the floor is now, **per
  input, the max wealth over the members whose amount equals the input's
  `pseudo_output_amount`** (the spend candidates, selected by
  `bth_cluster_tax::amount_matched`, the same code the #1687 rules use),
  **value-weighted across inputs by pseudo-output amount**, then the curve,
  as the claimed side. One pure kernel,
  `bth_cluster_tax::amount_matched_ring_floor_factor`
  (`cluster-tax/src/ring_floor.rs`), is called by `consensus_fee_floor`
  (block application, the SCP value check and the block builder) and mempool
  admission through `Ledger::ring_floored_factor_for_tx`, by the sims through
  `resolve_fee_floor_at`, and is exported for wallet fee estimation (#2001;
  `fee_floor_inputs::ring_floor_factor` takes tags). Full-`Nat` dilution
  resistance and multi-input honest non-overcharge are machine-checked in Lean
  (`Botho.Demurrage.RingFloor`, #2017, #2032, #2033, #2176) and re-verified
  across Protocol 10 research sweeps (#2016, #2170). The adversarial-dilution
  sweep re-run against the production kernel collects 100% of the undiluted
  charge in every cell with 0% honest false positives (54.3% under the old
  rule at 5% wealthy outputs). An input with pseudo-output amount 0 now
  contributes nothing to the floor. Store tests
  `consensus_fee_floor_factor_floor_resists_value_dilution`,
  `..._ring_floor_resists_same_amount_decoys`,
  `..._multi_input_blend_has_no_honest_overcharge`. Not used by the node any
  more: `ring_centroid_implied_factor` (kept for sims and its Lean model) and
  `Ledger::ring_centroid_floored_factor` (replaced by `ring_floored_factor`,
  which takes per-input rings). ADR 0015 records the CT-era successor (max
  over the ring per input plus a wallet filter that drops wealthier decoys)
  and its two open questions. **Economic consequence:** the floor is now the
  spent coin's own undecayed class, so any spend that lowers a wealthy coin's
  class pays the capitalized downgrade from it, including the stock wallet's
  5% per-hop tag decay. Under the old mean, distinct-amount background decoys
  masked that decay. Bridge-import sweep (`bridge-import-calibration.md` §0):
  shedding a 5.448x flood import to 1x now costs about 8.9% of value however
  it is done (one same-amount-decoy drop, 3 max-shed hops, or 135 stock
  self-spends; max-shed was 0.154%), and honest domestic circulation of that
  coin pays about 2.3% over 10 spends (was 0.19%). `K` and `F` are unchanged.
- **`MIN_TX_FEE` stays relay policy (ADR 0014).** The consensus fee rule
  remains the size-based `consensus_fee_floor`; `MIN_TX_FEE` (1e8 pico) is
  still checked only at mempool admission. See
  `docs/decisions/0014-min-tx-fee-relay-policy.md`.
- **Exit pricing has no epoch-0 holiday (#1685).** The #925 class-downgrade
  charge, the #831 settlement charge and the ADR-0007 bridge-import toll (all
  the capitalized reset over `SETTLEMENT_HORIZON_BLOCKS`) read the in-class
  rate `demurrage_rate_bps`, which is 0 below block 6,307,200. So for the
  whole first halving epoch (about 315M BTH) any wealthy coin could drop to
  background, settle or shed an import tag for the base fee alone. Per the
  operator ruling of 2026-11-09 (option 2), they now read a new accessor,
  `MonetaryPolicy::exit_pricing_rate_bps`: the same ratified 200 bps, active
  from block 1. Ordinary in-class demurrage keeps its epoch-0 rate of 0 and
  `demurrage_rate_bps` is unchanged; no constant value changes. Block
  validation (`consensus_fee_floor`), mempool admission (`relay_demurrage`)
  and the sims' `consensus_fee_model` all call one new kernel,
  `spend_demurrage_charge_with_exit_rate` (accrued at the in-class rate,
  capitalized at the exit rate), so relay and blocks cannot diverge. From
  epoch 1 on the floor is unchanged. Consequences: in epoch 0, any spend
  whose declared output class is below its ring/import floor (wallet tag
  decay, background outputs, settlements) now pays the capitalized charge,
  so the faucet (`faucet_request`) and the testnet-only
  `dev_settleToBackground` RPC now price their transactions at the consensus
  floor plus headroom (the `botho send` loop) instead of a fixed
  `MIN_TX_FEE`. Re-run sweeps and
  goldens: `settlement-horizon-sweep` launch start, `wash-trading --height
  1`, and the epoch-0 notes in `bridge-import-calibration.md` and
  `consensus-fee-model-sim-verdicts.md`.

### Changed — Protocol 9.0.0 (consensus-breaking — folded into `v0.7.0`)

- **Exact fee-floor weighted means (#1876).** The consensus fee floor takes
  three value-weighted means of cumulative cluster wealth: the ring-centroid
  floor (`ring_centroid_implied_factor`), each ring member's tag-weighted
  wealth (`ring_centroid_floored_factor`), and the output-tag claimed wealth
  (`effective_cluster_wealth_from_outputs`). In 8.x each one saturated its
  numerator at `u128::MAX` and then divided by the unsaturated total value,
  which lowered the result for whale-scale rings rather than pinning it to the
  maximum. For example, a 10M BTH coin in a cluster with 1B BTH cumulative
  wealth got a floor of 5919 instead of 6000 and paid 16,200 BTH too little on
  the #925 downgrade charge. All three now compute the exact rational floor
  over a 256-bit numerator (`bth_cluster_tax::wide`). The centroid is scale
  invariant, and every input the 8.x arithmetic did not overflow gives the same
  result. A result above `u128::MAX` is clamped at the end, which is
  conservative because it maps to the 6000 maximum factor. That case can
  only arise from malformed tag weights, which Rule 1 rejects. No storage
  format change. Mempool admission had its own copy of the claimed-wealth
  computation with the same saturation, so relay would have admitted whale
  transactions below the consensus floor. It now calls the ledger's exact
  function, so relay and consensus compute the same claimed wealth and
  relay stays at least as strict as consensus. (Note: in Protocol 10.0.0,
  `amount_matched_ring_floor_factor` supersedes `ring_centroid_implied_factor`
  on the consensus ring-floor path; see #1686 above.)
- **Demurrage is computed exactly (#1875).** `demurrage_charge` now takes one
  floor of the full rational charge,
  `value × rate × (factor − 1000) × elapsed / (10_000 × 5_000 × blocks_per_year)`,
  clamped to `u64::MAX`. The 8.x kernel first floored the elapsed time to
  `1e6` units of a year. At the 5 s year that zeroed every hold of 1 to 6
  blocks, for any value, and charged every 7 to 12 block hold the same
  amount. A wallet that kept its ring members young could churn every six
  blocks and pay no demurrage. Splitting a hold into n same-class spends now
  pays the unsplit charge less fewer than n pico. Honest charges rise only by
  the 8.x under-charge (for example, 1M BTH at 6x for 12 blocks: 0.038 BTH,
  was 0.02 BTH). The operator chose this fix after the simulation study in
  PR #1908. Rates, `SETTLEMENT_HORIZON_BLOCKS` and the emission schedule are
  unchanged. Downgrade (#925) and settlement (#831) charges call the same
  kernel and are exact too.

### Changed — Protocol 8.0.0 (consensus-breaking — folded into `v0.7.0`)

- **Output cluster tags are bounded (#1857).** Until now, consensus did not
  bound a transfer output's cluster tags. One spend could credit any other
  holder's cluster with an unlimited amount of wealth, which raised that
  cluster's fee and demurrage factor. Two rules now apply:
  - Rule 1: every output's tag vector must satisfy
    `ClusterTagVector::is_valid` (at most 16 sorted, unique entries totalling
    at most 100%). Block validation, SCP intrinsic validity and mempool
    admission all enforce it.
  - Rule 2: an output may name a cluster that no ring member carries only if
    it is the bridge-import cluster of the including block's epoch. Block
    validation enforces it, and mempool admission checks it at `tip + 1`.
    Admission also refuses an import-tagged tx whose inclusion window
    crosses an epoch.
  Honest wallets (`merge_weighted` inheritance), the web signer (which wrote
  empty tags in 8.0.0 and inherits 5%-decayed tags as of 10.0.0, #1687),
  the bridge release (`single(import cluster)` plus empty change), coinbase,
  lottery and settlement outputs satisfy both rules. No storage format change.
- **Block timestamps use median time past (#1848).** A block or minting tx
  extending height `h` is valid only if `timestamp > MTP(h)`. `MTP(h)` is the
  median of the last 11 non-genesis header timestamps, zero-padded on a short
  chain. This rule replaces the 7.x `timestamp >= parent` rule. Under the old
  rule, one tip forward-dated up to the future bound rejected every honest
  `now` stamp, so the forward-dater became the only valid minter (found by the
  Lean model, #1856). `ChainState` carries the 11-timestamp window. It is
  written in the block write txn and carried and verified by V2 snapshots.
  A ledger store past genesis without the window is refused at open, and
  pre-8.0.0 V2 snapshot files are refused as an unsupported schema.
- **Future bound 2 h → 60 s (#1848).** `MAX_FUTURE_TIMESTAMP_SECS` is now 60 in
  both the SCP/gossip path and block apply. Validator and minter clocks must
  be within about 60 s of real time.
- **Difficulty floors the observed gap (#1848).** The controller is fed
  `max(ts - parent, 3 s)` (`MIN_OBSERVED_BLOCK_TIME_SECS`, equal to the slot
  floor). Zero and backward gaps, which MTP now admits, cost one bounded 0.6x
  step. `compute_time_adjusted_difficulty` itself is unchanged.
- **Honest minters stamp `max(now, MTP + 1)` (#1848).** The minter's work
  carries `min_timestamp`, so an honest minting tx is never invalid on its
  timestamp alone. This holds even when a forward-dated majority of the window
  holds the median ahead of the clock.

### Added

- **Consensus-breaking (protocol 7.0.0 reset):** LotteryV2 payouts are active on
  the production ledger from genesis (#1640, #1668), on the new
  `botho.ledger.2` schema with derivation-context storage (#1639, #1652) and
  versioned V2 snapshots (#1646, #1664; inactive payout context codec versioning
  #1427). The draw and the #573 candidate window are seeded from the parent
  block's RandomX PoW output, not its header hash (#1676, #1679). Header checks
  run before the V2 draw, and add_block enforces the ML-KEM ciphertext shape
  (#1670, #1677, #1680). This builds on the LotteryV2 primitives, storage and
  atomic ledger transitions from #1302, #1351, #1353, #1357 and #1365.
- Every wallet discovers and spends V2 lottery payouts: the native node wallet
  (#1644, #1661), `botho balance`/`send` via view-key scan (#1662, #1665), the
  WASM, web and mobile clients (#1645, #1658), the bridge reserve (#1657,
  #1666) and the stress harness (#1642, #1643, #1659, #1660). Detached native
  payout recovery and spending are authenticated (#1499, #1672), all consumers
  share one set of CLSAG payout helpers (#1667, #1671, #1673), and
  `chain_getOutputs` exposes V2 payout context and real cluster tags (#1641,
  #1655).
- **Machine-checked formal assurance suite (Lean 4 + Aeneas + DRT, 269 active
  claims):** Proved full-`Nat` amount-matched ring-floor dilution resistance and
  multi-input honest non-overcharge (#2017, #2032, #2033, #2176), exact
  demurrage thresholds, split bounds, composite monotonicity, and conditional
  principal bounds (#1932, #2014, #2018, #2022, #2028, #2029, #2030, #2031),
  elapsed-centroid and elapsed-quantile invariance and height bounds (#2004,
  #2006, #2007, #2008, #2009, #2010), checked production monetary domains and
  structured block supply invariants (#1912, #1921, #1924), timestamp headroom
  and rolling median rules (#1941, #1944, #1945), ideal lottery expectation and
  modulo-bias bounds (#1851, #1887), and extracted Aeneas pool accounting
  equivalence (#1704, #1713, #1983), with bounded DRT shrink budgets (#1975,
  #1981) and production lottery simulator parity (#1968, #1970, #1971, #1977,
  #1979).
- **Confidential-transaction (CT1) Revision 1 spec freeze and economic studies
  (inactive on mainnet/testnet):** Ratified the mixed-input holding-charge floor
  and frozen Revision 1 82-byte encrypted amount opening format (#2052, #2053,
  #2156), bounded 32-slot validator candidate eviction via certified/voted blocks
  (#2138, #2157), integer-proof gates, composition experiments, and multi-epoch
  household fee incidence and repeat-purchase studies (#1266, #1284, #1288,
  #1311, #1335, #1347, #1350, #1356, #1952, #1955, #2082, #2085). Current
  testnet and release amounts remain public.
- **Botho MetaMask Snap Phase 2:** Persisted windowed incremental scan state via
  `snap_manageState`, derived transaction history, contacts/address book,
  claim-link preview and sweep, `/pay` pull-payment prefill, `en`/`es`/`zh`
  SES-safe i18n, and reorg output reconciliation (#1091, #1092, #1093, #1094,
  #1095, #1098, #1099, #1100, #1101, #1102, #1103, #1107, #1108, #1112, #1146).
- **Bridge, DeFi & `/trade` portal:** Added the web `/trade` wBTH discovery
  page, integrated BTH→wBTH export and wBTH→BTH unwrap panels with destination
  memo matching, isolated hardened public order API and `/api/bridge/stats`
  endpoint (`u128` volume accumulation), deterministic burn-order IDs, signed
  mint order-record federation replication, durable Squads v4 PDA vault-mint
  intents and localnet CPI tests, threshold-federation / key-rotation /
  election tally / Gnosis Safe / Solana DeFi / Hyperliquid HIP-1 tooling, and
  runtime key provisioning (#1010, #1011, #1012, #1013, #1014, #1019, #1024,
  #1029, #1030, #1034, #1035, #1036, #1037, #1040, #1041, #1042, #1043, #1047,
  #1049, #1050, #1052, #1053, #1054, #1058, #1059, #1060, #1061, #1063, #1066,
  #1067, #1071, #1072, #1073, #1074, #1083, #1086, #1087, #1090, #1123, #1279,
  #1300, #1317, #1322).
- **Durable 72-hour testnet stress controller & qualification tooling:** Offline
  native stress signer with real node acceptance, priority fee tiers, seeded
  discovery and peak-rate rehearsal qualification, tracked x-series provisioning
  renderers, deadline-bounded continuous minting, and SSH observer diagnostics
  with transient export tolerance (#1405, #1407, #1435, #1456, #1457, #1474,
  #1475, #1477, #1479, #1480, #1590, #1595, #1946, #2166).
- **Protocol observability & node networking controls:** Exposed
  `protocolVersion` in `node_getIdentity`, `getChainInfo`, and `botho --version`
  (#1919, #2149, #2154), added `network.fallback_seeds` opt-out for isolated
  nodes (#1578, #1584), bounded default RPC request quotas (#1481), surfaced
  dropped gossip publishes and node event-loop timing metrics (#1545, #1550,
  #1553), and pointed the CLI wallet at public seed endpoints by default
  (#2144, #2148).
- P12 internal review of LotteryV2 payouts (`audits/`, #1647, #1678), testnet
  Reset #5 and Protocol 10.0.0 relaunch runbooks (#1917, #2142, #2151, #2152),
  and expanded PR CI coverage across 15 Botho integration suites, consensus
  regression/chaos/load harnesses, secp256k1, and metrics-daemon (#1259, #1276,
  #1282, #1287, #2020, #2165).

### Fixed

- **Fixed log-width geometric decoy age window across all ring producers (#1862,
  #2182; building on #1861, #1903) and bridge BTH release decoy privacy (#1898,
  #2167):** Replaced `#1809`'s real-age-scaled linear window with a sub-block
  integer log-uniform geometric window (`1.10x` width) across the node selector,
  `botho-wallet` CLI, `bth-wasm-signer` (web/Snap/claim/mobile),
  `bth-bridge-service`, and `cluster-tax-sim`, eliminating the ~8.5%
  `Window-Likelihood` adversary leak while capping worst-case `@max` honest
  over-charge at `<= 1.10x`. Bridge BTH releases also exclude same-epoch
  bridge-import tagged outputs from decoy pools.
- **`Recommended`-mode fleet quorum-intersection gate and `Explicit`-mode
  quorum safety (#1546, #1548, #1843, #1844, #1845, #1847, #1864, #1865,
  #2179):** `Recommended` mode now records connected peers' SCP-advertised
  `QuorumSet`s, verifies flatness, transitive closure, and pairwise
  `t_a + t_b > |M_a \cup M_b|`, tightens conflicting/bowtie topologies to
  `n`-of-`n` unanimity, and reports `quorumForkSafe` and
  `quorumFleetIntersection` in `node_getStatus`. `Explicit` mode derives
  `quorumFaultTolerant` from the installed threshold `f` rather than `n >= 4`
  and refuses curated quorum rotations that are unsafe mid-rollout.
- **Wallet fee headroom, wide-numerator wealth, and stress signer fee parity
  (#1911, #1926, #1930, #1935, #1998, #1999, #2150, #2154, #2180):** Priced
  demurrage across `[height + 1, height + 1 + FEE_HEADROOM_BLOCKS]` with exact
  wide-numerator cluster wealth and elapsed age centroids, surfaced when the
  relay minimum fee applies, and wired `botho-wallet` stress `Prepare` and
  `PrepareGrants` onto `FeeEstimator::estimate_fee_at_height_with_imports`.
- **Mobile `FeeAboveApproved` re-confirmation & quote privacy (#1275, #2024,
  #2025, #2026, #2153):** Wired interactive fee re-confirmation onto
  `sendTransactionWithMaxFee`, regenerated UniFFI `0.32` Swift/Kotlin/TypeScript
  bindings, aligned Expo SDK 57 dependencies, and kept fee quotes free of
  recipient/amount leaks.
- **Chain sync peer-memory & protocol resilience (#1431, #1722, #1723, #1802,
  #1813, #1815, #1819, #1827, #1832, #1834, #2132, #2136, #2137, #2140,
  #2155):** Stale request failures no longer demote a caught-up node, Discovery
  rounds exclude silent and banned peers under a bounded deadline, reputation
  bans expire with an all-banned fallback, block responses earn reputation only
  after they apply, advertised peer heights require sync evidence, empty or
  wrong-variant replies fail and evict stale heights, and oversized batch
  retries are bounded with discredit TTLs.
- **Consensus & node runtime hardening (#1023, #1056, #1069, #1070, #1114,
  #1115, #1116, #1121, #1210, #1420, #1437, #1438, #1439, #1440, #1444, #1446,
  #1448, #1449, #1454, #1455, #1484, #1544, #1549, #1565, #1574, #1577, #1599,
  #1984, #1986, #2146):** Externalized blocks apply off the node event loop
  before `advance_slot`, stalled SCP slots rebroadcast latest messages,
  consensus waits for complete mint-backed ballots and halts with retained
  evidence on rejected externalized blocks, canonical ring members are validated
  before mempool admission, consensus caches stay bounded across block apply,
  `CompactBlock::estimated_size` follows the live wire format, incompatible
  peers are ignored in sync/propose gates, explicit-mode solo nodes arm minting,
  peer-isolated nodes report `synced: false` without poisoning `/network` fleet
  height, `SIGTERM` shuts down gracefully, and faucet balance scans run off the
  event loop while keeping testnet minting active at high balances.
- **Client, decoy, build & stress harness fixes:** Preserved unique wallet decoy
  fallback targets and excluded noncanonical legacy aliases and nonexistent
  genesis outputs (#1338, #1369, #1450, #1475, #1485, #1486); cancelled stale
  web connection work, surfaced failed scans without remote wallet fallback,
  enforced reported ingress network identity, bound desktop hybrid addresses to
  the selected network, separated hybrid coinbase RPC identity from crypto
  index, fixed `/es` locale switcher state, refreshed served whitepaper assets
  with a CI sync guard, and pinned Vite asset integrity (#1292, #1304, #1321,
  #1328, #1378, #1379, #1414, #1415); honored `SOURCE_DATE_EPOCH` in
  `BUILD_TIME` and unpacked Windows release checks via Python `zipfile` (#1022,
  #2143); respected macOS SysV semaphore undo budgets in `scripts/test-ledger.sh`
  and aligned CI/toolchain/test harnesses (#1256, #1258, #1263, #1270, #1277,
  #1278, #1291, #1296, #1298, #1305, #1362, #1872, #1879); and hardened stress
  accounting, pacing, setup readiness, retention, and fail-closed memory
  qualification (#1306, #1323, #1359, #1360, #1430, #1434, #1441, #1445, #1451,
  #1459, #1460, #1461, #1487, #1488, #1489, #1490, #1491, #1492, #1493, #1494,
  #1495, #1496, #1497, #1501, #1529, #1551, #1568, #1569, #1902, #1904).

### Security

- **Migrated ML-KEM-768 to formally verified `libcrux-ml-kem` backends (#1825,
  #2174, #2178, ADR 0013):** Replaced RustCrypto `ml-kem` in `bth-crypto-pq`
  with Cryspen `libcrux-ml-kem` (`=0.0.11`) hax/F\*-verified AVX2 and portable
  backends (explicitly excluding unverified NEON on `aarch64`), enforced FIPS
  203 §7.2 public-key modulus and §7.3 secret-key `H(ek)` checks while
  preserving byte-identical seed derivation and NIST ACVP compliance.
- **Consensus-breaking (rides the protocol 7.0.0 reset):** `Transaction::hash`
  and `Transaction::signing_hash` now commit to every output field, including
  `e_memo`, `cluster_tags` and `kem_ciphertext`, under new domain separators.
  Those fields can no longer be altered without invalidating the signatures.
  There is no legacy signing mode; every producer signs through the shared
  function (#1638, part of #1286).
- **Infrastructure & dependency advisory remediations:** Closed public `tcp/22`
  SSH exposure on declared node security groups (#2119); upgraded
  `opentelemetry_sdk` to `0.32.1` (GHSA-7f3v-v27m-492x, GHSA-c36v-fmgq-m8hx,
  #2177); patched 20 transitive `mobile/app` npm advisories (#2173) and
  refreshed Anvil to `0.11.108` (`Pillow 13.0.0`, #2172); bumped `zstd` `0.13`
  → `0.14.3` (RUSTSEC-2026-0391, -0398, -0403, -0410, #1617, #1654) and `ruint`
  `1.19.0` → `1.20.0` (RUSTSEC-2026-0220); remediated HTTP/TLS, QUIC, trust-root,
  Anchor TOML, Bulletproofs, `crypto-bigint`, Solana bigint, and
  DNS/libp2p/WebRTC advisories (#1269, #1303, #1312, #1316, #1330, #1527,
  #1528, #1537, #1538, #1559); backported vendored GLib string-iterator and LRU
  `pop` safety fixes (#1539, #1540, #1542); patched web dependency vulnerabilities
  (#1560, #1563, #1745, #1766); and enforced Snap `elliptic` containment
  (#1562, #1746).

### Changed

- Workspace minimum supported Rust version (MSRV) bumped to `1.94.0` (required
  by `libcrux-platform 0.0.4` safe `__cpuid_count` on `x86_64`, #1825, #2178).
- `contracts/ethereum` migrated to the Hardhat 3 toolchain (#1185).
- Mobile app migrated to Expo SDK 57, with a mobile CI workflow
  (typecheck + jest + expo-doctor) gating `mobile/app/**` (#1184) and UniFFI
  upgraded to `0.32` (#2024).
- Workspace crypto migrated to the dalek-5 family (curve25519 / ed25519 /
  x25519); a bridged `curve25519-dalek-v4` alias survives only for the
  bulletproofs-og range-proof boundary (#1188).
- `rand` family migrated to the `rand_core` 0.10 line;
  `bth_util_from_random::OsRng` replaces the retired `rand_core::OsRng`
  (#1193).

## [0.6.0] - 2026-07-16

### Changed (consensus-breaking — requires a coordinated testnet reset)
- Ships protocol 6.0.0 with universal hybrid ML-KEM output enforcement and
  bound lottery payouts (#974), plus value-free Path C lottery selection
  (#980).
- Address-format v2 and hybrid output construction/scanning are shared across
  native and browser wallet paths (#964, #967, #969, #971, #977, #984, #989).
  Transaction amounts remain public in this release.
- Added demurrage class-transition charging and the demurrage-settlement
  operation used by the bridge wrap on-ramp (#953, #956).

See the [published release notes](https://github.com/botho-project/botho/releases/tag/v0.6.0)
for the complete release diff.

## [0.4.0] - 2026-07-15

### Changed (consensus-breaking — requires a coordinated testnet reset)
- Ships protocol 5.0.0 (#949), including epoch-keyed bridge-import cluster
  tagging with the ADR 0007 factor floor (#942).

### Added
- Bridge reserve release with exactly-once claims and threshold attestation,
  federation envelope transport, and equivocation detection (#840, #847,
  #873, #891).

See the [published release notes](https://github.com/botho-project/botho/releases/tag/v0.4.0)
for the complete release diff. Dates above use the GitHub release publication
date in UTC.

## [0.3.2] - 2026-07-07

### Added
- Explorer-facing RPC enrichment (#696): `getBlockByHeight`/`getBlockByHash`
  gain additive `transactions` (hash/fee/ringSize — structure only, never
  amounts or recipients), `totalFees`, and `lottery` summary fields;
  `cluster_getAllWealth` gains a per-cluster `factor` from the live fee
  curve (single source of curve truth for the explorer's wealth histogram).
- Fleet metrics daemon (#697): multi-node collection with per-node SQLite
  rollups and a public history API for the wallet's /network dashboard.

### Fixed
- Nodes re-dial configured bootstrap peers whenever under-connected, not
  only at zero peers (#690) — rolling deploys can no longer strand the
  fleet in a star topology that wedges SCP externalization.

## [0.3.1] - 2026-07-07

### Fixed
- **Node: `tx_submit` now relays transactions to peers regardless of minting
  state** (#674). Previously a non-minting ingress node (the web wallet's
  default) was a black hole for RPC-submitted transactions — sends, claim
  links, and pay flows silently never confirmed. Accepted txs are gossiped and
  SCP-cache-registered at accept time, plus a 30s mempool re-announce tick.
- Web wallet: `/pay` and `/claim` inline wallet create/import now enforce the
  required-password policy — no more plaintext seeds from the link funnels
  (#672); WalletGate lands on the unlock form for locked wallets and
  overwriting a stored wallet requires explicit confirmation (#673).
- Web wallet: transaction history shows per-event rows with netted send
  amounts, real confirmations/status, and block heights instead of fabricated
  "just now" timestamps (#675).
- Two broken `network/privacy` doctests; doctests now run in CI (#670).
- Stale cluster-factor e2e expectations rescaled to the picocredit curve;
  `e2e_progressive_fees` now runs in CI (#669).

### Changed
- Release builds enable `overflow-checks` (curve25519-dalek exempted for
  performance); attacker-influenced sums on consensus paths saturate instead
  of silently wrapping (#663).

### Security
- `crossbeam-epoch` 0.9.18 → 0.9.20 (RUSTSEC-2026-0204); cargo-deny PR gate
  green again (#679).
- Cycle-7 internal audit report committed (`audits/2026-07-05-cycle7.md`).

## [0.3.0] - 2026-07-05

### Summary

Consensus-breaking release (requires a coordinated network reset). Ships two
protocol bumps — `2.0.0 → 3.0.0 → 4.0.0` — that pin the current testnet: a
deterministic consensus fee floor (H1) and a log-domain cluster-factor curve
with recalibrated `w_mid` and `u128` cluster-wealth accounting (#626). Also
lands the CLI thin wallet's real CLSAG ring transactions, regional testnet
seeds on by default, and a validated, reproducible release pipeline.

### Changed (consensus-breaking — requires network reset)

- **Deterministic consensus fee floor in `add_block`.** The minimum-fee rule is
  now enforced in the consensus path with integer-only arithmetic; the mempool
  relay fee may only tighten *above* the consensus floor, never below it (H1).
  Block fee-sum arithmetic rejects/saturates on overflow instead of wrapping.
  Protocol version bumped to `3.0.0` for the required reset. (#600, #601, #602,
  #603, #606, #608)
- **Log-domain cluster-factor curve in picocredits.** The cluster-tax factor is
  computed on a log-domain curve with a recalibrated `w_mid`, the
  `cluster_wealth_db` accumulator is widened `u64 → u128` to avoid overflow at
  full-supply scale, and the real curve is exercised by an M2 simulation
  harness. Protocol version bumped to `4.0.0` for the required reset. (#626,
  #627, #628, #629, #631)
- **M2 cumulative cluster-wealth semantic ratified** as a design decision
  (spend-time cumulative accrual). (#605, #630)
- **Cluster-wealth rebuild uses `saturating_add`** for determinism parity (M3).
  (#607)

### Added

- **Real CLSAG ring transactions in the CLI thin wallet** — the wallet now
  builds actual ring signatures instead of placeholder transactions. (#614,
  #620)
- **Live testnet regional seeds included in the fallback set by default**, so a
  fresh node can discover the network without manual seed configuration. (#613,
  #624)

### Fixed

- **Wallet RPC serde field-case drift** vs the current node repaired — restores
  wallet ↔ node compatibility. (#610, #617)
- **Decoy selection clamp panic** — phase-1 in-band draw is skipped when the age
  band is degenerate, avoiding an out-of-range clamp. (#611, #618)
- **Reproducible release pipeline portability.** Portable `sha256` wrapper for
  macOS runners (`sha256sum` is Linux-only), and the `botho-wallet` Windows
  file-ACL code fixed to compile against `windows` 0.58 (module paths, features,
  `WIN32_ERROR`). Validated across all five release targets. (#615, #619, #621,
  #622)

### Docs & Security

- **Threat model refreshed** for audit cycle-6 and the economic mechanism.
  (#616, #625)
- **Testnet runbook updated** for the protocol resets; stale `--relay` flag
  references removed; mainnet-blocker list refreshed. (#609, #612, #623)

## [0.2.0] - 2026-06-15

### Summary

Consensus-breaking release (requires a coordinated network reset — see #323).
Hardens supply integrity, sets the canonical emission schedule, and reconciles
all economic documentation with the shipped code. Follows an extended fuzzing
and audit pass that surfaced and closed a critical inflation vector.

### Changed (consensus-breaking — requires network reset)

- **Emission schedule set to ~1-year halvings.** `mainnet_policy()` halving
  interval is now `BLOCKS_PER_YEAR` (6,307,200 blocks, ~1 year at 5s), 5
  halvings → ~611M BTH Phase-1 supply, reaching the perpetual 2% net tail in
  ~5 years. Chosen from an agent-based emission-schedule sweep (#350/#352).
  (#362)
- **Supply accounting widened to `u128`.** `ChainState.total_mined` /
  `total_fees_burned`, the `EmissionController` mirrors, and the cumulative
  lottery-pool carryover are now `u128`; on-disk metadata grows 8→16 bytes.
  Per-amount fields (`TxOutput.amount`, reward, fee) remain `u64`, so the
  block/tx wire format is unchanged. RPC supply fields now emit as JSON
  strings (exceed JS 2^53). (#342, #346)
- **Per-input CLSAG balance verification** for multi-input transactions
  (audit I4). (#317)
- **Lottery payout UTXOs are minted** and burn accounting corrected (M4). (#323-era)

### Fixed

- **Critical: inflation via output-sum overflow.** `total_output()` summed
  output amounts with an unchecked `u64` that wrapped under
  `overflow-checks=false`, defeating the balance check; overflowing
  transactions are now rejected. Found by fuzzing. (#340)
- Cluster-tax simulation supply accumulators widened to `u128` to avoid
  overflow at full-supply scale. (#344)
- `agents_by_wealth()` made a total order (AgentId tie-break) to remove
  cross-process nondeterminism in simulations. (#360)
- Faucet `getStatus` no longer over-reports `dailyDispensed` across the UTC
  midnight boundary. (#366)
- Web wallet + explorer wired to a reachable seed RPC; connection and search
  bugs fixed. (#322)
- `totalMined` RPC field asserted as a parseable decimal string. (#348)

### Added

- **`getBlockByHash` RPC** and explorer block-by-hash / tx-by-hash lookups. (#367)
- **Emission-schedule sweep** simulation subcommand + comparison report under
  `experiments/results/`. (#352)
- **Fuzzing suite revived** against the current API with a PR build guard, plus
  4 consensus-critical fuzz targets (add_block, multi-input balance, lottery,
  cluster-tax math). (#338, #339)
- **Repo-wide rustfmt baseline + CI fmt check** on the pinned nightly. (#355)
- GTK/glib system deps for the workspace benchmark CI job. (#358)

### Documentation

- Whitepaper reconciled with the shipped ~1yr/611M/2%-tail schedule and 5s
  block timing; PDF rebuilt and deployed copy regenerated. (#321)
- README + `docs/` monetary parameters reconciled with shipped code; fee
  economics corrected to the 80/20 lottery+burn model. (#324, #364)

### Testing

- Privacy-metrics tests serialized to remove process-global-state races. (#359)
- Sybil-resistance lottery simulation made deterministic (seeded RNG). (#349)
- Explorer e2e made hermetic via a mocked `/rpc` endpoint. (#334)
- 5-node consensus and tx-lifecycle e2e tests re-enabled for the lottery era.

## [0.1.0] - 2026-06-12

### Summary

First tagged release of Botho — a privacy-first, anti-hoarding cryptocurrency
derived from MobileCoin with significant simplifications (no SGX, no Fog).
The node runs end-to-end on the pre-mainnet testnet with SCP consensus,
CLSAG ring signatures, ML-KEM-768 stealth addresses, ML-DSA-65 PQ
authorization, cluster-tagged progressive fees, redistribution lottery,
spend-time demurrage, and Onion Gossip network privacy.

This release marks the audit-hardened state after cycle 6 of the internal
security audit. All Critical block-acceptance findings from cycle 6 (C1–C4)
are resolved; one Critical (C5: float-based difficulty controller in dead
code) remains open and will be addressed in 0.2.0.

### Added — Consensus

- Stellar Consensus Protocol (SCP) with 3–5 s finality
- Parallel proof-of-work block minting
- Block-acceptance hardening (audit cycle 6, C1–C4):
  - Chain-expected difficulty enforced against the header
  - Block reward recomputed from the emission schedule
  - Timestamp monotonicity vs parent + 2 h future-skew bound
  - Transaction root re-derived and compared to `header.tx_root`
  - Every CLSAG ring member resolved against the UTXO set
- Lottery payout-suppression check: validators re-run the deterministic
  draw on no-winner blocks and reject suppressed payouts
- Cluster-tilted redistribution lottery with carryover pool
- Spend-time demurrage and progressive cluster-wealth fees
- Atomic block + lottery-pool state commit in one LMDB transaction
- Dynamic block timing (5–40 s, adapting to load)
- Block-height-based halving + perpetual tail emission

### Added — Cryptography

- Stealth addresses (ML-KEM-768) — recipient privacy, post-quantum
- CLSAG ring signatures (ring size 20) — sender privacy
- ML-DSA-65 — post-quantum transaction authorization
- Migrated `ml-dsa` to 0.1.1, fixing RUSTSEC-2025-0144 (timing
  side-channel in ML-DSA decomposition)
- Pedersen commitments — amount hiding, information-theoretically secure

### Added — Network

- libp2p networking with peer discovery
- Onion Gossip with 3-hop routing for transaction-origin privacy
- Compact-block relay with mempool reconstruction
- Protocol-version disconnect on consensus-incompatible peers
  (fails closed on unparseable agent strings)
- Pluggable transports (QUIC, WebRTC, TLS-tunnel) with negotiation
- Traffic-padding `TrafficNormalizer` for fingerprint resistance

### Added — Wallet & Tooling

- CLI wallet with 24-word BIP-39 mnemonic
- Stealth-address detection / UTXO scanning
- Progressive-fee estimation
- Faucet web UI with rate limits and per-address caps
- WebSocket subscriptions for live block / tx events
- JSON-RPC API with view-key registration

### Added — Build & Release

- Reproducible release builds for Linux x86_64, macOS Intel + ARM,
  Windows — verifiable by third parties via `./scripts/build-release.sh`
  and SHA256SUMS comparison
- Coverage / benchmarks / fuzz / e2e / security CI workflows

### Security

- Internal audits documented in [`audits/`](./audits/) (cycles 1–6)
- 9 of 15 `cargo audit` advisories resolved during cycle 6 (`ml-dsa`,
  `bytes`, `quinn-proto`, `rkyv`, `time`, `rustls-webpki`)

### Known Limitations

- Pre-mainnet — running on testnet only; mainnet launch not scheduled
- Cycle 6 finding C5 (float-based live difficulty controller) is open
- 6 `cargo audit` advisories remain (DoS / cert-validation in DNS &
  telemetry paths, gated behind upstream `libp2p` and `sentry` bumps)
