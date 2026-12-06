# Who receives a confidential fee return?

A ten-percentage-point difference in delivery reversed the result of the matched-invoice simulation. When the 100 BTH wallets received 90% of their per-purchase returns and the 200 BTH wallets received all of theirs, **none of the 16 price settings** could equalize the two groups’ expected fee burden, even with the entire award budget available. When both groups received 90%, four of the eight prices using individually weighted input factors could still meet the target. The scenario rates measure sensitivity. Actual wallet participation and payout delivery have yet to be measured. [Full-delivery study](ct-fee-return-budget.md)

The comparison holds purchase offers and completions fixed. Both groups contain 32 wallets and receive the same invoices. A price qualifies if one share of network awards can make the smaller group’s expected net fees per BTH of opening balance less than or equal to the larger group’s, while keeping both groups’ net fees nonnegative. The same share must work in all 30 combinations of diary year, invoice panel and closed-origin cache miss rate, across all previously tested award assignments. The uncollected share stays in reserve for the period. Each collected return pays the same amount per completed purchase. [Pricing inputs](ct-closed-issuance.md) · [Historical award assignments](ct-award-wallet-routing.md)

| Returns received, 100 / 200 BTH group | Qualifying prices, pooled wealth | Qualifying prices, weighted factors | Minimum award share at the lower Linux price with weighted factors and a 0.0025 BTH size unit |
| --- | ---: | ---: | ---: |
| 100% / 100% | 0 of 8 | 4 of 8 | 85.13% |
| 90% / 90% | 0 of 8 | 4 of 8 | 97.51% |
| 90% / 100% | 0 of 8 | 0 of 8 | No share qualifies |
| 100% / 90% | 4 of 8 | 6 of 8 | 75.52% |

At that Linux price, redirecting the entire award pool requires **at least 94.15% delivery to the smaller wallets when the larger wallets collect everything**. Redirecting 90% of the pool raises the required delivery to **97.87%**. With equal delivery rates, the corresponding minima are 88.29% and 95.74%. These are break-even estimates for expected group fees. The near-100% award shares leave little of the rehearsal’s prior distribution for other recipients. [All price and delivery combinations](generated/ct-return-participation.csv) · [Delivery thresholds](generated/ct-return-delivery-thresholds.csv)

## What a linked claim count reveals

Consider a party that can associate 30 separate offers with one wallet and observe the number of returns it receives, including zero. The study gives that party equal prior probabilities for the two opening-balance groups. It uses the average completion rate from 2023 and 2024 to assign a group, then scores predictions on the 2025 panels. The table reports the highest balanced accuracy over the ten invoice and cache conditions for the same Linux price. A chance prediction scores 50%. The conditions producing a maximum can differ by column. [Underlying observations and simulated scores](generated/ct-return-participation.csv)

| Returns received, 100 / 200 BTH group | Each completed purchase independently receives its return | A participating wallet receives every eligible return |
| --- | ---: | ---: |
| 100% / 100% | 62.09% | 62.09% |
| 90% / 90% | 54.13% | 60.88% |
| 90% / 100% | 96.38% | 64.52% |
| 100% / 90% | 94.90% | 55.00% |

For independent delivery, the count follows a binomial distribution with per-offer probability equal to the product of checkout coverage and delivery. In the wallet-participation case, a wallet participates with the stated probability and otherwise records zero. Both models produce the same expected returns. They give different probabilities to seeing a handful of returns, a long series, or none. Both assume independent offers conditional on the wallet’s group and participation status. Actual households can have correlated purchases, different fee limits and different collection behavior. Unlinkable returns or an observer who cannot see the offers or zero counts would require a different measurement.

The study leaves the two fee rules open. A private wallet trial can measure delivery by starting balance under matched invoices and record which claim information each participant can see. The results use published rehearsal inputs and projections for candidate taxes. There is no observation of mainnet households in this comparison.

A follow-up reconciles the native awards that rehearsal wallets spent and charges the cost of separate confidential payouts to the award pool. [Delivery costs and award spends](ct-return-spending.md)

## Reproduce

These commands read the checked-in annual incidence, award budgets and ranked-wallet assignments. They use Python 3.10 or newer and require no network access.

```sh
python3 scripts/research/ct-economics/test_return_participation.py
python3 scripts/research/ct-economics/return_participation.py --check
```
