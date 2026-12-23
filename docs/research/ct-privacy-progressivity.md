# What confidential fees reveal and who pays them

The confidential fee rule remains open. In this model households with more wealth can pay a
higher fee rate for the same purchase and a lower rate when both spend the same
fraction of their balances. Both results occurred under the same candidate rule,
with the same initial relationship between wealth and coin origin. Publishing
the exact origin split bought no improvement in fee incidence over keeping the
weights private. It disclosed the entire split in the two-class example. In a separate native-fee
benchmark, none of twelve paired runs reduced the Gini coefficient by 0.05 at
both ten and twenty years.
[Mixed-input arithmetic](ct-mixed-input-fees.md) · [Open decision](https://github.com/botho-project/botho/issues/2052)

## Matched purchases

Each household pays 5 BTH from two inputs totaling 10 BTH. One ring has the
domestic origin factor 5745 and one has background factor 1000. Household
balances are 100 and 1,000 BTH. In the aligned scenario the smaller holders
fund an average 35% of each payment from domestic inputs and larger holders
fund 65%. Every mix from 5% through 95% occurs in both groups. All of these
quotes can fund the requested payment and positive change.

| Input aggregation | Fee / purchase, lower wealth | Fee / purchase, higher wealth | Difference, percentage points | Bits about origin share from public data |
|---|---:|---:|---:|---:|
| Wealth average, then protocol 10 curve | 30.92% | 31.90% | +0.98 | 0.49 |
| Factors weighted by hidden amounts | 18.09% | 24.81% | +6.72 | 2.72 |
| Factors weighted by public amount buckets | 18.21% | 24.87% | +6.66 | 2.95 |
| Factors weighted by declared class proportions | 18.09% | 24.81% | +6.72 | 4.25 |
| Equal weight per input | 21.00% | 21.00% | 0.00 | 0.00 |
| Maximum across inputs | 31.99% | 31.99% | 0.00 | 0.00 |
| Charge each input separately, then sum | 18.09% | 24.81% | +6.72 | 2.72 |
| Size fee alone | 10.00% | 10.00% | 0.00 | 0.00 |

All rows use the same proposed size fee and two-significant-bit surcharge.
The first row borrows the protocol 10 aggregation step. A deployed protocol 10
payment uses a different fee calculation and exposes its amounts. The separate
per-input row applies the charge before summing and rounding. Its figures
coincide with hidden factor weighting in this panel, where ages and output
factors agree. [Fee functions](../../scripts/research/ct-economics/incidence.rs) ·
[Full numerical results](../../scripts/research/ct-economics/incidence-summary.json)

With identical origin-share distributions in the two wealth groups, **every
matched fee difference was zero**. Exchanging their distributions reversed
every difference. In another control, both ring maxima were high even though
the underlying source shares still varied. Hidden weighting then cost 31.99%
of the purchase in both groups. At 100,000 BTH of origin pool issuance, down
from 10 million, its aligned gap fell from 6.72 to 3.59 points. These effects
depend on which funds households receive, the ring data used for pricing and
the age and origin factors of outputs. The model supplies no observed estimate
of the relationship between household wealth and any of those quantities.

The December 5 standalone wallet rehearsal supplies a separate reference point.
Twelve payments on the updated isolated committees actually settled with one
approval. Their four recipient amounts were 24, 124, 374 and 774 BTH plus one
picocredit each. The corresponding paid fees were 2.94%, 1.27%, 0.98% and
0.94% of the purchase. Each funding input was 50 BTH. These receipts qualify
the wallet on that controlled funding inventory. They provide no observations
of actual household wealth or typical purchase sizes. The manifest SHA-256 in
the wallet PR identifies the replayable packet.
[Wallet rehearsal and retained evidence](https://github.com/botho-project/botho/pull/2076)

## Disclosure from one included purchase

The two equally likely wealth cohorts together give a uniform distribution on
19 possible shares, or 4.25 bits of uncertainty. The table reports how much
that uncertainty falls on average after observing the paid fee and any required
class proportions or per-input buckets. For example, with hidden factor weights
the fee alone leaves **1.53 bits** of uncertainty. Eight different rounded
fees occurred. Three of the nineteen mixes had a fee unique to that mix.
The protocol 10 aggregation produced two fees and singled out zero mixes.
Declaring the split identified all nineteen. A fee can disclose some of a committed value even when its proof
reveals no additional information.

The main observer knows the total input value, counts, public ring maxima,
rates, age and output class. Other ledger history, real identities, voluntary
fee padding and repeated observations are outside the experiment. In the
wealth-curve row the weighted wealth and aggregate factor are assumed private.
The result measures additional disclosure conditional on the modeled public
context. Zero here only describes the measured variable within that context.

- With hidden weights and a known 10-BTH principal, removing surcharge rounding
  distinguished all 19 shares. Four significant bits revealed 4.04 bits of
  share information. Two significant bits revealed 2.72. In this panel
  rounding up also increased the size of the fee difference between cohorts.
- When the input principal was equally likely to be 8, 9, 10, 11 or 12 BTH,
  hidden weights revealed 1.95 bits if the observer did not know which size
  was used and 2.70 bits if they knew it. Public input buckets raised the
  unknown-size result to 2.69 bits. The exact split still revealed 4.25.
- Household wealth starts with one bit of uncertainty. Under aligned
  ownership, the rounded fee with hidden weights conveyed 0.23 bits about
  wealth for the fixed purchase. Independent ownership gave zero. These
  numbers measure cohort information under an assumed prior, never the
  probability of identifying a particular person.

The grid itself affects how often a fee uniquely identifies a share. We
repeated the same known-size purchase with 99 possible shares (one percentage
point apart) and 999 (one tenth of a point apart), each with a uniform prior.
All quotes remained funded.

| Public information about domestic share, bits | 19 shares | 99 shares | 999 shares |
|---|---:|---:|---:|
| Wealth average, then curve | 0.49 | 0.52 | 0.55 |
| Hidden factor weights | 2.72 | 3.02 | 3.09 |
| Public amount buckets | 2.95 | 3.21 | 3.26 |
| Declared proportions | 4.25 | 6.63 | 9.96 |

On the finest grid hidden weighting produced twenty distinct fees and singled
out four of the 999 shares. Publishing proportions singled out all 999. The
relative ranking persisted as the discretization changed. Run
`cargo test --release --locked -p botho --test ct_economics_simulation incidence::share_resolution -- --exact --nocapture`
to regenerate all twelve rows. [Outcome counts and six-decimal information measures](generated/ct-fee-incidence-resolution.txt)

## Payment size, input count and circulation

### Quoting the same public fee for several input mixes

On a 5 BTH purchase, grouping several fees into two price bands cut the
information the fee disclosed about the domestic input share from **3.09 to
1.28 bits**. Which price the wallet quoted within a band still mattered to
both households and the fee pool. The table uses two inputs totaling 10 BTH,
the 10-million-BTH origin pool and 999 possible mixes from 0.1% to 99.9%
domestic. Every purchase in this table could pay its fee and return change.

| Price charged | Fee as % of purchase, 100 BTH household | Fee as % of purchase, 1,000 BTH household | Higher minus lower, percentage points | Information about input share, bits | Change in total fees collected |
|---|---:|---:|---:|---:|---:|
| Original hidden-weight fee | 17.62% | 25.12% | +7.51 | 3.09 | 0.00% |
| Band minimum | 13.72% | 21.29% | +7.57 | 1.28 | −18.07% |
| Band mean | 18.29% | 24.13% | +5.84 | 1.28 | −0.75% |
| Band maximum | 22.19% | 28.28% | +6.09 | 1.28 | +18.09% |

For the same fraction of wealth spent, the comparison changes. With the band
mean, the 100 BTH group paid **18.29%** on a 5 BTH purchase and the 1,000 BTH
group paid **16.30%** on a 50 BTH purchase. At the smaller 100,000 BTH origin
pool, the gap on matched 5 BTH purchases also shrank to **0.81 points** with
the band mean and **0.08 points** with the band minimum. The assumed alignment
between wealth and the origin of funds is present in all three comparisons.

The funding constraint shows up on small purchases. The next panel gives
each wallet two inputs totaling twice the recipient amount and requires
positive change. The 5,994 cases cover 999 mixes for each of six purchases
of 0.50, 0.525, 0.55, 0.625, 0.75 and 1 BTH. The two-input size fee alone
is 0.50 BTH.

| Price charged | Cases that could pay | Previously fundable cases lost | Newly fundable cases | Change in total fees collected |
|---|---:|---:|---:|---:|
| Original hidden-weight fee | 3,368 | 0 | 0 | 0.00% |
| Band minimum | 3,498 | 0 | 130 | −2.84% |
| Band mean | 2,030 | 1,338 | 0 | −32.39% |
| Band maximum | 1,212 | 2,156 | 0 | −67.67% |

Charging the band minimum preserves every previously affordable purchase for
a given input set because it can only lower the fee. Lower fees also change
the proceeds available for awards and burning. With the band maximum, fewer
near-limit purchases could settle, so total revenue in that panel fell even
though individual quotes could only rise. A wallet able to select additional
funds would face a different input count, fee and change amount.

Lowering the fixed size fee while keeping the same surcharge bands changes
how many of the 5,994 small purchases can settle. The base fees in this table
are totals for both inputs.

| Fixed size fee | Original hidden-weight fee | Band minimum | Band mean | Band maximum |
|---|---:|---:|---:|---:|
| 0.50 BTH | 3,368 | 3,498 | 2,030 | 1,212 |
| 0.25 BTH | 5,994 | 5,994 | 4,032 | 2,564 |
| 0.05 BTH | 5,994 | 5,994 | 5,994 | 4,032 |

Under the original hidden-weight schedule, cutting the base from 0.50 to
0.25 BTH raised gross fees collected per attempted purchase from 0.324429
to 0.324923 BTH because all 5,994 purchases could now settle. At a 0.05 BTH
base, the band minimum charged the smaller group 12.98% of purchase value and
the larger group 15.08%. The band mean charged 35.09% and 54.85%. Both
schedules disclosed 1.28 bits about the input share under the six-size prior
with purchase size hidden. The model holds demand and inventory fixed.
Estimating the cost of block capacity and how households change their
purchases with fees would require separate measurements.

**How the bands were fitted.** The earlier 19 mixes at a 5 BTH purchase
produced eight distinct fees. For one through eight prices, the simulation
tested all 128 ways to group adjacent fees. At each price count it kept the
grouping with the least total upward adjustment if everyone paid their band's
maximum. It reused those boundaries for the minimum and mean experiments.
Each mean weights the underlying mixes equally and rounds to the nearest
picocredit. The two fitted mean prices were approximately 0.839 and
1.393 BTH. The schedule uses the original fee for values outside the fitted
intervals. On the finer grid, 36 of 999 mixes fell outside the intervals.
They produced ten other observable prices. This accounts for the increase
from 0.98 bits in the 19-mix calibration to 1.28 bits on the finer grid.
On that finer grid the information about the wealth cohort fell from 0.27
to 0.20 bits under the assumed relationship between wealth and funding.
[Exact price bands](generated/ct-fee-schedule-bands.csv)

Both cohorts have equal prior probability. On the finer grid the probability
of each mix is proportional to its domestic share for the larger holders and
its background share for the smaller holders. With identical mix distributions,
the groups pay identical rates on matched purchases. The disclosure figures
condition on a funded purchase and the observer's knowledge of the input total
and other public pricing terms. The results file also covers four purchase
sizes pooled with the size hidden from the observer. Gross fees include a zero
contribution from each unfunded case. Household net costs depend on who
receives awards. These schedules assume the public fee and any public fee
split can be derived from the final price. The study uses synthetic inventories
and fee quotes. A consensus proof and wallet acceptance test would be needed
for a chosen schedule. [All 192 comparisons](generated/ct-fee-schedule-results.csv)

### How the fee scales with a purchase

![Household fees by purchase size and the fee gap after repeated exchanges](generated/ct-fee-incidence.png)

The left panel compares fees as a percentage of the recipient amount. In the
right panel each point averages twelve seeded runs and shading spans their
minimum and maximum. The plotted quotes use hidden factor weights.

- **Base fee and wealth.** When both households spend 5% of their wealth,
  the small household pays 5 BTH and the large one pays 50 BTH. Their fee
  rates are **18.09% and 15.91%**. The size fee alone contributes ten points
  to the small purchase and one point to the large one. Halving its
  per-input unit from 0.25 to 0.125 BTH gives rates of **13.09% and 15.41%**
  on the same payments. This sensitivity omits the operational cost of
  processing payments and any change in demand.
- **Affordability.** No modeled 1-BTH input portfolio could fund a 0.5-BTH
  purchase with the positive holding/reset charge and size fee. At 10 BTH,
  increasing the input count from two to eight raised both cohorts' fee
  rates by 30 percentage points. Sixteen inputs could fund 98.42% of
  attempted purchases in the lower-wealth cohort and 80.53% in the higher
  cohort. Dropped quotes remain in the funding denominators. Fee statistics
  and information measures use included payments only. The JSON separately
  counts exact-spend quotes that would consume the change and require a
  single-output payment.
- **Turnover.** In a closed inventory of 380 households, the aligned
  6.72-point matched fee gap fell to **0.42 points** after 52 rounds when
  each household exchanged 10 BTH per round (seed range 0.08 to 0.67).
  When each exchanged 10% of its holdings, it fell to **0.03 points**
  (−0.21 to 0.24). The analytical expectations were 0.35 and 0.03.
  This model isolates movement of intact lots between households with
  unchanged balances. New issuance to particular owners, blends of tags,
  fee deductions, changing balances and redistribution could all change
  the path.

## Who receives the fees

For one funded purchase per household, the Rust fee splitter sends 80% of
each fee to the pool and burns the rest. Suppose each household also sells
the same amount it bought within its cohort. Cohort-level trade then balances.
We credited two alternative expected distributions of the entire fee pool
and measured fees less payouts as a share of opening wealth. The accounting
checks that both cohorts' net payments sum exactly to the amount burned.

For the 5%-of-wealth purchase with hidden weights, the pool received 1,346.41
BTH and 336.60 BTH was burned across the 380 households. **The smaller
households would need 10.49% of the pool for the two cohorts to bear the
same net rate.** Equal numbers of eligible records per household would give
the smaller cohort 50%. Records proportional to wealth would give it 9.09%.
Under the first assumption the smaller cohort gains 2.64% of its opening
wealth after paying fees and the larger cohort pays 0.44%. Under the second
assumption the smaller cohort pays 0.26% and the larger cohort pays 0.15%. With both cohorts
buying 5 BTH, the break-even share moves to 50.44%.

This calculation isolates payout ownership. It assumes eventual full payout,
one fee per modeled block, zero starting reserve and zero emissions. The
credited shares are expectations. Eligibility, the payout cap, delayed
collection, and the number of records held by real households need separate
measurement. [Fee pool and burn split](../../botho/src/consensus/lottery.rs) ·
[Net results for all eight rules](../../scripts/research/ct-economics/incidence-summary.json)

## Wealth concentration over twenty simulated years

We reran the repository's native-fee M2 experiment at source revision
`49b3aa75`. For each paired run, the same 140 agents
ran with the mechanism enabled and with fees burned, demurrage disabled and
the lottery share removed. The difference is the Gini coefficient with the
mechanism off minus the coefficient with it on. A positive value means the
mechanism reduced concentration. The study's design benchmark is a reduction
greater than 0.05.

The initial comparisons used seeds 1696, 2 and 3 under both mining
distributions. After one equal-mining run crossed the benchmark at year 20,
we selected six new consecutive seeds, 2052 through 2057, for that same
configuration. The rows show means of the CLI's four-decimal paired effects.

| Mining assumption | Seeds | Mean reduction at year 10 | Mean reduction at year 20 | Runs above 0.05 at both years |
|---|---:|---:|---:|---:|
| Proportional to wealth | 3 | +0.0012 | -0.0009 | 0/3 |
| Equal mining power, original seeds | 3 | +0.0126 | +0.0268 | 0/3 |
| Equal mining power, fresh seeds | 6 | +0.0104 | +0.0106 | 0/6 |

The largest original result was +0.0618 under equal mining at year 20, after
+0.0365 at year 10 for that seed. None of the six fresh equal-mining runs
crossed 0.05 at year 20. Their year-20 effects spanned -0.0116 to
+0.0452. Across both mining assumptions, none of the twelve paired runs
cleared the benchmark at both horizons. In every snapshot the model reported
100.0% of the richest decile’s value priced below a 1.5× factor.

The experiment uses ordinary wallets, the node's eligibility rule, the
baseline transaction rate, five-second blocks and 720-block aggregation.
It includes mining, fee collection and lottery payouts. Its genesis wealth
ladder, mining shares, consolidation behavior and transaction rates are
assumed. The native M2 fee model has a different fee schedule from the
confidential candidates in the household study. The two experiments answer
different questions. [M2 assumptions and benchmark](m2-production-verdicts.md) ·
[All twenty-four snapshot rows](generated/ct-fee-incidence-m2.txt)

To replay this longer run, build the simulator and collect its summary tables.
The `target/release` path assumes Cargo's default target directory.

```sh
cargo build --locked --release -p bth-cluster-tax --features cli --bin cluster-tax-sim
for seed in 1696 2 3 2052 2053 2054 2055 2056 2057
do
  mining=both
  if [ "$seed" -ge 2052 ]; then mining=egalitarian; fi
  target/release/cluster-tax-sim m2-production --seed "$seed" --whale honest \
    --candidate-rule node --mining "$mining" --tx-scale 1 --horizon-years 20 \
    --snapshot-years 10,20 > "/tmp/ct-incidence-m2-$seed.log" || exit 1
  sed -n '/^SUMMARY /,$p' "/tmp/ct-incidence-m2-$seed.log"
done > /tmp/ct-fee-incidence-m2.txt
diff -u docs/research/generated/ct-fee-incidence-m2.txt /tmp/ct-fee-incidence-m2.txt
```

## Evidence needed for a fee decision

Three quantities changed the answer in these runs. They were the association
between household wealth and the origin of spendable funds, the size and input
count of ordinary purchases, and each cohort's share of eligible payout
records. They can be varied independently in controlled wallet workloads. An
acceptance decision also needs explicit limits for small-payment affordability
and disclosure from a single fee. Neither limit has been set for these
confidential alternatives. The native Gini benchmark measures a separate
long-run outcome. [Economics qualification](https://github.com/botho-project/botho/issues/1306) ·
[Confidential specification decision](https://github.com/botho-project/botho/issues/902)

## Reproduction and assumptions

The exact catalogue covers 114,912 quotes across eight charging rules or
controls, nineteen domestic shares, seven principals, three input counts,
two ring arrangements, two pool sizes, three rate/output settings and three
rounding choices. Quotes reused across assumptions are paired observations.
They are synthetic and carry no sampling frequencies from a live network.

The Rust generator uses the earlier integer comparison to compute per-ring
maxima and aggregation. Each class is split evenly over half the inputs. The
wealth-curve fixture assigns the same numerical value to effective cluster
wealth as the origin fixture assigns to cumulative issuance. The production
holding/reset kernel charges on gross input principal for this comparison.
The size fee is 0.25 BTH times the larger input or output count. The surcharge
rounds up to the specified number of significant binary digits. The headline
uses the five-year settlement horizon, 200 basis points for both annual rates,
and a background output factor. The early-life controls use 20-block-old inputs and zero holding accrual.
With exit pricing at 200 basis points, settling to background reproduces the
headline costs. With a high output factor, the holding/reset surcharge is zero
and the size fee alone remains.
The quoted transaction requires a recipient output and positive change.
Authentication, proof cost, wallet selection, additional dust rules and actual
ledger inclusion are outside this model. [Production charge](../../cluster-tax/src/demurrage.rs) ·
[Origin and rounding reference](../../scripts/research/ct-economics/reference.rs)

For the aligned prior, domestic share is `5i%` with `i = 1…19`. Its mass is
`i/190` for richer households and `(20−i)/190` for smaller households.
Each household cohort is equally likely. Each circulation run has 190 owners
per cohort. Each smaller owner has ten 10-BTH lots and each larger owner has
100. Initial lots within an owner have the same mix. Owners simultaneously
exchange a uniform sample of their lots in a common shuffled pool, retaining
their inventory counts. Each checkpoint prices a uniformly selected lot per
owner. Seeds are 2052 through 2063. Every checkpoint conserves inventory by
origin share. In expectation the gap scales by 0.945 or 0.90 per round for
the two exchange schedules. [Circulation code](../../scripts/research/ct-economics/incidence_circulation.py) ·
[Statistics and controls](../../scripts/research/ct-economics/incidence_summary.py)

From the repository root, run the following commands. The summary replay used
CPython 3.11 and 3.14 on macOS ARM64. An emulated Linux x86-64 container
independently recomputed the same JSON from the Rust catalogue with CPython
3.11. The catalogue SHA-256 is
`9411c081eb4555507cd602bbed9edfb214574ef22b30d46d6709f340a3c7cd58`.

```sh
export BOTHO_INCIDENCE_CSV="$(mktemp)"
cargo test --release --locked -p botho --test ct_economics_simulation incidence::export_incidence_catalogue -- --exact --ignored
python3 scripts/research/ct-economics/incidence_summary.py "$BOTHO_INCIDENCE_CSV" /tmp/incidence-summary.json --check-report docs/research/ct-privacy-progressivity.md
diff -u scripts/research/ct-economics/incidence-summary.json /tmp/incidence-summary.json
```

The price schedule replay adds 23,976 two-input quotes. The script cross-checks
all 266 overlapping values against the original catalogue, then calculates
funding, incidence, revenue and disclosure from the integer quotes. ARM64
macOS and Linux generated byte-identical fine-grid CSVs with SHA-256
`83eb0a32b9422278893ce19eeb19d6ffd9fde29dee0231bb2dab67df24c3ef60`.

```sh
workdir=$(mktemp -d)
export BOTHO_FEE_SCHEDULE_CSV="$workdir/fine.csv"
cargo test --release --locked -p botho --test ct_economics_simulation incidence::export_fee_schedule_quotes -- --exact --ignored
python3 scripts/research/ct-economics/fee_schedules.py "$BOTHO_INCIDENCE_CSV" "$BOTHO_FEE_SCHEDULE_CSV" "$workdir" --check-report docs/research/ct-privacy-progressivity.md
diff -u docs/research/generated/ct-fee-schedule-bands.csv "$workdir/ct-fee-schedule-bands.csv"
diff -u docs/research/generated/ct-fee-schedule-results.csv "$workdir/ct-fee-schedule-results.csv"
```

To redraw the figure with Matplotlib, run
`python3 scripts/research/ct-economics/incidence_plot.py /tmp/incidence-summary.json /tmp/incidence.png`.
