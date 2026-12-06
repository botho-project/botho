# Can equal fee returns make confidential payments progressive?

In the matched-invoice simulation, the 100 BTH wallet paid more of its opening balance in gross fees than the 200 BTH wallet. A return based only on successful purchases could close that gap across all tested years, invoice sources and validator cache miss rates in **four of eight price settings** with individually weighted input factors. Those settings required redirecting **85.05% to 85.47% of the network’s fee awards**. For the settings that averaged input wealth before applying the fee curve, no single return rate met the same conditions.

Of those four settings, the one with the lowest worst-case fee-and-tag score gave the observer **69.01% balanced accuracy** in the more revealing 2025 invoice panel and cache condition. Chance gives 50%. Its lowest checkout coverage for either wallet across those conditions was **88.54%**. Under the same pricing schedule, a separate observer given only the number of purchases in a linked return for 30 attempts reached 62.09% balanced accuracy in its most revealing case. [Matched checkout measurements](ct-closed-issuance.md)

A follow-up varies the fraction of returns each group receives and measures the effect of missed payments on both fee burden and privacy. [Return delivery and claim counts](ct-return-participation.md)

## How much of the fee budget would have to move?

Each balance group has 32 wallets. Sixteen wallets in each group send confidentially. The groups receive the same invoices and attendance weights. A flat amount per funded wallet gives the smaller group half the return. An equal amount per completed purchase divides returns according to completed purchase counts. The third policy returns fees in proportion to the amount paid. Returns arrive after checkout, holding selection, fees and completions fixed.

The rehearsal allocated **6.173464438113 BTH** in awards from **7.716830547735 BTH** in gross fees. The remaining **1.543366109622 BTH** was burned. Across 32 assignments of sending routes, ordinary wallets received 35.53–36.36% of gross fees when opening grants traveled natively and 27.99–28.67% when they traveled confidentially. Other awards went to mining outputs and the grant funder’s change. The diary calculation treats the two modeled groups as financing all gross fees and scales the rehearsal’s award shares to that amount. [Award recipients and grant financing](ct-award-wallet-routing.md)

| Pricing study | Annual comparisons | Equal per wallet, fits all-network award budget | Equal per purchase, fits all-network award budget | Proportional to fees paid, fits all-network award budget |
| --- | ---: | ---: | ---: | ---: |
| Certified verification prices | 408 | 245 | 266 | 0 |
| Closed-epoch cache prices | 480 | 260 | 434 | 0 |

No policy closed the burden gap using only the ordinary wallets’ existing combined awards in any case or route assignment. Returning the same fraction of fees to each payer preserves their relative burdens until the refund reaches 100%. Each count above measures one year, one invoice source and one set of prices. The two studies reuse the diary data and describe sensitivity to different prices. [All annual results](generated/ct-fee-return-budget.csv)

The next table holds the 2025 lower-group invoices, individually weighted fee factors and the higher Linux two-input price fixed. The two equal-return columns give the minimum share of **gross fees** needed to reach parity when that is the only return to ordinary wallets. The last column gives the share of **all awards** that would have to move to equal per-purchase returns if the rest followed the original routing. That column uses native opening grants, 32 routing assignments and the expected distribution of balance labels within each route.

| Fresh lookups | Purchases paid, 100 / 200 BTH | Fee/tag balanced accuracy | Count alone, 30 attempts | Equal per wallet | Equal per purchase | Awards replaced, per purchase |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0% | 70.02% / 78.03% | 69.96% | 68.57% | 56.24% | 67.14% | 64.85%–65.78% |
| 25% | 62.44% / 50.32% | 76.63% | 72.29% | 84.75% | 64.08% | 69.68%–70.04% |
| 100% | 62.44% / 44.92% | 70.34% | 79.54% | 83.96% | 56.37% | 57.48%–57.91% |

Under fresh lookups, the per-purchase return needed a smaller share of fees because the 200 BTH wallet completed fewer purchases. The later transfer gave no help with the declined invoices. Across this table, an observer who saw the fee and the public output origin tag identified the balance group well above chance even before observing any award.

## What a linked payout count reveals

The count experiment models a buyer offered one independently drawn invoice on each of 1, 7 or 30 days. Each draw resets the opening portfolio, as in the checkout study. The observer knows the number of attempts and sees the number of completed purchases from a linked batch return. It gives the groups equal prior probability, trains each group’s completion rate on the equally weighted 2023 and 2024 panels, and classifies a count by its binomial likelihood. The score uses the held-out 2025 rates and sums over every possible count. A single flat credit to every enrolled wallet gives the same count for each group under full participation.

At the higher Linux price with all lookups fresh, the count alone yielded **79.54%** balanced accuracy after 30 attempts, compared with **70.34%** for the separate observer of fees and origin tags on completed payments. At the four price settings that met the fixed-rate economic tests below, the highest count-only score was **62.09%**. The count and checkout observers receive different records. Their joint accuracy is unmeasured. Actual shopping frequency, serially correlated purchases, enrollment and the visibility of a claim would change what the count reveals.

## One return rate across different spending conditions

For each of the eight prices per mixed-input rule, the simulation requires the same fraction of all awards to be redirected across both invoice sources, three diary years and five cache miss rates. It preserves the original allocation of the remaining awards. It checks every balance-label assignment consistent with equal confidential adoption in each of the 32 routing replays for each grant route. A setting qualifies if the smaller group pays no more in net fees per opening BTH and both groups pay nonnegative net fees.

All four qualifying prices used the lower 0.0025 BTH size unit and individually weighted input factors. The higher unit was 0.025 BTH. Paying equal amounts per funded wallet required redirecting 84.95–85.37% of awards across the four settings. Paying per completed purchase required 85.05–85.47%. Mining outputs and the external funder would retain at most about 15% of their previous award income under this proportional reduction. With the lower Linux two-input price, the per-purchase threshold was 85.13%. Its worst balanced accuracy and coverage are quoted above. These figures give the worst privacy and checkout outcomes over the 2025 panels, with the observer trained on 2023–24. They give no estimate of the cost of operating validators or miners. [All fixed settings](generated/ct-fee-return-settings.csv)

Let the smaller wallets pay share `s` of all gross fees and receive share `q` of a return budget `b`, also measured in gross fees. Parity requires `2(s − bq) ≤ (1 − s) − b(1 − q)`. The simulation solves that inequality with exact fractions of the published nine-decimal annual inputs. For partial replacement it interpolates each group’s receipt between the old allocation and the new one. Since allocations vary linearly with the replacement fraction, sorting wallet awards within each route gives the exact endpoints needed to test every eligible assignment. Each scenario uses the same measured network award fraction.

## Could wallets wait for the return?

The separate 72-hour cash-flow replay keeps the 171 opening-grant batches and every ordinary debit and credit in recorded block order, withholding all awards until after the last payment. The 64 rehearsal wallets started with grants totaling 0.8 BTH each. Every one of the **22,240 sender debits** was covered by the sender’s aggregate balance. The lowest remaining balance immediately after a debit was **0.345 BTH**. In the observed chain 17,871 payments spent award outputs. Constructing replacement inputs, paying for claim delivery and confirming those payments on a modified ledger remain untested.

Giving the entire network award pool to these wallets produced a net fee credit for every wallet under all three rules. The external grant funder had paid 2.527630547735 BTH of the network fees. Restricting the wallets’ pool to their own pro rata financing left 4.151359999949 BTH available for return. All 64 then paid positive net fees under every rule. Each allocation conserves picocredits and assigns any rounding remainder in wallet-number order among tied claims. The cash-flow replay uses the rehearsal’s equally funded accounts. The 100 and 200 BTH portfolios belong to the separate diary comparison. [Wallet-by-wallet amounts](generated/ct-fee-return-cashflow.json)

A flat wallet payment assumes a way to establish eligibility for one payment per economic wallet. A per-purchase payment assumes a way to recognize eligible purchases and privately deliver the return. The exercise supplies wallet and purchase labels from its controller. Actual claim participation, changes in purchase behavior, proof costs, and other disclosures from claim timing or amounts are unmeasured. The study leaves both fee rules and the award design open.

## Reproduction

Both commands use the checked-in rehearsal and diary results and run offline with Python 3.10 or newer.

```sh
python3 scripts/research/ct-economics/test_fee_return_budget.py
python3 scripts/research/ct-economics/fee_return_budget.py --check
```
