# When a payment receipt can fund a checkout

In the recorded-traffic simulation, averaging the two input fee factors by their hidden amounts covered more first purchases than averaging input wealth before applying the curve. At a newer-receipt age of 180 blocks, it covered 7.21 percentage points more purchases for the lower-balance group and 4.24 more for the higher group in 2025. Both groups faced a 10%-of-invoice fee ceiling. The lower group still paid about 1.61 times as much in fees per BTH of modeled opening balance under either rule. The coverage gain warrants further testing. Both rules put a larger share of gross fees on the smaller modeled balance. [All outcomes and paired resamples](generated/ct-ring-checkout.json)

## What the wallet selected in a certified payment

The merchant's automatic 47 BTH supplier payment at height 18,114 used one 49.35 BTH receipt. Its twenty-member ring contained seventeen mining rewards and three ordinary payment outputs, including the merchant's receipt. An earlier 48 BTH payment used an explicitly selected ring with the same reward count. At parent 18,111, every legal ring for either of the two newer-origin merchant receipts contained between sixteen and nineteen reward decoys. For the older-origin 0.75 BTH receipt, no window held the nineteen decoys required. The conclusion follows from enumerating each window and every possible reward count in the signed public funding history. The Rust wallet reproduced it in 2,048 draws for each of the three receipts. [Certified supplier transactions](ct-merchant-incidence.md) · [Public outputs and actual ring membership](generated/ct-supplier-ring-layout.csv)

## How availability changes with traffic and age

The endurance ledger supplied the number of native transfers at each of 7,773 heights, totaling 22,411 transfers. The simulation uses their timing. It models a confidential ledger with one newer-origin mining reward per height and assigns each transfer to one origin. In the table, each origin receives half the transfers on average, each transfer creates a recipient and a change output, and the two household receipts arrive 240 blocks apart. The older receipt carries a closed origin. The wallet samples nineteen decoys uniformly from its randomly positioned same-origin age window.

| Newer receipt age | Older receipt can form a ring | Newer receipt can form a ring | At least one reward, given a feasible newer ring |
|---:|---:|---:|---:|
| 12 blocks | 99.90% | 0.13% | 92.06% |
| 36 blocks | 99.93% | 20.89% | 98.74% |
| 180 blocks | 99.97% | 100.00% | 98.71% |
| 720 blocks | 99.99% | 100.00% | 98.48% |

At 12 blocks the age window spans only the receipt's birth height. At 180 blocks it spans nineteen heights, each supplying one reward for the active origin. That guarantees enough active-origin decoys under this traffic model. Closed-origin receipts depend on transfers carrying that origin. These ages correspond to one and fifteen minutes at the five-second block target. Elapsed time on a live network will vary.

When the newer origin receives 90%, 50% or 10% of transfers, the first ages reaching 90% newer-ring availability are respectively **40, 60 and 140 blocks**. Output count matters as well. With one output per transfer, equal shares and a 36-block-old newer receipt, availability drops from 20.89% to **0.65%**. At 180 blocks the reward supply still suffices. In the two-output sensitivity runs with the receipts spaced 60 or 720 blocks apart, the corresponding 36-block availability was 22.48% or 19.47%. Changing the spacing changes which pairs of recorded transfers can fund a shopper. [Block counts from the two archived validator indexes](generated/ct-native-traffic.csv)

![Ring availability by receipt age and origin share, alongside the measured effects of the two calibrated fee rules on checkout coverage and balance-group disclosure.](generated/ct-ring-checkout.png)

The right panel compares the two calibrated rules at age 180 with equal origin shares. The markers show the 2025 difference and the bars give the middle 95% of paired respondent resamples. Classifier advantage measures correct balance-group guesses above the majority baseline among covered purchases.

## Which first purchases clear?

The study prices the first reported merchant purchase on 862 qualifying diary days in 2023, 688 in 2024 and 678 in 2025. Respondents reported checking balances of $1,000 to under $2,000 or $2,000 to under $4,000. The study assigns those groups opening balances of 100 and 200 BTH. The groups measure checking liquidity, one component of household wealth. Both can spend half. Each wallet starts with one ordinary receipt from each origin. The amount split is drawn from the same two possibilities in both groups. A shopper tries the older and newer receipts separately, then tries a single mixed transaction if both rings are feasible and the chosen policy permits it. Each table entry is an expected share of intended purchases.

| Funding and fee rule at age 180 | Lower group covered | Higher group covered | Lower / higher gross fee burden | Public classifier accuracy | Majority baseline |
|---|---:|---:|---:|---:|---:|
| Single-origin payments | 78.59% | 80.36% | 1.555× | 70.20% | 54.07% |
| Mixed, hidden weights on measured epoch factors | 86.09% | 84.65% | 1.604× | 69.56% | 53.10% |
| Mixed, apply the calibrated wealth curve after averaging wealth | 78.87% | 80.41% | 1.605× | 70.26% | 54.00% |
| Mixed, apply the same curve to each input before averaging factors | 86.09% | 84.65% | 1.607× | 69.56% | 53.10% |

The size unit is a hypothetical 0.025 BTH. The two curve comparisons use the same assumed ring wealths, charge basis, origin-retention rule and eight public bands. The eight bands disclose a 12.5-percentage-point interval for the older input's share whenever a payment mixes origins. The comparison uses the protocol-10 curve in a controlled CT price calculation. Historical protocol-10 payments require their own ledger state. At the candidate 0.25 BTH unit, the measured-factor rule covered only **13.46% / 17.71%** at age 180. [Calibration, portfolios and fee rules](ct-mixed-change.md)

Paired resampling of 826 whole 2025 respondents put the coverage gain from averaging the individual factors at **4.82 to 9.81 percentage points** for the lower group and **2.36 to 6.43** for the higher group. The point difference in burden ratios was +0.002, with a middle 95% resampling range from −0.122 to +0.089. The difference in the classifier's advantage over its own majority baseline was +0.20 percentage points, with a range from −1.94 to +2.18. Each comparison uses the same respondent draws for both rules, fixes the classifier using 2023–24, and holds the traffic model constant.

Age had a larger effect on observed payment privacy in this comparison. At 12 blocks the measured-factor rule covered 50.66% / 62.94%. The classifier correctly guessed the balance group on 58.88% of covered purchases, against a 58.85% baseline. At 180 blocks coverage reached 86.09% / 84.65%. Classifier accuracy rose to 69.56%, against 53.10% from the baseline. The estimated increase in advantage was 16.43 points, with a resampling range of 13.37 to 19.27. Removing the explicit reward flag from the classifier left those displayed scores unchanged. Public fees, tags and ring counts already reflected the wallet's choices. The classifier sees one covered transaction and has no household identity or linked spending history.

Denominators change the economic interpretation. At age 180 the lower group paid **2.39% of settled invoice value** in gross fees and the higher group paid **2.63%** under the measured-factor rule. Those payments covered 72.17% and 98.46% of intended invoice value respectively. Counting fees against opening balances gives a 1.60× lower/higher burden ratio. All 96 combinations of three origin shares, four ages, two fee units and four pricing rules gave the lower group a higher burden on this measure in each of the three diary years. Lottery awards, later shopping-day purchases and merchant pass-through are outside this first-purchase comparison. [Shopping-day results and fee returns](ct-diary-fee-returns.md)

The rate on completed invoices changed direction across diary years. The number of settings in which the lower-balance group paid a higher percentage of settled invoice value was 96 of 96 in 2023, 28 of 96 in 2024 and 0 of 96 in 2025. These counts reuse each year’s diary at different parameter settings.

### Giving both wallet sizes the same invoices

To separate the invoice mix from the wallet’s funding choices, we gave both the 100 BTH and 200 BTH wallet each group’s first invoices in turn. Both wallets faced the same BTH amounts, respondent-day weights and ring availability. Each could spend half its opening balance from two receipts. The comparison holds the size unit at 0.025 BTH here, prices each input before weighting its fee factor and uses a newer receipt aged 180 blocks.

| Source of identical 2025 invoices | Cleared, 100 / 200 BTH wallet | Fees as a share of settled value, 100 / 200 BTH wallet | Fees per unit of opening balance, lower / higher | Wallet-size guess from a covered payment | Constant guess selected in training |
|---|---:|---:|---:|---:|---:|
| Lower-balance diary group | 86.09% / 87.41% | 2.40% / 1.91% | 1.825× | 66.05% | 50.38% |
| Higher-balance diary group | 84.55% / 84.65% | 2.37% / 2.63% | 1.764× | 66.65% | 50.03% |

The smaller wallet paid more per unit of opening balance on either set of invoices. Across both calibrated fee rules, three size charges (0, 0.025 and 0.25 BTH), two invoice sources and three years, the ratio ranged from 1.44× to 2.21×. The public classifier trained on 2023–24 could still distinguish the two modeled wallet sizes in 2025 when both saw the same bills. The comparison includes only payments that cleared their fee ceiling. Each matched arm can clear a different subset of those bills. These are gross fees before lottery returns, and modeled wallet size represents checking liquidity. [Matched-invoice results](generated/ct-ring-same-invoices.json)

### Where the fee difference comes from

For each covered purchase, the size charge is one unit for an exact one-input spend or two units when the payment has two inputs or two outputs. The rest of the fee is the origin surcharge. In the 2025 reference case for averaging individual factors, the lower group paid **2.19 basis points** of its opening balance per buyer-day in size charges and **1.48** in origin surcharges. The higher group paid **1.24** and **1.04**. Size charges accounted for **68.58%** of the difference. Applying the curve after averaging wealth put the size-charge share at **60.99%**.

Across the 288 traffic-conditioned scenario-years, size charges accounted for **60.71% to 108.87%** of the lower group's excess gross burden. A share above 100% means origin surcharges partly offset the size-charge gap. These shares describe payments that passed each scenario's fee ceiling. A separate run repriced every purchase and repeated the wallet’s funding choice at eight size units from zero through 0.25 BTH. With the size charge set to zero and individual factors averaged, 98.66% of lower-group and 99.99% of higher-group first purchases cleared in 2025. The lower group still paid **1.49 times** the higher group’s fees per BTH of opening balance, entirely in origin surcharges. The public classifier scored 69.95% against a 53.85% baseline. Across the eight tested units, both rules and all three years the smallest burden ratio was 1.28. Zero is a diagnostic counterfactual. A sustainable size fee requires a separate network-cost assessment. [Size-charge repricing results](generated/ct-ring-size-sweep.json)

## Reproduction and scope

Birth pairs are weighted by the number of actual transfer pairs at the specified spacing. There are 69,239 such pairs on the common support for the primary comparison. Conditional on each birth, the model fixes one transfer as the household receipt and assigns the remaining transfers independently to origins. Both outputs of a two-output transfer share its origin. The two age windows are disjoint in every modeled case. Given a window, the probability of missing every reward is the share of nineteen-member decoy subsets drawn entirely from ordinary outputs. Windows with too few candidates contribute to unavailable funding. The native comparison runs the ordinary wallet's selector on sampled inputs and checks the joint counts against the calculated probabilities. The 240-block spacing, origin mix, receipt values and fee ceiling are scenario inputs. Mainnet household holdings, confidential traffic composition and spend timing remain unmeasured. [Exact ring probabilities](../../scripts/research/ct-economics/ring_composition.py) · [Wallet selector replay](../../botho-wallet/src/commands/ct1_send/discovery/fee_study/ring_composition.rs)

With the three hash-checked public diary archives in a local directory, the following commands reproduce the results. [Diary source and checksums](../../scripts/research/ct-economics/payment_surveys.py)

```sh
python3 scripts/research/ct-economics/test_ring_composition.py
python3 scripts/research/ct-economics/ring_checkout.py /tmp/botho-surveys --check
python3 scripts/research/ct-economics/ring_size_sweep.py /tmp/botho-surveys --check
python3 scripts/research/ct-economics/ring_same_invoices.py /tmp/botho-surveys --check
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib fee_study::ring_composition::certified_supplier_receipts
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib fee_study::ring_composition::traffic_ring_draws -- --ignored --nocapture
```
