# ADR 0015: The Ring Floor — Amount-Matched Max per Input Now, Max over the Ring under Confidential Amounts

**Status**: Accepted for protocol 10.0.0 (operator ruling 2026-11-10, recorded on #1686). The CT-era mixed-input specification and technical evaluation are recorded below ([#2052](https://github.com/botho-project/botho/issues/2052)); final policy ratification remains under [#902](https://github.com/botho-project/botho/issues/902) / [#1306](https://github.com/botho-project/botho/issues/1306) and implementation/activation remain gated under [#1307](https://github.com/botho-project/botho/issues/1307) / [#904](https://github.com/botho-project/botho/issues/904).
**Date**: 2026-11-10 (updated 2026-12-23 for [#2052](https://github.com/botho-project/botho/issues/2052))
**Decision Makers**: Operator
**Related**: issues [#1686](https://github.com/botho-project/botho/issues/1686) (this decision), [#2052](https://github.com/botho-project/botho/issues/2052) (CT mixed-input holding-charge floor specification), [#1687](https://github.com/botho-project/botho/issues/1687) (shared spend-candidate selection, PR #2000), [#2001](https://github.com/botho-project/botho/issues/2001) (wallets compute the consensus floor), [#902](https://github.com/botho-project/botho/issues/902) (confidential amounts), [#1306](https://github.com/botho-project/botho/issues/1306) (CT origin/circulation economics), [#1307](https://github.com/botho-project/botho/issues/1307) (combined CT proof), [#925](https://github.com/botho-project/botho/issues/925) (downgrade charge), [#1757](https://github.com/botho-project/botho/issues/1757) (production decoy routes), epic [#1683](https://github.com/botho-project/botho/issues/1683); [ADR 0006](0006-pq-architecture-ratification.md) (CT is the target), [ADR 0009](0009-confidential-amounts-economics.md) (CT economics); `docs/design/ct-transaction-contract.md` §2–§4, `docs/research/ring-floor-dilution-sweep.md`, `docs/research/ct-mixed-input-fees.md`, `docs/research/ct-privacy-progressivity.md`, `docs/research/ct-mixed-invoice-access.md`

## Context

A spend's demurrage factor is `max(claimed, ring floor, import floor)`. The
claimed factor comes from the spender's own output tags, so the **ring floor**
is what stops a wealthy spender from declaring background outputs and paying
nothing: it is the floor under the #925 downgrade charge.

Through protocol 9.x the ring floor was `ring_centroid_implied_factor`: the
value-weighted mean of cluster wealth over every member of every ring of the
transaction, pooled. The spender chooses the decoys, so padding a ring with
high-value background decoys diluted it. For a coin from a 10M-BTH cluster in
a ring of 20, the floor fell from 5.745× to 4162 (1000 BTH coin, 2000-BTH
decoys), 1441 (10 BTH coin) or 1000, which is 1×, (1 BTH coin, 100k-BTH decoys).
The attacker pays only for the split.

The dilution sweep (`docs/research/ring-floor-dilution-sweep.md`, PR #1995)
compared the mean, the amount-matched mean and max, the max over the ring, and
several quantiles on dilution, honest over-charge, privacy and compatibility
with confidential amounts (CT). Only the two max-type rules passed the #1686
bar of collecting at least 95% of the undiluted charge in every cell. Of
those, only the amount-matched max had no honest over-charge.

## Decision

### Now (public amounts, protocol 10.0.0)

1. **Per input, the max over amount-matched members.** With public amounts the
   spent member is one of the ring members whose amount equals the input's
   `pseudo_output_amount`: C3 (`verify_ring_members`) rejects an input whose
   pseudo-output amount matches no member, and the balance proof ties it to the
   real member. The input's floor wealth is the **largest** effective cluster
   wealth among those members. A member with a different amount is provably a
   decoy and is ignored. A same-amount decoy can only raise the floor.
2. **Across inputs, value-weighted by `pseudo_output_amount`.** The per-input
   floor wealths are averaged with the pseudo-output amounts as weights, and
   the curve is applied once. This is the same way the claimed side is
   computed (output wealth averaged by output value, then the curve), so an
   honest multi-input blend is compared like for like.
3. **One shared selection.** The candidate set is
   `bth_cluster_tax::amount_matched`, the same selection the #1687 rules (the
   import floor read from the inputs, and the retained-weight floor) use, so
   every rule agrees on which members can be the spent coin.
4. **One shared kernel.** `bth_cluster_tax::amount_matched_ring_floor_factor`
   (`cluster-tax/src/ring_floor.rs`) is the only implementation. The node calls
   it through `ValidationReads::ring_floored_factor_for_tx`, so block
   application, SCP value validation, the block builder and mempool admission
   run the same code. The simulations call it through
   `fee_floor_inputs::resolve_fee_floor_at`. Wallets call it to estimate the
   consensus floor (#2001). Its inputs are each ring member's amount and
   effective wealth, both public.

Measured (sweep re-run against the production kernel): 100% of the undiluted
charge in every dilution cell, including decoys of the coin's own amount; 0%
honest false positives on all three production decoy routes (1.1% if 25% of
amounts are round); 0% on honest two-input class blends. It reads only what
public amounts already reveal: the real input is the only member with its
amount in 99–100% of rings.

### Under confidential amounts (successor, not yet buildable)

Under CT neither member amounts nor `pseudo_output_amount` are public, so rule
(1) and the weights in rule (2) cannot be computed. The successor is:

1. **Per input, the max implied factor over the whole ring.** It is value-free
   and dilution-proof: the real member is in the ring, so the floor is at least
   its factor whatever the decoys are. The sweep measured 100% collection in
   every cell. This is the order-statistic move `ct-economics-gadgets.md` §5.3
   already proposed, with the max chosen because every lower quantile collects
   0% against a spender who picks 19 of 20 members.
2. **A production wallet filter that drops wealthier decoys.** Without it, the
   max over-charges every honest spend whose ring holds a decoy wealthier than
   the real input. That is 54.5% of honest spends at 5% wealthy outputs, about
   the same as the pre-10.0.0 mean. The wallet redraws any decoy whose implied
   factor exceeds the real input's. The sweep measured the cost: about 5% of a
   background spender's draws and 0.8% of a whale's. The max-factor
   adversary's identification rate stays at the uniform 5% for background
   spenders but rises from 80% to 93% for whales, whose ring max is usually
   already the real input. `select_decoys_cluster_aware`
   (`botho/src/decoy_selection.rs`) implements a two-sided version of this
   band and has no production caller; the successor needs the one-sided form
   wired into every production route (#1757: node, CLI, web).

## CT-era mixed-input specification and evaluation ([#2052](https://github.com/botho-project/botho/issues/2052))

1. **Provenance wealth under CT (formerly Open Question 2 — resolved at the origin layer by [#902](https://github.com/botho-project/botho/issues/902#issuecomment-4986600535)).**
   Ratified D2 (**EpochOrigin**) replaces hidden holder cluster wealth with authenticated cumulative **gross publicly authorized issuance** `W(c, h)` per 41-byte origin `c = kind:u8 || domain:32 || epoch:u64LE` (`K = 17,280` blocks, origin base floor `F = 1500`) through parent height `h - 1`. At spend height `h`, a validator resolves each of the 20 distinct mature ring members of input `i` from the accepted parent ledger, computes `B(c, h) = max(1500, ClusterFactorCurve::default_params().factor(W(c, h)))`, derives each member's implied factor `f(tags_{i,m}, h) = 1000 + floor(sum_c weight[c] * (B(c, h) - 1000) / 1_000_000)`, and takes the value-free whole-ring maxima `f_i = max_m f(tags_{i,m}, h)` and `a_i = max_m (h - creation_height_{i,m})`, alongside output floor `g = min_j f(tags_out_j, h)` and height-derived split rates `r_hold = MonetaryPolicy::demurrage_rate_bps(h)`, `r_exit = MonetaryPolicy::exit_pricing_rate_bps(h)`.

2. **Comparing mixed-input combination rules on identical inputs (formerly Open Question 1).**
   Reproducible integer examples (`cargo test --locked -p botho --test ct1_spec_vectors` and `docs/research/ct-mixed-input-fees.md`) evaluate one domestic EpochOrigin class (`W = 10,000,000 BTH`, `f_dom = 5745`) and background (`f_bg = 1000`) at age `H = 31,536,000` blocks (`5` reference years), `r_hold = r_exit = 200` bps, and background outputs (`g = 1000`), using Protocol 9's exact single-floor rational kernel (`bth_cluster_tax::demurrage_charge`). Holding the charge principal fixed at `output_sum = 0.9 * sum(v_i)` isolates the factor-aggregation rule (values in picocredits; `1 BTH = 10^12`):

   | Domestic / background BTH | Protocol 9 diluted ring (`19 x 100k` bg decoys) | Protocol 10 (`curve` over weighted wealth) | Hidden exact factor weights | Public binary-bucket weights | Declared class split | Equal weights (unweighted) | Pooled maximum (`max_i f_i`) |
   |---|---:|---:|---:|---:|---:|---:|---:|
   | 10 / 0 (single input) | 5760000000 | 854100000000 | 854100000000 | 854100000000 | 854100000000 | 854100000000 | 854100000000 |
   | 5 / 5 (equal values) | 2160000000 | 831420000000 | 426960000000 | 426960000000 | 426960000000 | 426960000000 | 854100000000 |
   | 1 / 9 (small wealthy) | 0 | 736740000000 | 85320000000 | 50220000000 | 85320000000 | 426960000000 | 854100000000 |
   | 9 / 1 (large wealthy) | 5220000000 | 851040000000 | 768600000000 | 803700000000 | 768600000000 | 426960000000 | 854100000000 |
   | 5 / 7 (same `2^42` bucket) | 2592000000 | 990144000000 | 427032000000 | 512352000000 | 427032000000 | 512352000000 | 1024920000000 |

   Reversing the input order (e.g. `9 BTH` background followed by `1 BTH` domestic) leaves every column unchanged. Notice the structural difference between **Protocol 10** and **any linear factor blend**: Protocol 10 averages *wealths* before applying the concave `log2`/LUT curve (`curve(5M BTH) = 5619` on `5 / 5`), whereas EpochOrigin assigns each ring a public factor `f_i` first (`(5745 + 1000) / 2 = 3372` on `5 / 5`). Even exact hidden input weights therefore do not reproduce Protocol 10's wealth-domain curve.

3. **Why four confidential alternatives fail technical acceptance:**
   - **Pooled maximum across inputs (`max_i f_i`):** Publicly computable with zero extra circuit gates and zero wire metadata beyond ring factors, but overcharges 100% of mixed-class spends (`10.01x` overcharge on `1 / 9`) and prevented the 51-BTH two-epoch wallet portfolio from funding a 50-BTH invoice (`2.149267 BTH` required fee in `docs/research/ct-mixed-invoice-access.md`).
   - **Equal weights (`floor(sum_i f_i / n)`):** Publicly computable with zero wire disclosure, but overcharges `1 / 9` by `5.00x` (`426,960,000,000` vs `85,320,000,000`) and **fails dilution resistance against dust-input stuffing**: a spender moving `10,000 BTH` at `f = 5745` who attaches `15` self-owned `1,000,000`-picocredit background dust inputs lowers the unweighted factor to `floor((5745 + 15 * 1000) / 16) = 1296`, cutting the gross-input reset charge from `949.0 BTH` (`949,000,000,000,000`) to `59.200000088800 BTH` (`6.24%` collected, failing the #1686 `>= 95%` collection bar).
   - **Public binary-bucket weights (`w_i = 2^floor(log2 v_i)`):** Publishes a factor-of-two interval for every input amount directly on wire (even when the holding/reset charge is zero), requires per-input bucket range constraints, and still errs in both directions (`50,220,000,000` on `1 / 9`; equal weights `512,352,000,000` on unequal `5 / 7`).
   - **Declared per-class value split:** Achieves zero charge error relative to hidden factor weights, **but publishes the exact integer ratio `v_1 : v_2` in plaintext** whenever two inputs belong to distinct visible classes (`1:9`, `1:1`, `9:1`, `5:7`), disclosing `100%` of mix entropy (`4.25` bits on 19 shares; `9.96` bits on 999 shares in `docs/research/ct-privacy-progressivity.md`) for no accuracy advantage over proving per-input charges in zero knowledge.

4. **Recommended technical rule for [#1307](https://github.com/botho-project/botho/issues/1307) — Per-input committed exact charge sum (`D_total = sum_i d_i`, `fee = B + Q_s(D_total)`):**
   Rather than computing an in-circuit variable-denominator factor average `floor(sum(v_i * f_i) / sum(v_i))` (which adds nonlinear variable products and conflates inputs of different ages `a_i`), each input `i` is priced on its own committed principal `v_i` (opened in pseudo-output `P_i = v_i * H + z_i * G`) using **Protocol 9's exact single-floor rational kernel** and **Protocol 10's height-derived split rates** `(r_hold(h), r_exit(h))` against public `(f_i, a_i, g)`:
   - `d_i = max(D_exact(v_i, f_i, a_i, r_hold(h), Y), reset_exact(v_i, f_i, g, H, r_exit(h), Y))`
   - `D_total = sum_{i=0}^{n-1} d_i` (in `[0, 16 * (2^64 - 1)]`, `< 2^68`), quantized once as `fee = B + Q_s(D_total)` (recommended `s = 2`).
   - **Charge accuracy:** Weights each input's holding and reset rate by its exact hidden amount `v_i` and its own ring age `a_i`, differing from a pooled exact-weight factor charge on `sum v_i` (at equal ages) by at most `n` picocredits of floor rounding and resisting 16-input dust-stuffing (`100%` of the `949.0 BTH` whale charge preserved).
   - **Amount privacy (observer inference):** Publishes no per-input buckets or class ratios. From public `(B, fee, f_i, a_i, g)`, a chain observer computes `q = fee - B` and exact preimage `[L, H_hi] = Q_s^{-1}(q)`, learning only `L <= sum_i d_i(v_i) <= H_hi`. On the two-input fixture (`f_1 = 5745, f_2 = 1000, g = 1000, B = 0.5 BTH, s = 2`), `5 / 5` and `5 / 7` produce the exact same fee (`1,049,755,813,888` picocredits; `v_dom in [4.344750900074, 5.793001200094] BTH`, `v_bg` unconstrained by `Q_2`), `9 / 1` and `10 / 0` share the same `Q_2` surcharge (`1,099,511,627,776` picocredits; `v_dom in [8.689501800137, 11.586002400179] BTH`), and `1 / 9` and reversed `9_bg / 1_dom` both pay `603,079,215,104` picocredits (`v_dom in [0.724125150022, 1.086187725026] BTH`). On a known 10-BTH 2-input total (`ct-privacy-progressivity.md`), `s = 2` discloses `2.72 / 4.25` bits (`19` shares) or `3.09 / 9.96` bits (`999` shares), reducible to `1.28` bits if #1306 adopts coarse price bands.
   - **Proof cost:** Because `(f_i, a_i, g, r_hold, r_exit, Y, H)` are public constants per input, the R1CS relation needs only constant-divisor Euclidean divisions (`1,562 * n + 64 * m + 136` multipliers and `3,140 * n + 129 * m + 275` constraints in general form: `26,152` multipliers and `1,377` arithmetic proof bytes at `16/16` in `scripts/research/ct-demurrage/EXACT-RESOURCES.md`, or `3,336` multipliers under public-ratio specialization), well inside the `65,536`-multiplier and `32,768`-byte candidate caps.

5. **Remaining policy decisions owned by [#1306](https://github.com/botho-project/botho/issues/1306) and maintainer ratification ([#902](https://github.com/botho-project/botho/issues/902)):**
   - **Explicit maintainer sign-off required:** Accepting linear per-input EpochOrigin pricing (`sum_i d_i`) in place of Protocol 10's concave wealth-pooled curve; selecting the mixed-origin **output-tag propagation rule** (proportional output tags leak `100%` of hidden input ratios in `ct-mixed-invoice-access.md` even when the fee is constant, so mixed spends require a value-independent output-tag rule or priced deflation); calibrating decoy-filter supply after epoch close, base fee `B`, and `Q_s` vs coarse fee bands; and qualifying confidential outputs for Path C lottery draws. No consensus rule changes or activates without explicit maintainer ratification on #902 and engineering completion on #1307/#904.

## Consequences

**Positive**
- The #925 downgrade charge can no longer be diluted by choosing decoys.
- Wealthy decoys no longer over-charge honest spends: the sweep's honest
  false-positive rate drops from 54.3% (old mean, 5% wealthy outputs) to 0%.
  That 0% is measured against the spent coin's own undecayed class. It counts
  a charge for lowering the class below that as correct, so it does not mean
  honest spends pay no downgrade charge (see Negative).
- Relay, consensus, simulations and wallets share one kernel and one candidate
  selection.

**Negative**
- The floor is now the spent coin's own undecayed class. Every hop that lowers
  a wealthy coin's class therefore pays the #925 downgrade charge, including
  the wallet's normal 5% per-hop tag decay. At the current settlement horizon
  and rate the charge is 2.0% of value per 1× of class drop. Measured in
  `docs/research/bridge-import-calibration.md` §0 for a 5.448× flood coin
  (before → after #1686):
  - honest domestic spending, cumulative over 20 spends: 0.19% → 2.29%;
  - stock-wallet self-churn until the tag is pruned: 0.108% → 9.0%;
  - shedding through same-amount decoys (max-shed to 1×): 0.154% → 8.9%.

  This is intrinsic to an undiluted floor. Per-hop decay and deliberate
  shedding both lower the class one hop at a time, and the floor cannot tell
  them apart. Exempting the wallet's decay step would reopen the self-churn and
  shed paths, so any exemption would be a separate rule with its own analysis.
  The operator accepted this cost on 2026-11-10 (#1686): exempting per-hop decay would reopen the churn and shed paths, and deferring would leave decoy dilution open in 10.0.0.
- Consensus now depends on public amounts in one more place. ADR 0006 makes
  CT the target, so the rule has a known end of life; its CT-era successor
  (`D_total = sum_i d_i` over EpochOrigin ring maxima, specified above for
  [#2052](https://github.com/botho-project/botho/issues/2052)) still awaits
  [#902](https://github.com/botho-project/botho/issues/902) /
  [#1306](https://github.com/botho-project/botho/issues/1306) policy sign-off
  and [#1307](https://github.com/botho-project/botho/issues/1307) /
  [#904](https://github.com/botho-project/botho/issues/904) integration.
- A spender can raise their own floor by adding a same-amount decoy from a
  wealthier cluster. That costs only them, so it is not an attack.
- An honest spend whose ring by chance holds a same-amount decoy from a
  wealthier cluster is over-charged. The sweep measured 1.1% of spends when a
  quarter of amounts are round, and 0% otherwise.

**Neutral**
- `ring_centroid_implied_factor` stays in `bth-cluster-tax` for the
  simulations that study the old rule and for its Lean model; the node no
  longer calls it.
- Protocol version: part of the 10.0.0 batch, no separate bump.

## Alternatives Considered

- **Keep the value-weighted mean.** Fails the dilution bar (0% in the worst
  cell) and has the same honest false-positive rate as the max.
- **Amount-matched mean.** Loses 23.8% of the charge to decoys of the coin's
  own amount.
- **Max over the ring now.** Dilution-proof, but without the wallet filter its
  honest over-charge is the same as today's, and its cross-input composition
  is an open question. It is the CT-era plan, not the public-amount rule.
- **A median or high quantile.** Collects 0% in effectively every cell: 19
  attacker-chosen members of 20 defeat any order statistic below the max.
- **Wallet-side band only.** Not enforceable by consensus.
