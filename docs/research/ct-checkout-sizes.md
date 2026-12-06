# How confidential fees compare with everyday purchase sizes

In the October 2025 diary sample, the median purchase was about $25 in both checking-balance groups. A buyer who spends the same share of a modeled Botho balance and accepts fees up to 10% of the price could cover 11.8% of purchases in the lower group and 15.7% in the higher group using one receipt. Giving the buyer a hypothetical atomic payment that combines two origins raised coverage to 13.9% and 18.0% under hidden amount weights. Reducing the size charge from 0.25 to 0.025 BTH per unit raised single-receipt coverage to 78.6% and 76.8%. Neither comparison establishes which fee can fund the network.

## Which purchases are represented?

The Atlanta Fed diary records transaction amounts and checking balances. The sample includes reported non-bill payments for groceries, gas, dining, general merchandise, general services and recreation. The lower group held $1,000 to under $2,000 in its primary checking account on the previous diary day. The higher group held $2,000 to under $4,000. Each purchase receives its day’s national day-of-week weight. Medians of the purchase price divided by checking use each shopper’s own balance. [Federal Reserve Bank of Atlanta public data](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice) · [2025 data user’s guide](https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/2025/dcpc-2025-data-codebook.pdf)

| October sample | Reconciled days retained | People | Purchases, lower / higher | Median USD, lower / higher | Median price / checking, lower / higher |
|---|---|---|---|---|---|
| 2023, dated | 1357 | 894 | 736 / 953 | $21.65 / $25.72 | 1.6% / 0.9% |
| 2024, dated | 1208 | 805 | 648 / 744 | $22.00 / $25.00 | 1.6% / 0.9% |
| 2025, dated | 1224 | 826 | 580 / 744 | $25.00 / $24.75 | 1.9% / 0.9% |
| 2025, diary-day match | 2178 | 1347 | 1200 / 1270 | $26.38 / $26.04 | 1.9% / 0.9% |

The dated sample matches the respondent and diary day, requires a consecutive preceding day, and reconciles the transaction rows marked as payments to the day-level payment count. It uses days two and three of the diary in October with a positive national day-of-week weight. Each payment row on the day must carry the assigned date, and the previous day’s balance must have been reported on its assigned day. Days without purchases contribute to the buyer-day denominator. In 2025, of 2,876 initially eligible days, 696 failed count reconciliation, two had repeated transaction identifiers within the same date and day, and 954 failed the timing checks. The broader diary-day comparison retains those 954 days. These exclusions can affect which households and purchases the study represents.

## One-approval coverage and what customers pay

The lower and higher groups start with 100 and 200 BTH respectively. Each purchase costs the same **fraction of the modeled opening balance** as the reported dollar purchase cost relative to the prior checking balance. For example, a $25 purchase after a $1,250 balance becomes a 2 BTH purchase for the 100 BTH buyer. After a $2,500 balance, the same $25 becomes 2 BTH for the 200 BTH buyer. A sensitivity case assigns every $15 of spending to 1 BTH across all buyers. Both mappings are scenarios. The diary supplies no BTH exchange rate.

Both buyers can draw on a 50 BTH reward plus either a 1 BTH or a 48.293841569792 BTH receipt from an earlier epoch. The rest of the opening balance is held outside those two funding rings. Each basket occurs with equal probability within each balance group in the coverage table. Each invoice starts from fresh holdings, including on days with several purchases. Results measure offers available on the specified rings before settlement. They give no timeline for replenishment or repeat spending.

The first option chooses the cheapest qualifying single receipt. The other two retain that preference and offer an atomic two-input payment when both single receipts fail the coverage or fee test. One proposed mixed rule weights the input factors by hidden amounts. The other takes the highest input factor. Both use the input-total charge and identical output tags assigning 47.5% to each origin. A single input can pay with positive change or exactly drain its value at the lower one-output fee. The surcharge, its rounding and the certified rings stay fixed across all size-charge comparisons. The candidate size charge is 0.25 BTH times the larger of its input and output counts. The 0.125 and 0.025 BTH units are hypothetical. [Certified rings and balances](../operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json) · [Exact charge and change calculations](ct-mixed-invoice-access.md)

| Size unit | One-approval options | Invoices covered, lower / higher | Principal covered, lower / higher | Fees / covered principal, lower / higher |
|---|---|---|---|---|
| 0.25 | Single receipt | 11.8% / 15.7% | 36.5% / 43.6% | 4.9% / 5.9% |
| 0.25 | Hidden amount weights | 13.9% / 18.0% | 41.4% / 48.5% | 5.0% / 6.0% |
| 0.25 | Highest input factor | 12.0% / 15.7% | 38.3% / 44.7% | 4.9% / 5.8% |
| 0.125 | Single receipt | 32.4% / 32.8% | 58.5% / 63.5% | 4.5% / 4.5% |
| 0.125 | Hidden amount weights | 39.5% / 38.5% | 65.8% / 69.6% | 4.7% / 4.8% |
| 0.125 | Highest input factor | 32.5% / 32.9% | 60.2% / 64.6% | 4.5% / 4.5% |
| 0.025 | Single receipt | 78.6% / 76.8% | 78.8% / 83.5% | 2.4% / 2.4% |
| 0.025 | Hidden amount weights | 86.0% / 84.6% | 83.0% / 87.5% | 2.4% / 2.4% |
| 0.025 | Highest input factor | 78.7% / 76.8% | 80.6% / 84.6% | 2.5% / 2.4% |

“Principal covered” is the share of the total modeled BTH purchase value that qualifies. “Fees / covered principal” divides the summed fees by the summed principal of the purchases that qualify. The 10% ceiling rejects a large share of small purchases. With the candidate size charge and no ceiling, single receipts cover 99.2% and 99.8% of purchases by count. Fees consume 18.2% and 18.6% of the principal those purchases deliver. Purchases larger than the spendable receipts explain why a high count share can coexist with lower coverage by value.

![Modeled purchase coverage at a 10% fee ceiling by size unit and household balance group, with and without the hidden-weight mixed option.](generated/ct-checkout-sizes.png)

## Gross fees and input rings at the same fee ceiling

The same checkout sample can earn more total fees at a lower price when additional purchases qualify. To measure that effect, take 50 buyer-days from each group, assume independent receipt assignment and complete every payment within the 10% ceiling. Each single-receipt payment uses one input ring. Each mixed payment uses two.

| Size unit | One-approval options | Covered payments per 100 buyer-days | Input rings per 100 buyer-days | Gross fees per 100 buyer-days, BTH | Gross BTH per input ring |
|---|---|---|---|---|---|
| 0.25 | Single receipt | 14.3 | 14.3 | 7.80 | 0.544 |
| 0.25 | Hidden amount weights | 16.6 | 18.9 | 8.95 | 0.473 |
| 0.125 | Single receipt | 33.5 | 33.5 | 9.76 | 0.292 |
| 0.125 | Hidden amount weights | 39.9 | 46.4 | 11.38 | 0.245 |
| 0.025 | Single receipt | 79.5 | 79.5 | 6.89 | 0.087 |
| 0.025 | Hidden amount weights | 87.4 | 95.2 | 7.29 | 0.077 |

Halving the size charge increases gross single-receipt fees from 7.80 to 9.76 BTH per 100 buyer-days. Cutting it to one tenth brings fees to 6.89 BTH as more purchases qualify. The table counts input rings as a measure of the verification workload. Actual CPU time, block space, congestion, fee burn, lottery payouts and validator income require separate measurement. Every invoice still starts with its original funding portfolio.

## Fee burden and what a checkout reveals

Gross fee burden is the expected checkout fee per buyer-day divided by the group’s modeled opening balance. It counts only fees actually charged on covered purchases. A group that loses access can therefore appear to have a lower burden. Read the burden alongside the coverage table. The calculation ends at checkout. Later merchant spending and lottery awards require additional assumptions about who holds eligible tickets. [Measured fees and award incidence on a separate fixed purchase](ct-settled-fee-returns.md)

**Alignment** is the chance that the higher-balance group holds the larger receipt. The lower group holds it with the complementary probability. At 50% the baskets are equally likely in both groups. A ratio of one gives equal fees per balance and buyer-day. The table gives every alignment at which the smaller group pays an equal or lower rate. The difference between the two groups’ expected rates is linear in assignment, so checking the two endpoints and their crossing covers the full interval.

The observer starts with equal numbers of buyer-days from the groups and samples a covered payment. The initial best guess uses the resulting mix of covered purchases, which reflects shopping frequency and which purchases qualified. The second guess also uses the public fee and origin tags of that payment. The rates shown at equality assume the observer knows the model and its receipt assignment. They concern the modeled balance group. The diary gives no origin histories or measured relationship with household net worth. [Separate household net-worth comparison](ct-payment-frequency.md)

| Size unit | One-approval options | Lower / higher gross fee burden at independent funding | Alignment allowing parity | Group guess at equality, before / after | Resamples allowing parity |
|---|---|---|---|---|---|
| 0.25 | Single receipt | 1.17× (0.78–1.71) | None | — | 474/999 |
| 0.25 | Hidden amount weights | 1.20× (0.81–1.73) | None | — | 405/999 |
| 0.25 | Highest input factor | 1.21× (0.82–1.75) | ≥ 98.84% | 70.1% / 98.9% | 530/999 |
| 0.025 | Single receipt | 1.61× (1.31–2.00) | ≤ 18.31% | 52.6% / 73.7% | 997/999 |
| 0.025 | Hidden amount weights | 1.60× (1.31–1.99) | ≤ 21.09% | 55.9% / 72.6% | 998/999 |
| 0.025 | Highest input factor | 1.64× (1.33–2.05) | ≤ 12.95% | 52.1% / 78.1% | 926/999 |

At the 0.025 BTH unit, the single-receipt route covers most purchases under the ceiling in both groups. At independent funding, the lower group pays 1.61 times the higher group’s fee share of opening balance per day. The group rates meet when the higher group holds the larger receipt 18.31% of the time. The larger receipt often lets its owner spend from the older ring with zero origin surcharge. Giving it to more lower-balance buyers reduces their fee burden. At equality the visible fee and tags increase the observer’s correct guesses from 52.6% to 73.7%. On the hidden-weight mixed route the corresponding figures are 55.9% and 72.6%.

The ranges in parentheses cover the middle 95% of 999 respondent resamples. Each resample draws 826 retained respondents with replacement and carries all their included days, purchases and original weights together. At the candidate size fee, the single-receipt sample has no assignment that yields parity, but 474 resamples do. The evidence leaves that conclusion sensitive to which shoppers contributed observations. These descriptive resamples omit the survey’s full sampling design, measurement error, and uncertainty in adoption and funding composition.

## How much the calibration matters

| Single-receipt comparison, 0.25 BTH unit | Invoices covered, lower / higher | Fees / covered principal, lower / higher |
|---|---|---|
| 2023, dated, 10% ceiling | 12.6% / 17.7% | 5.4% / 4.9% |
| 2024, dated, 10% ceiling | 13.2% / 14.3% | 4.9% / 5.5% |
| 2025, dated, no ceiling | 99.2% / 99.8% | 18.2% / 18.6% |
| 2025, dated, 10% ceiling | 11.8% / 15.7% | 4.9% / 5.9% |
| 2025, dated, 5% ceiling | 4.2% / 3.5% | 3.1% / 3.5% |
| 2025, common price scale, 10% ceiling | 11.4% / 13.6% | 4.9% / 6.0% |
| 2025, diary-day match, 10% ceiling | 14.2% / 17.2% | 4.9% / 5.1% |

The $15 common scale and the broader 2025 diary-day match both leave single-receipt coverage below one purchase in five at the current unit and 10% ceiling. Results use observed nominal amounts within each year. They cover a limited set of merchants, two hypothetical wallet balances and two fixed portfolios. The model assumes all recorded purchases in scope are potential Botho transactions and holds spending fixed as prices change.

The simulations give separate reasons to measure the size charge and origin rule before choosing a launch policy. In these portfolios, the size charge accounts for most of the change in ordinary purchase access. The origin rule and who holds older receipts change who pays and what the checkout reveals. A launch decision still needs a measured resource and fee-revenue budget at any proposed unit, credible receipt distributions, delivery through the supported wallets and independent review.

## Reproduction

The simulation runs on Python 3.10 or later using the three public diary ZIP files listed by SHA-256 in the source registry. The existing fetch command also downloads the earlier study’s family survey. The report command uses only the three diaries. The aggregate includes the 89 scenarios, all 27 parity comparisons, six resampling comparisons and the sample exclusions. It publishes aggregate results without respondent identifiers or transaction rows. [Aggregate results](generated/ct-checkout-sizes.json) · [Source hashes](../../scripts/research/ct-economics/payment_surveys.py) · [Checkout pricing](../../scripts/research/ct-economics/checkout_sizes.py) · [Respondent resampling](../../scripts/research/ct-economics/checkout_resampling.py)

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/checkout_size_report.py /tmp/botho-surveys --check
```
