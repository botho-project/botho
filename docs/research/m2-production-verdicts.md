# M2 at Production Parameters (#1696)

**Status:** re-run record. The sims change; consensus code does not.
**Date:** 2026-10-31; re-run 2026-11-01 after spent outputs were removed from the lottery window (Judge review of PR #1790); that removal corrected 2026-11-02 (#1808): the node keeps ring-spent outputs in the window; re-run under protocol 10.0.0 (#1685 exit pricing from block 1 + #1686 `amount_matched_ring_floor_factor`, #2016).
**Parent:** epic #1683, the design-confidence parity review. Follows #1695 / `consensus-fee-model-sim-verdicts.md`.
**Decision owner:** #1727. This document supplies the numbers. Whether to add a redistribution source or restate the criterion is decided there, not here.

## Verdict

**The M2 (#605) premise remains broken at production parameters under protocol 10.0.0 (#1685 / #1686).** Every 3-seed mean mechanism `ΔGini` at the M2 transaction rate (`1x`) falls well short of the `> 0.05` bar under both the node's candidate rule (`--candidate-rule node`, spent outputs remain eligible) and #1790's removal rule (`--candidate-rule 1790`). Protocol 10.0.0's amount-matched ring floor (`amount_matched_ring_floor_factor`, ADR 0015) **completely moots decoy dilution**: `optimal-decoy` can no longer lower its ring floor with background decoys, so shedding to background always costs the full 5-year capitalized reset charge (~9.5% of the position, priced from block 1 under #1685). The `optimal-decoy` cost-minimiser therefore never drops tags to background and instead degenerates into a **0%-tag-decay wallet** — keeping the strategic whale priced at `5.4×–5.9×` through year 10 (before mined-coinbase pruning drops it to `1.000×` by year 20) while shifting capitalized downgrade charges onto honest 5%-decay counterparties who receive its tainted payments.

| Metric (10 yr / 20 yr, protocol 10.0.0) | Wealth-proportional mining | Egalitarian mining | Bar |
|---|---|---|---|
| ΔGini caused by the mechanism (off − on), 3-seed mean, **node rule** (`#1808`) | −0.0018 to +0.0012 / −0.0009 to −0.0003 | +0.0126 to +0.0157 / +0.0268 to +0.0317 | > 0.05 |
| Margin vs the bar (node rule, 3-seed mean) | short by ≥ 0.0488 | short by ≥ 0.0183 (best 3-seed mean +0.0317 at 20 yr; single seeds −0.0021 to +0.0618) | |
| ΔGini caused by the mechanism (off − on), 3-seed mean, **#1790 rule** | −0.0017 to +0.0007 / −0.0007 to −0.0000 | −0.0184 to +0.0162 / −0.0177 to +0.0142 | > 0.05 |
| Same, node rule, at 100x / 1000x tx rate (seed 1696, honest whale) | +0.0161 / +0.0277 and +0.0435 / +0.0734 | +0.0099 / +0.0138 and +0.0023 / +0.0077 | > 0.05 |
| Same, node rule, at 100x / 1000x tx rate (seed 1696, `optimal-decoy` = 0%-decay whale) | −0.0199 / +0.0227 and −0.0723 / −0.0749 | −0.6613 / −0.2751 and −0.9377 / −0.9029 | > 0.05 |
| Same, #1790 rule, at 100x / 1000x tx rate (seed 1696, honest whale) | +0.0006 / +0.0015 and +0.0102 / +0.0186 | −0.0852 / −0.1374 and −0.0925 / −0.1467 | > 0.05 |
| Legacy ΔGini (gini0 − giniF), seed 1696 (node / #1790 rules) | −0.006 to −0.009 (FAIL) | +0.49 to +0.64 (PASS, but mechanism-off gives +0.54 to +0.61) | > 0.05 |
| Share of top-decile value priced below 1.5x (honest whale / `optimal-decoy` whale) | **100% / 100%** (honest); **70%–81% / 100%** (`optimal-decoy`) | **100% / 100%** (honest); **92%–100% / 94%–100%** (`optimal-decoy`) | should be small |

Ranges span the honest and optimal-decoy whale. The legacy definition passes under egalitarian mining only because equal block rewards across 140 agents flatten a 23M-BTH genesis ladder under 690M BTH of emission (10 yr). The mechanism-off run shows a similar drop, so it is not the mechanism's doing.

**Correction (2026-11-02, #1808): the node keeps ring-spent outputs in the lottery.** The first version of this record (PR #1790 as opened) left spent coins eligible for the lottery until their 10k-block window ran out. A review "correction" (2026-11-01) removed them, on the premise that the node draws candidates only from the UTXO set, so a spend takes its coins out of the draw. The first half is true, but the node's UTXO set never loses a ring-spent output:

- `block_effects` (`botho/src/ledger/store/writer.rs:154`), the block writer behind `add_block`, handles each CLSAG input by recording its key image (`record_key_image`, `writer.rs:220-222`) and then `utxo_db.put`s every new output (`writer.rs:235-237`). It deletes nothing from `utxo_db`, and cannot: the node does not know which of the ring members is the real input. (The only `utxo_db` deletes or clears are in tests and in snapshot restore, which replaces the whole set.)
- `lottery_candidates` (`botho/src/ledger/store/validation.rs:733`) walks `utxo_db` and filters only by age (`min_utxo_age..=circulation_window`) and value (`min_utxo_value`, `validation.rs:800-802`). There is no spent check.

So on the node a spent output stays a lottery candidate until it ages out of the 10,000-block window, and a win still pays its owner. On this point the first version modelled the node correctly. The "corrected" rule (a spend removes its coins from the window and the pending buckets) is one the node could only enforce with a spend reveal or a zero-knowledge non-membership proof (`redistribution-redesign-study.md` §2, §5.1).

Since #1808, `m2-production` defaults to the node's rule (`--candidate-rule node`); #1790's removal rule remains available via `--candidate-rule 1790`. Re-running both candidate rules under protocol 10.0.0 (#1685 exit pricing from block 1 + #1686 `amount_matched_ring_floor_factor`, #2016) gives the following `ΔGini` mechanism (`off − on`) at 10 / 20 years (3-seed means of seeds `1696, 2, 3`, plus seed `1696` single-seed rows; pre-10.0.0 honest-whale 3-seed means from `redistribution-redesign-study.md` §3.2 are shown in parentheses where they differed):

| Mining | Whale / tx scale | #1790 rule, 3-seed mean | Node rule, 3-seed mean | Seed 1696, #1790 rule | Seed 1696, node rule |
|---|---|---|---|---|---|
| wealth | honest, 1x | +0.0007 / −0.0007 *(pre-10: +0.0001 / −0.0006)* | +0.0012 / −0.0009 *(pre-10: +0.0005 / −0.0000)* | −0.0002 / −0.0003 | +0.0003 / +0.0010 |
| wealth | `optimal-decoy`, 1x | −0.0017 / −0.0000 *(pre-10: +0.0012 / +0.0003)* | −0.0018 / −0.0003 | −0.0021 / +0.0020 | −0.0015 / +0.0007 |
| wealth | honest, 100x | — *(pre-10: +0.0006 / +0.0010)* | — *(pre-10: +0.0156 / +0.0273)* | +0.0006 / +0.0015 | +0.0161 / +0.0277 |
| wealth | honest, 1000x | — *(pre-10: +0.0100 / +0.0176)* | — *(pre-10: +0.0427 / +0.0726)* | +0.0102 / +0.0186 | +0.0435 / +0.0734 |
| egalitarian | honest, 1x | −0.0184 / −0.0177 *(pre-10: −0.0203 / −0.0283)* | +0.0126 / +0.0268 *(pre-10: +0.0030 / −0.0002)* | −0.0210 / −0.0483 | +0.0365 / +0.0618 |
| egalitarian | `optimal-decoy`, 1x | +0.0162 / +0.0142 *(pre-10: −0.0027 / −0.0091)* | +0.0157 / +0.0317 | +0.0300 / +0.0174 | +0.0181 / +0.0203 |
| egalitarian | honest, 100x | — *(pre-10: −0.0855 / −0.1385)* | — *(pre-10: +0.0070 / +0.0112)* | −0.0852 / −0.1374 | +0.0099 / +0.0138 |
| egalitarian | honest, 1000x | — *(pre-10: −0.0921 / −0.1474)* | — *(pre-10: −0.0000 / +0.0050)* | −0.0925 / −0.1467 | +0.0023 / +0.0077 |

**The verdict stands under both candidate rules and under protocol 10.0.0.** At the M2 transaction rates (`1x`), every 3-seed mean is between `−0.0018` and `+0.0317`, below the `0.05` bar. (On the node rule under egalitarian mining, pricing year-0 decay downgrades from block 1 via #1685 lifts the 3-seed honest mean from `+0.0030 / −0.0002` to `+0.0126 / +0.0268`, and single seed `1696` reaches `+0.0618` at 20 years while seeds `2` and `3` are `+0.0179` and `+0.0006`.) No 3-seed mean passes at 10 years, and the only cell passing at 20 years remains wealth mining at `1000x` transaction density (`+0.0734` at 20 yr, `+0.0435` at 10 yr, honest whale).

The node rule removes the regressive drift described below: frequent spenders no longer lose their tickets, because a spend's inputs keep counting until they age out and its outputs add new tickets. The lottery still follows output creation, and so mostly hashpower, and it opens a new hole. A holder can re-spend the same capital and each spend adds outputs to the draw. Under a value-linear ticket weight this "churn" mints fresh weight every block (`redistribution-redesign-study.md` §4). Unless stated otherwise, everything below this paragraph describes #1790's removal rule.

For comparison, the legacy harness (`m2-cumulative`, honest, seed 626626626) at its own parameters gives:

| Legacy harness | 10 yr ΔGini | 20 yr ΔGini |
|---|---|---|
| `--fee-model legacy` (flat 0.25 BTH) | +0.2172 PASS | +0.5650 PASS |
| `--fee-model consensus` | +0.0289 FAIL (#1727) | +0.0748 PASS |

The legacy harness still passes at 20 years under consensus fees. It gets there through its cluster-weighted draw, its fixed per-block pool, the absence of mining, and the demurrage it charges on a per-agent cluster that never fades. None of those is how the node works, so that pass does not carry over.

## What `m2-production` models

The legacy `m2-cumulative` / `m2-decay` harness (`cluster-tax/src/simulation/m2.rs`) is unchanged, so its numbers stay reproducible. The new variant is `cluster-tax/src/simulation/m2_production.rs`, run as `cluster-tax-sim m2-production`.

| Feature | Node source | `m2-production` | Legacy M2 |
|---|---|---|---|
| Block rate | `mainnet_policy`: 5 s, 6,307,200 blocks/yr | 6,307,200 blocks/yr; demurrage on the same clock | 4,320 blocks/day (1,576,800/yr) |
| Emission | 50 BTH, 1-yr halvings × 5, then a 2% tail recomputed from `total_mined` (`calculate_block_reward`) | same, via `cluster_tax::mainnet_monetary_policy` (drift-guarded against `botho::monetary::mainnet_policy`) | none |
| Lottery emission share | `lottery_emission_bps`: 0 in epoch 0, +10%/epoch, cap 50% | same | fixed 1.6 units/block |
| Epoch-0 demurrage holiday | `demurrage_rate_bps` = 0 below `halving_interval`; `exit_pricing_rate_bps` = 200 from block 1 (#1685) | same (shared `ConsensusFeeParams`) | demurrage always on |
| Lottery candidates | outputs in `utxo_db` aged 720..=10,000 blocks, value ≥ 1e6 pico, capped at 10k (`validation.rs::lottery_candidates`). A ring spend only records a key image, so spent outputs stay candidates until they age out (#1808) | default (`--candidate-rule node`, since #1808): same, spent coins stay in the window. `--candidate-rule 1790` (#1790's published numbers): a spend removes the spent coins from the window and from the pending buckets. A uniform 10k subset when over the cap | all UTXOs |
| Draw | uniform, 4 winners (`LotteryDrawConfig::default`) | same | `ClusterWeighted` |
| Payout | `min(carry + share + 80% fees, min(ρ·0.25 BTH, reward))`, remainder carried (`reward_cap`, `compute_pool_accounting`) | same, block by block | in-place balance add |
| Payout output | a new output copying the winner's tags, credited to W (`writer.rs`) | same | none |
| Coinbase clusters | fresh cluster per coinbase, W = payout ≤ 50 BTH (`block.rs` `to_tx_output`) | same, one cluster per block | none |
| Tags on spend | value-weighted merge, prune < 0.1%, truncate to 16 (`ClusterTagVector`); stock wallet decays 5%/hop | same | one cluster per agent |
| W | `update_cluster_wealth_for_output`: += amount × weight for every output; never decreases | same | per-agent cumulative counter |
| Fees | `consensus_fee_floor` | shared `consensus_fee_model` (#1695) | flat 0.25 BTH (legacy) or consensus |
| Adversary | — | a mining whale that picks floor-minimising decoys against `amount_matched_ring_floor_factor` (#1686; mooted — `optimal_floor == honest_floor`) and the cheaper of an undecayed in-class claim or a background claim (#1687) | split + churn |
| Counterfactual | — | the same seed with the mechanism off: no lottery share, fees burned, demurrage 0 | none |

Population: the legacy M2 ladder (80 × 50 BTH, 30 × 10k, 20 × 5k merchants at 2×/yr velocity, 9 × 2M whales) plus the strategic 5M-BTH whale, as a genesis endowment, each agent in its own cluster with W = holdings. Two hashpower scenarios: proportional to the endowment (`wealth`; the 9 whales hold 77% and the strategic whale 21%), or equal per agent (`egalitarian`).

## Results

Tables below report the protocol 10.0.0 runs (`#1685` exit pricing from block 1 + `#1686` `amount_matched_ring_floor_factor`, #2016). For continuity with the original #1790 breakdown, the detailed tables show `--candidate-rule 1790` alongside the default `--candidate-rule node` main and seed-spread tables.

### Main runs — node candidate rule (`--candidate-rule node`, seed 1696, consensus fee model)

| Mining | Whale | Yr | gini0 | giniF on | giniF off | ΔGini legacy (gini0 − on) | ΔGini mechanism (off − on) | Top decile < 1.5x |
|---|---|---|---|---|---|---|---|---|
| wealth | honest | 10 | 0.9302 | 0.9366 | 0.9369 | −0.0064 | +0.0003 | 100.0% |
| wealth | honest | 20 | 0.9302 | 0.9375 | 0.9386 | −0.0074 | +0.0010 | 100.0% |
| wealth | optimal-decoy | 10 | 0.9302 | 0.9384 | 0.9369 | −0.0082 | −0.0015 | 81.3% |
| wealth | optimal-decoy | 20 | 0.9302 | 0.9378 | 0.9386 | −0.0077 | +0.0007 | 100.0% |
| egalitarian | honest | 10 | 0.9302 | 0.2869 | 0.3234 | +0.6432 | +0.0365 | 100.0% |
| egalitarian | honest | 20 | 0.9302 | 0.3271 | 0.3890 | +0.6030 | +0.0618 | 100.0% |
| egalitarian | optimal-decoy | 10 | 0.9302 | 0.3053 | 0.3234 | +0.6249 | +0.0181 | 100.0% |
| egalitarian | optimal-decoy | 20 | 0.9302 | 0.3686 | 0.3890 | +0.5615 | +0.0203 | 100.0% |

### Main runs — #1790 removal rule (`--candidate-rule 1790`, seed 1696, consensus fee model)

| Mining | Whale | Yr | gini0 | giniF on | giniF off | ΔGini legacy (gini0 − on) | ΔGini mechanism (off − on) | Top decile < 1.5x |
|---|---|---|---|---|---|---|---|---|
| wealth | honest | 10 | 0.9302 | 0.9371 | 0.9369 | −0.0069 | −0.0002 | 100.0% |
| wealth | honest | 20 | 0.9302 | 0.9389 | 0.9386 | −0.0087 | −0.0003 | 100.0% |
| wealth | optimal-decoy | 10 | 0.9302 | 0.9389 | 0.9369 | −0.0088 | −0.0021 | 81.0% |
| wealth | optimal-decoy | 20 | 0.9302 | 0.9366 | 0.9386 | −0.0065 | +0.0020 | 100.0% |
| egalitarian | honest | 10 | 0.9302 | 0.3444 | 0.3234 | +0.5858 | −0.0210 | 100.0% |
| egalitarian | honest | 20 | 0.9302 | 0.4373 | 0.3890 | +0.4929 | −0.0483 | 100.0% |
| egalitarian | optimal-decoy | 10 | 0.9302 | 0.2934 | 0.3234 | +0.6367 | +0.0300 | 100.0% |
| egalitarian | optimal-decoy | 20 | 0.9302 | 0.3716 | 0.3890 | +0.5586 | +0.0174 | 100.0% |

`--fee-model consensus-relay` (tested on `--candidate-rule 1790`) gives nearly identical numbers under wealth mining and differs elsewhere only within seed noise: seed 1696 egalitarian gives mechanism `ΔGini` `+0.0006 / −0.0347` (`honest`) and `+0.0267 / +0.0150` (`optimal-decoy`), with 3-seed means of `−0.0015` to `+0.0006` (wealth) and `−0.0129` to `+0.0168` (egalitarian). Size fees (fees other than demurrage) total about 0.003 to 0.01 BTH over 20 years, so the relay minimum never matters.

### Seed spread (ΔGini mechanism, off − on)

Node candidate rule (`--candidate-rule node`, default):

| Mining | Whale | Yr | seed 1696 | seed 2 | seed 3 | mean |
|---|---|---|---|---|---|---|
| wealth | honest | 10 | +0.0003 | +0.0012 | +0.0021 | +0.0012 |
| wealth | honest | 20 | +0.0010 | −0.0023 | −0.0015 | −0.0009 |
| wealth | optimal-decoy | 10 | −0.0015 | −0.0022 | −0.0016 | −0.0018 |
| wealth | optimal-decoy | 20 | +0.0007 | +0.0008 | −0.0024 | −0.0003 |
| egalitarian | honest | 10 | +0.0365 | −0.0021 | +0.0034 | +0.0126 |
| egalitarian | honest | 20 | +0.0618 | +0.0179 | +0.0006 | +0.0268 |
| egalitarian | optimal-decoy | 10 | +0.0181 | +0.0124 | +0.0165 | +0.0157 |
| egalitarian | optimal-decoy | 20 | +0.0203 | +0.0390 | +0.0358 | +0.0317 |

#1790 removal rule (`--candidate-rule 1790`):

| Mining | Whale | Yr | seed 1696 | seed 2 | seed 3 | mean |
|---|---|---|---|---|---|---|
| wealth | honest | 10 | −0.0002 | +0.0005 | +0.0018 | +0.0007 |
| wealth | honest | 20 | −0.0003 | −0.0023 | +0.0005 | −0.0007 |
| wealth | optimal-decoy | 10 | −0.0021 | −0.0020 | −0.0011 | −0.0017 |
| wealth | optimal-decoy | 20 | +0.0020 | +0.0010 | −0.0031 | −0.0000 |
| egalitarian | honest | 10 | −0.0210 | −0.0100 | −0.0242 | −0.0184 |
| egalitarian | honest | 20 | −0.0483 | +0.0190 | −0.0239 | −0.0177 |
| egalitarian | optimal-decoy | 10 | +0.0300 | +0.0087 | +0.0100 | +0.0162 |
| egalitarian | optimal-decoy | 20 | +0.0174 | +0.0234 | +0.0017 | +0.0142 |

Most of the egalitarian spread is payment noise: payments are lumpy (a whale pays 1/60 of its position at a time), and the on and off runs drift apart once their balances differ. Under `#1790`'s removal rule, `honest` egalitarian means remain negative because the lottery pays frequent spenders less than their hashpower (cause 1 below), while `optimal-decoy` nudges `ΔGini` slightly positive (`+0.014` to `+0.032` mean) because its 0%-decay payments trigger extra 5%-decay downgrade fees that feed the 80% lottery pool (cause 4 below) — still well below the `0.05` bar.

### Transaction-density sensitivity (`--tx-scale`)

At the M2 rates the 140 agents make about 13,000 transactions a year against 6,307,200 blocks, about 0.002 per block. About 99.6% of the window's non-payout outputs are coinbases, and payouts copy their winner, so they inherit that mix. `--tx-scale N` multiplies every cohort's transaction rate by N at a fixed velocity: each transaction moves 1/N as much of the position. Seed `1696`, consensus fees, `ΔGini` mechanism (`off − on`) at 10 / 20 years:

| tx scale | tx / block | Coinbase share of non-payout outputs | Mining | Honest, `#1790` rule | Honest, `node` rule | `optimal-decoy` (0% decay), `node` rule | Demurrage, 20 yr, honest (`#1790` / `node`, BTH) |
|---|---|---|---|---|---|---|---|
| 1x | 0.002 | 99.6% | wealth | −0.0002 / −0.0003 | +0.0003 / +0.0010 | −0.0015 / +0.0007 | 6.06e7 / 6.15e7 |
| 1x | 0.002 | 99.6% | egalitarian | −0.0210 / −0.0483 | +0.0365 / +0.0618 | +0.0181 / +0.0203 | 1.32e8 / 1.30e8 |
| 100x | 0.21 | 70.8% | wealth | +0.0006 / +0.0015 | +0.0161 / +0.0277 | −0.0199 / +0.0227 | 4.46e6 / 4.47e6 |
| 100x | 0.21 | 70.8% | egalitarian | −0.0852 / −0.1374 | +0.0099 / +0.0138 | −0.6613 / −0.2751 | 3.70e6 / 3.71e6 |
| 1000x | 2.1 | 19.5% | wealth | +0.0102 / +0.0186 | +0.0435 / +0.0734 | −0.0723 / −0.0749 | 2.56e6 / 2.56e6 |
| 1000x | 2.1 | 19.5% | egalitarian | −0.0925 / −0.1467 | +0.0023 / +0.0077 | −0.9377 / −0.9029 | 2.40e6 / 2.40e6 |

"Whales" is the 9 whales plus the strategic whale (hashpower shares: wealth = whales 98.3%; egalitarian = small 57.1%, middle 21.4%, merchant 14.3%, whales 7.1%). Under `#1790`'s rule, `optimal-decoy` at `100x` / `1000x` shows the same severe regression (`−0.7118 / −0.6283` and `−0.9080 / −0.8180` egalitarian; `+0.0034 / +0.0072` and `−0.0557 / −0.0618` wealth).

Before protocol 10.0.0 (#1685 / #1686), `optimal-decoy` and `honest` gave identical numbers at `100x` and `1000x` because all genesis tags decayed or dropped for free during year 0's holiday. Under protocol 10.0.0:

- **Honest year-0 decay is now priced (#1685), then demurrage stops.** At `100x` and `1000x`, the stock wallet's 5% per-hop decay still strips all endowment tags within weeks, so no demurrage is collected after year 0 — but those year-0 decay hops now pay `2.4M–4.5M BTH` of exit-priced downgrade fees (instead of `2.2e3` / `0` BTH pre-#1685).
- **`optimal-decoy` at high density exposes tag-tainting asymmetry, not decoy dilution (#1686).** Because `amount_matched_ring_floor_factor` blocks decoy dilution, `optimal-decoy` never drops to background and instead keeps 100% of its tags (`0%` decay) on all 1,200 (`100x`) or 12,000 (`1000x`) spends/yr. Each spend re-credits its cluster `W` to `6.000×` and sends `6.000×`-tagged payments to honest recipients whose consolidating 5%-decay wallets then pay massive capitalized downgrade charges (`>10^9 BTH` over 20 yr at `100x` egalitarian, `20%` burned and `80%` pooled), concentrating wealth in the 0%-decay whale.

### Why it fails

**1. The uniform lottery pays in proportion to unspent output creation, which is mostly mining.** At 6.3M blocks/yr every block adds one coinbase and four payout outputs to the window, against about 13,000 transactions a year from the whole population. Payouts copy their winner's owner, so the window's ownership converges to each agent's share of coinbases plus transaction outputs, about its hashpower share, less what it loses each time it spends: under #1790's rule a consolidating spend takes all of the agent's coins out of the window. (On the node, spent coins stay in the window, so this loss does not occur; see the correction above.) Seed 1696, honest whale, 10 yr:

| Cohort | Hashpower (wealth) | Lottery share (wealth) | Hashpower (egalitarian) | Lottery share (egalitarian) |
|---|---|---|---|---|
| small (80) | 0.02% | 0.07% | 57.1% | 59.7% |
| middle (30) | 1.28% | 1.27% | 21.4% | 25.4% |
| merchant (20) | 0.43% | 0.21% | 14.3% | 6.1% |
| whales (9) | 76.9% | 77.6% | 6.4% | 8.0% |
| strategic (1) | 21.4% | 20.8% | 0.7% | 0.9% |

A lottery whose payout tracks the block-reward distribution cannot undo it. Over 10 years the lottery pays 1.4–1.9e8 BTH (20–27% of emission), and it goes where the coinbases go, except that merchants, who spend about every 17,000 blocks against a 10,000-block window, lose more than half of their share to everyone else. Under egalitarian mining some of that goes to the whales, which is why the egalitarian means in the seed table are negative. The density table above shows the same shift, much stronger, at higher transaction rates.

**2. The cluster factor cannot see mined wealth.** Each coinbase starts a fresh cluster with W ≤ 50 BTH, a factor of about 1.0x. When a holder consolidates, every coinbase tag weighs well under 0.1% of the merged output and is pruned. Endowment tags fade the same way: the stock wallet's 5% decay per hop, plus dilution by mined coins. The whole top decile prices below 1.5x by year 6 (wealth) or year 10 (egalitarian), and by year 10 every cohort's mean priced factor is 1.000x in every scenario. Demurrage stops at that point and is never charged again:

| Run (seed 1696) | Top decile < 1.5x at yr 1 / 3 / 5 / 8 / 10 | Demurrage collected yr 0–10 | after yr 10 |
|---|---|---|---|
| wealth, honest | 0% / 0.1% / 59% / 100% / 100% | 5.9e7 BTH | 0 |
| egalitarian, honest | 5% / 34% / 44% / 93% / 100% | 1.17e8 BTH | 0 |

**3. Demurrage lands on the wrong people under egalitarian mining.** Small holders spend weekly. Each spend re-credits their coinbase clusters' W (W += amount × weight), and payments from whales carry whale tags, so small and middle holders' positions price at about 1.6–2.5x during epoch 1. That is the same velocity-vs-holdings mispricing the legacy merchant flag reported. Over 10 years the 80 small holders pay 6.0e7 BTH of the 1.17e8 BTH collected. The 9 whales pay 8.8e6 BTH.

**4. Protocol 10.0.0 (#1686) moots decoy dilution in `optimal-decoy`, turning it into a 0%-tag-decay strategy.** Under the pre-10.0.0 pooled centroid (`ring_centroid_implied_factor`), `optimal-decoy` picked high-value low-wealth decoys to dilute its ring floor and took the cheaper of undecayed in-class tags or a diluted background drop (`1.9e7` vs `1.1e7 BTH` in the pre-10.0.0 wealth run, ending at `1.000×` by year 10). Under protocol 10.0.0's `amount_matched_ring_floor_factor` (plus `#1685` exit pricing from block 1), no decoy selection can lower the ring floor below the whale's real input wealth (`optimal_floor == honest_floor`, unit test `optimal_decoy_cannot_dilute_floor`). Dropping to background therefore always costs the full ~9.5% 5-year capitalized reset charge, which is never cheaper than paying ~1 month of accrued demurrage at 0% tag decay. As a result, `optimal-decoy` never drops tags: it stays at `5.408×` (wealth) or `5.882×` (egalitarian) at year 10 (falling to `1.000×` by year 20 under wealth mining only as mined coinbases dilute its genesis tag below the `0.1%` storage threshold), pays `3.73e7 BTH` vs `1.12e7 BTH` (`honest` strategic whale, wealth mining, `node` rule, seed 1696), and exports high-factor tags onto payment recipients whose 5%-decay stock wallets then pay `3.29e8 BTH` (9 honest whales, wealth mining) or `3.75e8 BTH` (honest cohorts, egalitarian mining) in capitalized downgrade charges.

**5. Size fees are irrelevant.** Under the consensus floor the whole population pays about 0.003–0.01 BTH in size fees over 20 years (about 1–2 BTH at 1000x). The relay minimum changes nothing. The only fee that moves value is demurrage, covered in 2 and 3.

## Validation of the step aggregation

The main runs process blocks in steps of 720 (`--step-blocks`). `--validate-days 120` runs the first 120 days of epoch 1, where the lottery share is 10% and demurrage is on, both exactly (one step per block) and at 720:

| Seed | Scenario | Gini exact / 720 | Lottery paid exact / 720 (BTH) | Largest cohort lottery-share gap |
|---|---|---|---|---|
| 1696 | wealth, honest | 0.9321 / 0.9323 | 5.366e6 / 5.377e6 | 0.63 pp |
| 1696 | egalitarian, honest | 0.3197 / 0.3220 | 5.934e6 / 6.048e6 | 0.68 pp |
| 2 | wealth, honest | 0.9321 / 0.9312 | 5.383e6 / 5.421e6 | 1.13 pp |
| 2 | egalitarian, honest | 0.3221 / 0.3194 | 5.846e6 / 5.933e6 | 0.44 pp |
| 3 | wealth, honest | 0.9341 / 0.9330 | 5.400e6 / 5.363e6 | 0.45 pp |
| 3 | egalitarian, honest | 0.3136 / 0.3236 | 6.154e6 / 5.864e6 | 0.34 pp |

Emission is identical in both modes (5.184e7 BTH). Gini agrees within 0.010, and lottery shares agree within 1.2 pp. Lottery paid differs by up to 5%, all of it the 80% of demurrage that feeds the pool. Demurrage depends on when the Poisson transactions fall, and it varies about as much between seeds in the same mode (exact-mode wealth: 2.28e5 / 2.48e5 / 2.71e5 BTH). The optimal-decoy runs show the same agreement. The aggregation error is far below the 0.05 bar and the effects above.

## Reproduce

```bash
cargo build --release -p bth-cluster-tax --features cli
B=target/release/cluster-tax-sim
# This record's published numbers use #1790's candidate rule. Since #1808 the
# default is the node's rule (--candidate-rule node); pass 1790 to reproduce.
R="--candidate-rule 1790"
$B m2-production $R                                  # 20 yr, snapshots 10/20, both mining models, both whales, seed 1696
$B m2-production $R --fee-model consensus-relay
$B m2-production $R --seed 2 ; $B m2-production $R --seed 3
$B m2-production $R --validate-days 120 [--seed N]   # exact vs aggregated
$B m2-production $R --horizon-years 10 --snapshot-years 1,2,3,4,5,6,7,8,10 --whale honest
$B m2-production $R --tx-scale {100,1000} --mining {wealth,egalitarian} --whale honest [--seed N]
# node-rule numbers (the correction table)
$B m2-production --tx-scale {1,100,1000} --mining {wealth,egalitarian} --whale honest [--seed N]
# legacy comparison
$B m2-cumulative --horizon-years {10,20} --fee-model {legacy,consensus}
```

The runs above were made at `b3404acf` plus this change. After merging `c9190d8b` (#1751 emission-model changes), seed 1696 wealth/honest and egalitarian/optimal-decoy reproduce exactly at 10 and 20 years. A 20-year pair (on and off) takes about 4 minutes. `--mining` and `--whale` take `wealth|egalitarian|both` and `honest|optimal-decoy|both`; `--candidate-rule` takes `node|1790`. Determinism is covered by a unit test, and `baseline_reproduces_1790_bit_for_bit` pins `--candidate-rule 1790` to the #1790 harness.

## Approximations, and which way they lean

The module doc in `m2_production.rs` lists them in full. Most lean in the mechanism's favour. The last two (transaction density, and consolidation against the 720-block maturity) do not always, so the density table above tests them directly. The mechanism fails at every density from 1x to 1000x:

- **Genesis endowment in single clusters** (no pre-mine exists on the real chain). This gives whales the highest possible starting factor. *Favours the mechanism.*
- **Wallets consolidate everything on every spend.** Merged tags fall below the inputs' centroid, and the node charges that gap as a #925 downgrade. A coin-selecting wallet that never moves tainted coins pays less (the parker escape). *Favours the mechanism* (more demurrage collected).
- **Thin decoy universe (mooted by #1686).** The whale's decoys are the other agents' positions; a real chain has millions of background outputs. Under pre-10.0.0 `ring_centroid_implied_factor` that thin pool was a lower bound on dilution; under protocol 10.0.0's `amount_matched_ring_floor_factor`, even an unbounded supply of background decoys (including same-amount decoys) cannot lower the floor below the real input's wealth.
- **Honest decoys of different amounts are ignored at consensus (#1686)**, and decoys are assumed no older than the real input, so the age clock is the real input's.
- **Step aggregation** (validated above). Payouts are spread over the owner's eligible outputs by count.
- **Tag-mass union.** Mass below 1e-6 of a position is dropped once the union passes 4,096 clusters. *Lowers the floor slightly.*
- **No lottery farming.** No agent splits to farm tickets. #1682's historical #1761 stationary expected-value/candidate-window study found profitable splitting under its modeled fee/cap rules, suggesting farming would concentrate the lottery further. It did not execute stateful production economics; current quantitative profit rates need production-mode re-run ([evidence ledger](ct-compatible-lottery-selection.md#evidence-and-claim-reconciliation)). *Favours the mechanism.*
- **Payments go to recipients in proportion to spending flow**, so they move no wealth in expectation but add noise.
- **Low transaction density (#1790 rule).** At the M2 rates there are about 0.002 transactions per block, so about 99.6% of the window's non-payout outputs are coinbases and the lottery follows hashpower. A busier chain would draw more of the window from transaction outputs. *Direction depends on the mining model.* Under wealth mining, low density leans against the lottery leg: at 1000x the mechanism's ΔGini rises to +0.010 / +0.019 (10 / 20 yr), still FAIL. Under egalitarian mining it leans in the mechanism's favour: at 100x and 1000x the mechanism's ΔGini falls to −0.08 to −0.15. At any density above about 100x it also removes the demurrage leg, because the 5%-per-hop wallet decay strips endowment tags before demurrage starts. *That part leans against the mechanism.*
- **Full consolidation against the 720-block maturity** (#1790's rule only). Every spend consumes all of the agent's coins, so an agent that spends more often than every 720 blocks seldom holds a mature output and gets almost no tickets. At 1x only merchants come close (one spend per about 17,000 blocks, against a 10,000-block window). At 100x and above it moves the lottery away from all frequent spenders. A coin-selecting wallet that leaves received outputs alone would keep more tickets. *Against the mechanism under egalitarian mining*, because the rare spenders it favours are the whales. *Slightly in its favour under wealth mining*, where it moves tickets from whales to middle holders.

## What this does not decide

- Whether to add a redistribution source (for example, weighting the draw against hashpower, a lottery share not proportional to output count, or a real per-output floor), or to restate the M2 criterion: **#1727**.
- Splitting to farm the lottery: #1682. Decoy dilution of the floor: #1686 (closed in protocol 10.0.0 by `amount_matched_ring_floor_factor`; re-run here for #2016). Dropping tags in one transaction: #1687 (retained-weight floor + input import floor in protocol 10.0.0; settlements and same-amount-decoy drops remain priced at the undiluted ring floor). The epoch-0 holiday: #1685 (exit charges priced at 200 bps from block 1 in protocol 10.0.0, active in the re-run tables above).
- No node or consensus code changed. The only non-sim change is a drift test in `botho/src/monetary.rs` that pins the new `cluster_tax::mainnet_monetary_policy` mirror to the node's policy.
