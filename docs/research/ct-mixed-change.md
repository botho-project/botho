# Paying for a shopping day with mixed-origin inputs and spendable change

Giving shoppers a one-approval payment that combines two receipts covered
more purchases when it weighted inputs by hidden amounts and assigned each
output equal shares of both origins. In the 2025 diary, coverage rose from
77.2% to 84.8% for the lower-balance group and from 76.1% to 84.1% for the
higher group. The lower group's gross fees took **1.63 times** the share of
opening balance paid by the higher group. A rule that published one of eight
origin-share bands covered the same purchases in each diary year and moved
less value between origins. Across all 192 main comparison settings,
with independent receipt ownership, the lower group paid a larger share in
each of the three diary years. The mixed rules are research proposals.
[Mixed-input decision](https://github.com/botho-project/botho/issues/2052)

## Which payments clear the fee ceiling?

Each group has an equal chance of holding the larger older receipt. The fee
ceiling is 10% of the invoice and the size unit is a hypothetical 0.025 BTH.
For this table, change can fund another payment at the next distinct reported
minute. The two coverage figures are weighted shares of attempted purchases,
lower group first. The burden ratio compares gross fees per unit of modeled
opening balance per buyer-day, including days with zero purchases.

| Input rule | Tags on merchant receipt and change | Purchases covered in 2025 | Lower / higher fee burden |
|---|---|---:|---:|
| Ordinary single-origin payments | Retain origin | 77.17% / 76.14% | 1.598× |
| Hidden amount weights | Equal | 84.77% / 84.05% | 1.634× |
| Public binary amount buckets | Equal | 84.77% / 84.05% | 1.635× |
| Equal input weights | Equal | 83.54% / 82.64% | 1.620× |
| Highest input factor | Equal | 77.29% / 76.17% | 1.646× |
| Each input pays its own reset charge | Equal | 84.70% / 83.96% | 1.652× |
| Hidden amount weights | Proportional to input amounts | 77.29% / 76.20% | 1.601× |

Resampling 826 whole respondents 999 times gave a middle 95% range of
**5.72–9.65 percentage points** for the lower group's coverage gain under
hidden weights and equal tags, and **6.30–9.59 points** for the higher group.
The estimated increase in the lower/higher burden ratio was 0.035, with a
range of −0.021 to +0.095. These intervals concern sampling variation under
the specified portfolios and availability assumptions. At the candidate
0.25 BTH size unit, the same rule covered only 13.74% / 18.01%, compared
with 11.64% / 15.66% under single-origin payments.

## What the output tags reveal and reassign

Equal tags put 475,000 parts per million of each output in each origin.
Proportional tags put the floored older share of 950,000 parts per million
in the older origin and the balance in the newer origin. A recipient or
observer who knows that policy can infer the older input's fraction of the
total to within 1/950,000 from the tag alone. The declared-share rule
publishes the exact ratio even with fixed tags. Its hidden-weight counterpart
prices the same transfers. A public bucket additionally identifies each
input's binary amount range.

The equal-tag rule retains the same total tag weight while changing which
origin it represents. In the 2025 hidden-weight, independent-ownership case,
**47.36% of the tagged value in mixed outputs** would be attributed to a
different origin under proportional tags. This measures the absolute difference
in older-origin weight times the combined value of the merchant receipt and
change, divided by the total retained tagged value. Each mixed payment counts
once. The calculation measures attribution on the covered mixed payments.

An intermediate rule divides the older input's share into equal-width
bands and publishes the midpoint of the band containing the true share.
With eight bands the public tag reveals a 12.5-percentage-point interval.
The difference between its midpoint and the true share is bounded by 6.25
percentage points plus integer tag rounding. The wallet uses hidden input
weights to price the transaction in every row below.

| Output share policy | Purchases covered in 2025 | Tagged value reassigned | Lower / higher fee burden |
|---|---:|---:|---:|
| Fixed equal split | 84.77% / 84.05% | 47.36% | 1.634× |
| Two bands | 84.77% / 84.05% | 23.29% | 1.667× |
| Four bands | 84.77% / 84.05% | 10.79% | 1.650× |
| Eight bands | 84.77% / 84.05% | 4.54% | 1.641× |
| Sixteen bands | 81.44% / 80.91% | 1.54% | 1.600× |
| Thirty-two bands | 77.41% / 76.83% | 1.00% | 1.589× |
| Sixty-four bands | 77.29% / 76.29% | 0.23% | 1.598× |
| Proportional, to one part per million of output | 77.29% / 76.20% | 0% | 1.601× |

![Purchase coverage and share of tagged value reassigned as public output bands get finer.](generated/ct-mixed-change.png)

The eight-band and fixed-tag policies covered the same purchases in both
groups in all three years at this size unit. At eight bands the tagged
value reassigned was 4.55%, 4.64% and 4.54% respectively. Reducing the band
width again cost 3.33 / 3.14 percentage points of coverage in 2025.

To check dependence on the two opening amounts, we also gave each group
the same 2025 distribution of older receipts from the 20 observed research
ring members, including the two intermediate values. Eight bands and fixed
tags both covered 84.88% / 84.08%. With nine equally likely receipt values
spaced from 1 through 48.293841569792 BTH, both covered 85.59% / 84.25%.
On that grid single receipts already covered 83.56% / 82.26%, so the
increment from mixing was much smaller. Each assumption specifies a test
portfolio. Real wallet inventories and mixed-ring availability remain unmeasured.

A second experiment chose the ownership pattern closest to independent
assignment that gave the lower group an equal or lower fee burden in both
2023 and 2024. Under hidden weights and equal tags, this required the higher
group to receive the larger older receipt at most **6.27%** of the time.
At that boundary, the lower/higher fee-burden ratio was **0.87×** in 2025.
A classifier trained on the two earlier years guessed the group for
**85.28%** of covered 2025 purchases from the fee, output tags, ring count
and any rule-specific disclosures. Guessing the training years' majority
group scored **55.75%**. With independent ownership the same scores were
56.09% and 56.09% after rounding. Ownership is a scenario assumption. The
diary supplies checking balances and purchases but no Botho holdings.
[Single-origin comparison and private wallet rehearsal](ct-change-reuse.md)

At eight bands the train-year ownership boundary was 5.99%. The frozen
classifier guessed 85.38% of covered 2025 payers' groups there, compared
with 55.74% from the training majority. Narrower bands improve origin
attribution while publicly disclosing a narrower interval for the mix.
Keeping the lower group's fee burden low still depended on the assumed
distribution of receipt ownership.

## How the choice survives a second checkout

The wallet tries eligible single receipts in the ordinary wallet's order.
Only if neither pays the invoice within the ceiling does it try one atomic
mixed payment using both. If the payment succeeds, the shopper may be left
with one mixed receipt. Both the amount of change and the supply of eligible
ring members affect the next purchase.

| Availability of mixed change, with ordinary change available at the next distinct minute | Hidden-weight coverage, lower / higher | Purchases displaced relative to the single-origin wallet |
|---|---:|---:|
| Next distinct minute in a same-tag ring | 84.77% / 84.05% | 0.15% / 0.04% |
| At least 16 reported minutes in a same-tag ring | 84.28% / 83.18% | 0.29% / 0.64% |
| Available the following day | 81.13% / 79.04% | 2.62% / 4.10% |
| Next distinct minute, ring containing an older reward | 81.16% / 79.04% | 2.59% / 4.10% |

In the fast same-tag case the two groups gained 7.76% / 7.95% of attempts
that a single receipt could not fund. Subtracting the displaced purchases
gives the net improvement. A higher-factor reward in the next ring can make
the next fee exceed the ceiling even when the change has matured. Actual
mixed-note ring supply and household demand require separate evidence.

## Applying the curve before or after averaging

Protocol 10 takes the maximum effective wealth among amount-matched members
of each ring, computes the floored input-value-weighted mean of those
wealths, then applies the wealth curve. We tested that kernel with homogeneous
matched rings and hypothetical cluster wealth of 863,950 and 30,300 BTH, the
two measured epoch issuance totals. The older ring's tag retains 95% of its
cluster wealth and the newer reward ring retains 100%. A paired calculation
applies the same curve to each of the same two effective wealths first and
then averages their factors by input amount. Both controls keep the CT size
fee, rounding, output-factor calculation and charge basis fixed. These are
counterfactual prices. Pricing a historical protocol-10 transaction would
require its actual cluster ledger and complete fee rule.
[Production ring floor](../../cluster-tax/src/ring_floor.rs) · [Fixed 1 BTH and 9 BTH comparison](ct-mixed-input-fees.md)

With equal tags and fast reuse at the lower size unit, these controls covered
the same 84.77% / 84.05% of purchases. Applying the curve after averaging
gave a 1.667× burden ratio and 7.02 BTH of gross fees per 100 buyer-days.
Applying it first gave 1.637× and 6.92 BTH. The paired resampling range for
the 0.030 difference in burden ratios was −0.021 to +0.099. Payment access
alone would miss the price difference. The measured epoch-factor policy
uses different single-ring factors and is reported separately in the first table.

## Reproduction and scope

The study follows 4,405 purchases from the October 2023–2025 Federal Reserve
payment diaries. It uses the same prior-day checking-balance bands, 100 and
200 BTH modeled balances, normalized invoice amounts, time of day and
height-17,885 fee calibration as the single-origin study. Each day starts
with a 1 or 48.293841569792 BTH older receipt and a 50 BTH newer reward.
Every path conserves the opening funds through purchases, fees and remaining
balances. The availability cases model a five-second block target and a
known eligible ring at the specified age. The calculations cover buyer fees.
Lottery returns, changes to merchant prices or security expenditure, and a
live mixed-input proof and settlement are outside their scope.
[Atlanta Fed public releases](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice) · [Calibration and diary inclusion](ct-change-reuse.md)

The training years determine both the assignment and the observer's guesses.
The 2025 data are held out by year. Unseen full observations fall back to the
public fee and output tags, then to the training majority. Results are
weighted to equal numbers of buyer-days from each group. Individual
transactions contribute according to the shopping frequency in the diary.
The observer estimates balance group from one covered payment. It has no
transaction-linkage information.

The Rust replay checks the 45,463 distinct mixed quotes encountered on the
simulated paths, including declined checkouts. It recomputes the origin tags,
disclosures, ring floor and fee with the native arithmetic. The aggregate
contains the annual outcomes, held-out comparisons and paired resamples.
[Study results](generated/ct-mixed-change.json) · [Payment model](../../scripts/research/ct-economics/mixed_change.py) · [Native quote replay](../../scripts/research/ct-economics/mixed_wealth_steps.rs)

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/test_mixed_change.py
export BOTHO_CT_MIXED_QUOTE_CASES=/tmp/botho-mixed-quotes.csv
python3 scripts/research/ct-economics/mixed_change_study.py /tmp/botho-surveys --check --quote-cases "$BOTHO_CT_MIXED_QUOTE_CASES"
cargo test --release --locked -p botho --test ct_economics_simulation mixed_input::mixed_wealth_steps::calibrated_wealth_steps -- --exact
cargo test --release --locked -p botho --test ct_economics_simulation mixed_input::mixed_wealth_steps::diary_quote_arithmetic -- --ignored --exact --nocapture
```

[Lottery returns across the same shopping days and ticket-ownership assumptions](ct-diary-fee-returns.md)
