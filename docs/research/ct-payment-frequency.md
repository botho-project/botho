# Payment frequency, checking balances and net worth

Allowing one buyer to shop more often changes who bears Botho’s fees even when both buyers face the same price. Across the three U.S. payment diaries studied here, the higher checking-balance group averaged more daily payments than the lower group. The difference fell well short of the twofold gap between their modeled Botho balances. With the 2025 payment frequencies and a supplier requiring background funds, background checkout needed 81–86% of larger receipts to belong to larger-balance buyers for the smaller group to pay an equal or lower share of its balance, assuming spending within each group was independent of its receipt.

The public checkout can reveal which funding basket was used. Turning that observation into an inference about **family net worth** requires another piece of evidence. In a separate U.S. family survey, net worth overlapped substantially between the two checking bands. The results below distinguish a modeled observer guessing a Botho balance group from an empirical comparison of U.S. families. The surveys contain no Botho origin histories.

## How often people paid

The Atlanta Fed recorded payments and primary checking balances for consecutive diary days. Here the lower group reported $1,000 to under $2,000 in checking on the previous day, and the higher group reported $2,000 to under $4,000. Both means include days with zero payments. The first numeric column covers every included balance band in that survey year. The next two columns give the day counts for the two groups being compared. [Survey and Diary of Consumer Payment Choice](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice) · [2025 diary codebook](https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/2025/dcpc-2025-data-codebook.pdf)

<!-- diary-activity -->
| October | Included days / people | $1,000–1,999 days | $2,000–3,999 days | Mean daily payments, lower / higher | Days with a payment, lower / higher |
|---|---:|---:|---:|---:|---:|
| 2023 | 7,409 / 3,825 | 1,057 | 1,165 | 1.68 / 1.90 | 68.9% / 73.9% |
| 2024 | 9,256 / 4,786 | 1,362 | 1,434 | 1.86 / 1.91 | 73.5% / 72.4% |
| 2025 | 10,059 / 5,211 | 1,415 | 1,461 | 1.73 / 2.00 | 71.3% / 75.8% |
<!-- /diary-activity -->

A follow-up prices the individual grocery, dining, retail and service purchases reported in the diaries. It compares the size charge and mixed-input fees at the same sender ceiling. [Checkout sizes and fee burden](ct-checkout-sizes.md)

## What purchase frequency changes in the fee comparison

The smaller buyer starts with 100 BTH and the larger one with 200 BTH. Both can afford either of the two spending baskets. Each contains a 50 BTH native reward and either a 1 BTH or a 48.293841569792 BTH older confidential receipt. Each successful purchase delivers exactly 45 BTH to the supplier. The buyer covers both the checkout fee and the merchant’s forwarding fee. Idle confidential savings make up the rest of each buyer’s balance. The dollar data supplies **event frequencies**. The checkouts use the BTH prices and native award eligibility from the certified rehearsal. [Reference purchases and fee draws](ct-settled-fee-returns.md)

A recorded payment qualifies as an opportunity for this purchase with an assumed probability of 1%, 10% or 100%. With `n` recorded payments and probability `p`, a buyer shops at most once that day with probability `1 − (1 − p)^n`. No payment means no purchase. The diary includes bills and purchases of different amounts. The assumed probabilities describe adoption and which of those payments qualify for this fixed purchase. The survey does not estimate either for Botho.

**Alignment** is the fraction of pairs in which the larger-balance buyer owns the larger receipt. At 50%, funding basket and starting balance are independent. **Parity** means the smaller group's expected net fees per buyer-day, divided by its starting balance, are at most the larger group's rate. A randomly seen checkout is more likely to come from the more active group. The observer column gives the accuracy available from that frequency alone and then from the fee and tags at parity. It assumes the observer knows the two possible baskets and their group frequencies. Here checkout issues outputs with cleared origin weights, and the supplier requires those background funds.

<!-- purchase-frequency -->
| Oct. 2025, eligible share of payments | Modeled purchase days, lower / higher | Lower / higher fee burden at independent funding | Minimum alignment for parity | Balance-group guess, before / after seeing checkout |
|---|---:|---:|---:|---:|
| 1% | 1.7% / 2.0% | 1.73× | 81.4% | 53.6% / 81.4% |
| 10% | 15.4% / 17.5% | 1.76× | 82.2% | 53.2% / 82.2% |
| 100% | 71.3% / 75.8% | 1.88× | 85.8% | 51.5% / 85.8% |
<!-- /purchase-frequency -->

![Three curves compare net fee burdens as larger receipts move to larger-balance households. Using diary payment rates reduces the alignment needed for equal burdens.](generated/ct-payment-frequency.png)

When both buyers shop every time, parity requires 89.02% alignment. Under the 10% opportunity assumption it requires 82.2%. At independent funding the lower group still pays 1.76 times the larger group's net rate per buyer-day. These are repeated comparisons of fresh funded pairs. Following actual balances over many purchases would also require new income, change selection, new draw seeds and future award eligibility.

## What if buyers spend more often with one funding basket?

The diary tells us how often each balance group pays. It cannot tell us whether people pay on the days they hold a particular Botho receipt. Keep the same number of active buyers in each group and allow spending to depend on which receipt they hold. The table covers all such patterns in the two-basket, 45 BTH background checkout comparison, from 50% to 100% alignment across all pairs.

<!-- selective-spending -->
| Eligible share of payments | First alignment allowing parity for some spending patterns | First alignment ensuring parity for all spending patterns | Best guess before checkout | Lowest achievable guess accuracy at parity after checkout |
|---|---:|---:|---:|---:|
| 1% | 50.0% | 99.7% | 53.6% | 72.8% |
| 10% | 50.0% | 97.1% | 53.2% | 73.9% |
| 100% | 62.5% | 89.7% | 51.5% | 79.5% |
<!-- /selective-spending -->

At 10% eligibility, parity is possible even when either buyer is equally likely to hold the larger receipt. Smaller buyers can shop disproportionately on days when they hold the cheaper basket. Other spending patterns leave them paying more until 97.1% of pairs are aligned. Measuring the receipts people hold across all households would leave this question open. The relevant evidence is which receipts each group spends when a payment actually occurs.

The smaller receipt produces a public checkout fee of 2.699 BTH and the larger receipt a fee of 7.097 BTH. Both incur the same 0.25 BTH forwarding fee. Across **every** spending pattern and alignment that reaches parity at 10% eligibility, an observer who knows the frequencies and sees the checkout fee can guess the buyer’s Botho balance group at least 73.9% of the time. Ignoring the fee yields 53.2%. The two identified public fees, supplier terms, group sizes, ticket ownership and opening budgets are part of this bound. Other payment designs and other populations need their own comparison.

To reproduce the bounds, let `q` be the fraction of aligned pairs and `a` the active share in a group. The fraction of that group both active and holding its aligned basket can range from `max(0, a + q − 1)` to `min(a, q)`. Both groups can attain their bounds simultaneously. For each group the model applies the cheaper or dearer fee to the corresponding active buyers and credits both tickets their expected forwarding award. For each public fee value, the observer guesses whichever group produced more checkouts. The minimum in the last column is attainable. An exhaustive 24-pair example checks the calculation against direct counts.

## How much demand falls outside the one-purchase model?

The fee comparison prices the first eligible payment on each buyer-day. The second column below counts the fraction of **eligible payments** after that first one. The last two columns have a different denominator. They count the fraction of **all buyer-days** on which paying every qualifying 45 BTH bill would already exceed the opening balance in principal alone. The smaller buyer can fund at most two principals from 100 BTH, and the larger at most four from 200 BTH, before fees. This is a lower bound on days with unmet demand for wallets receiving no new funds that day. Fees, immature change or unusable input combinations can make a wallet run short earlier.

<!-- unfunded-demand -->
| Eligible share of payments | Eligible payments after the first, lower / higher | Days exceeding the smaller buyer’s principal | Days exceeding the larger buyer’s principal |
|---|---:|---:|---:|
| 1% | 1.2% / 1.4% | <0.01% | <0.01% |
| 10% | 11.4% / 12.8% | 0.18% | <0.01% |
| 100% | 58.8% / 62.1% | 25.22% | 9.53% |
<!-- /unfunded-demand -->

At a 10% opportunity rate, 11.4% and 12.8% of eligible payments are subsequent purchases. At 100% the daily cap omits more than half the eligible demand in both groups, and 25.22% of smaller-balance buyer-days already exceed principal capacity, compared with 9.53% of larger-balance buyer-days. A fee comparison conditioned on the first purchase cannot describe service for those later payments. The stateful wallet experiment tests how exact change, fee ceilings and ring availability affect subsequent purchases. [Repeated confidential purchases](https://github.com/botho-project/botho/pull/2082)

## How sensitive is the result to the chosen groups?

Each policy has 240 settings covering three October diaries, five adjacent pairs of checking bands starting at $250, $500, $1,000, $2,000 or $4,000, two survey weight sets, four definitions of an active day and two modeled balance ratios. The principal weight adjusts for day of the week. The alternative uses ordinary day weights. The fourth activity measure uses the respondent’s direct answer about making any payments. One balance scenario doubles the smaller starting balance. The other sets the larger balance to 100 BTH times the ratio of the two weighted mean checking balances. All 2,880 comparisons keep the delivered goods fixed. Ranges describe these settings and carry no probability weights.

<!-- policy-sensitivity -->
| Supplier terms | Checkout policy | Feasible settings out of 240 | Minimum alignment across feasible settings | Maximum alignment across feasible settings |
|---|---|---:|---:|---:|
| retain | equal_tags | 0 | — | — |
| retain | proportional | 0 | — | — |
| retain | older_only | 0 | — | — |
| retain | newer_only | 240 | 68.7% | 85.2% |
| retain | background | 240 | 73.5% | 94.3% |
| retain | flat | 0 | — | — |
| background | equal_tags | 0 | — | — |
| background | proportional | 0 | — | — |
| background | older_only | 0 | — | — |
| background | newer_only | 6 | 90.1% | 99.6% |
| background | background | 240 | 73.5% | 94.3% |
| background | flat | 0 | — | — |
<!-- /policy-sensitivity -->

With a supplier requiring background funds, background checkout can reach parity in every setting if source assignment is sufficiently aligned. Newer-only checkout can reach parity in six settings. All six need at least 90% alignment. Proportional checkout cannot reach parity in these settings. Its checkout fee is identical for the two baskets, while its public tag proportions distinguish them. When the supplier accepts the receipt’s own tags, newer-only checkout can reach parity in all 240 settings.

## What checking balances reveal about family wealth

The Federal Reserve Board’s 2025 Survey of Consumer Finances reports the family’s primary checking balance, assets, debts and annual spending. Families sharing a checking band can have very different net worth. To show the economic consequence, the last column applies a hypothetical 1% charge to each family's reported annual spending in scope, divides by that family's positive net worth, and takes the weighted median of those family rates. Spending excludes rent, mortgage and other loan payments, investments and retirement contributions. The benchmark measures a value-proportional charge on reported spending. Botho checkout counts and origin tags are absent from this survey. [Survey of Consumer Finances](https://www.federalreserve.gov/econres/scfindex.htm) · [Variable definitions](https://www.federalreserve.gov/econres/files/codebk2025.txt)

<!-- family-finances -->
| Primary checking balance | Families per imputation | Median net worth | Share above national median net worth | Median annual spending in scope | Median burden of a 1% charge, positive net worth |
|---|---:|---:|---:|---:|---:|
| $250–499 | 199–213 | $52,198 | 19.1% | $25,600 | 0.331% |
| $500–999 | 269–286 | $76,000 | 23.6% | $24,400 | 0.281% |
| $1,000–1,999 | 362–370 | $139,874 | 40.8% | $28,600 | 0.178% |
| $2,000–3,999 | 589–596 | $258,490 | 54.8% | $34,720 | 0.117% |
| $4,000–7,999 | 552–572 | $408,160 | 69.4% | $44,800 | 0.094% |
| $8,000–15,999 | 514–524 | $766,558 | 77.7% | $53,200 | 0.066% |
<!-- /family-finances -->

Net worth was zero or negative for 11.3% of the lower central band and 5.0% of the higher central band. These families remain in the wealth classification and are outside the denominator of the 1% charge comparison. Positive-net-worth families in the two bands had median annual burdens of 0.178% and 0.117% respectively under that charge.

<!-- family-classification -->
In an equal mix of families from the two central bands, always guessing below the national net-worth median gives 52.2% accuracy. Guessing below for the lower checking band and above for the higher one gives 57.0%. The gain is 4.8 percentage points (approximate 95% interval 1.3 to 8.3). The national net-worth median across five imputations is $215,916.
<!-- /family-classification -->

The 57.0% figure measures one specified rule applied to families in the U.S. survey. The 82.2% figure measures a model observer distinguishing **Botho balance groups** at one assumed alignment. A transaction might reveal additional information within a checking band. These data cannot establish that relationship for Botho users.

## Evidence and reproduction

The diary calculation uses 26,724 October respondent-days in 2023–2025 with positive national daily and day-of-week weights, a reported payment count, and an available checking balance from the same respondent one calendar day earlier. It uses days two and three because the public files report the needed checking balances on days one through three. A person may contribute two days and may participate in more than one year. Missing balances remain missing. The compact data records exclusions, band sizes, zero-payment days and both weight sets. The comparisons are descriptive. Day weights and a short diary cannot establish household purchase frequencies over a year. [2023 public data](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice/2023-survey-and-diary) · [2024 public data](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice/2024-survey-and-diary) · [2025 questionnaire](https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/2025/2025-DCPC-days-1-3-questionnaire.pdf)

The Botho model prices the same two checkout and two forwarding slots on the archived parents. Both native tickets are ineligible for the checkout draws. If either buyer shops, each ticket earns an expected one 9,361st of the corresponding forwarding pool, including when its own holder stays home. The frequency calculation weights each contribution by the probability that its buyer shops. Tests reconcile this with an enumeration of all four active/inactive combinations. The main frequency comparison assumes independence of activity and basket within each group. The selective-spending bounds relax that assumption and keep the measured activity rates fixed.

The family analysis uses the main checking account (X3506), joins raw and extract records by imputation and family, and verifies the official total for non-money-market checking accounts on all 21,800 records. Each imputation represents the same 4,360 families. The analysis averages the five weighted estimates. For the central-band classification contrast, it recalculates the weighted national net-worth median in each of 999 first-imputation bootstrap replicates. It multiplies each replicate weight by its case multiplicity and adds sampling variance to six-fifths of the between-imputation variance. The reported interval uses 1.96 standard errors of the paired difference. It covers survey uncertainty in this comparison. Botho funding alignment and adoption remain unmeasured. [SCF standard-error guidance](https://www.federalreserve.gov/econres/files/Standard_Error_Documentation.pdf) · [SCF extract definitions](https://www.federalreserve.gov/econres/files/bulletin.macro.txt)

The first command checks the published tables from the aggregate data using Python 3.10 or later. The full rebuild also needs curl, pandas 2.3.3 and NumPy 2.2.6 to read the official Stata replicate weights. The fetch command verifies SHA-256 hashes for each public source. The published survey extract contains only aggregate statistics.

```sh
python3 scripts/research/ct-economics/diary_incidence.py --check
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/payment_surveys.py aggregate /tmp/botho-surveys > /tmp/ct-payment-surveys.json
cmp /tmp/ct-payment-surveys.json docs/research/generated/ct-payment-surveys.json
```

[Aggregate survey data and source hashes](generated/ct-payment-surveys.json) · [Survey calculation](../../scripts/research/ct-economics/payment_surveys.py) · [Fee model](../../scripts/research/ct-economics/diary_incidence.py)
