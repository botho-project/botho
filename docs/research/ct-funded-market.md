# How other wallets' fee ceilings affect confidential purchases

A customer can lose the ability to spend change when other customers decline fees. Sixteen funded households each tried twelve 5 BTH purchases after their origin epoch closed. At the lowest studied size fee, imposing a 10% ceiling only on the larger wallets reduced purchases by the uncapped smaller wallets from 3,967 to 3,714 out of 4,608. The entire difference occurred in markets where each household initially held a single output. The smaller wallets had fewer outputs of the right age and origin to use as decoys.

The fee rule and all starting balances were identical across that comparison. The effect persisted when merchants kept every payment and returned nothing to the households. Across the full experiment there were 221,184 orders and 1,152 market histories, each containing eight 100 BTH households and eight 1,000 BTH households. Every paid order spent funded outputs. Each account and the whole market reconciled in picocredits after every round. [All orders, compressed CSV](generated/ct-funded-market.csv.gz) · [Earlier single-wallet study](ct-wallet-repeat-purchases.md)

## A fee decision can change someone else's ability to pay

At a size fee of 0.025 BTH the table compares four assignments of the 0.5 BTH wallet ceiling. Each cohort tried 4,608 purchases per row. A wallet recorded an over-ceiling refusal if it found a funded quote with an excessive fee. An unavailable set means it could not find suitable inputs and rings for its order on that draw.

| Sellers | Wallets using a ceiling | Smaller paid | Smaller over ceiling | Smaller unavailable | Larger paid | Larger over ceiling | Larger unavailable |
|---|---|---:|---:|---:|---:|---:|---:|
| Passive merchants | Neither | 3,967 | 0 | 641 | 3,965 | 0 | 643 |
| Passive merchants | Smaller | 3,967 | 0 | 641 | 3,965 | 0 | 643 |
| Passive merchants | Larger | 3,714 | 0 | 894 | 3,543 | 441 | 624 |
| Passive merchants | Both | 3,714 | 0 | 894 | 3,543 | 441 | 624 |
| Participating wallets | Neither | 3,967 | 0 | 641 | 3,965 | 0 | 643 |
| Participating wallets | Smaller | 3,967 | 0 | 641 | 3,965 | 0 | 643 |
| Participating wallets | Larger | 3,714 | 0 | 894 | 3,579 | 405 | 624 |
| Participating wallets | Both | 3,714 | 0 | 894 | 3,579 | 405 | 624 |

Setting only the smaller wallets' ceiling left their purchase count unchanged. Setting only the larger wallets' ceiling accounted for the entire 253-purchase reduction. Across the eight seeds the smaller cohort lost between zero and 83 purchases. In the passive-merchant control, a different buyer's decision can affect a household only through the public outputs available for its rings. The smaller wallets cannot receive sale proceeds in that control. Their losses were 240 orders when purchases came in the same block and 13 when orders came five blocks apart.

For the same-block, single-output, passive-merchant case the table shows exactly when the difference arose. In seeds 2, 4 and 6 the larger wallets' ceiling reduced the first settlement from 16 payments to nine. Those nine payments created 18 outputs. Each customer's change could draw at most 17 other outputs from that block, two short of the wallet minimum. At the next purchase the older epoch-zero mining rewards were outside every allowed age window. All eight smaller customers missed their next purchase. Seed 7 produced exactly 20 outputs. All eight smaller customers paid again.

| Seed | First-block outputs, neither capped | Smaller customers paying in round two, neither capped | First-block outputs, larger capped | Smaller customers paying in round two, larger capped |
|---:|---:|---:|---:|---:|
| 0 | 32 | 8 | 22 | 8 |
| 1 | 32 | 8 | 22 | 8 |
| 2 | 32 | 8 | 18 | 0 |
| 3 | 32 | 8 | 24 | 8 |
| 4 | 32 | 8 | 18 | 0 |
| 5 | 32 | 8 | 22 | 8 |
| 6 | 32 | 8 | 18 | 0 |
| 7 | 32 | 8 | 20 | 8 |

![Funded first-block outputs and next-round purchases for the same smaller wallets under two fee-ceiling policies](generated/ct-funded-market.png)

## Who pays higher fees and what an observer learns

These markets allow households to sell to one another. Both cohorts use the 10% ceiling. Each cohort tried 1,536 purchases per row. Paid rate is total fees divided by value delivered on paid purchases. The observer knows the purchase amount, opening inventory design, size fee and ceiling. The last two columns measure empirical mutual information about the buyer's opening balance group on one settled payment, using the public fee alone or the fee with input and output counts. The two timing schedules are pooled within each row.

| Size unit, BTH | Opening inventory | Smaller paid | Smaller paid rate | Larger paid | Larger paid rate | Fee alone, bits | Fee and counts, bits |
|---:|---|---:|---:|---:|---:|---:|---:|
| 0.25 | One output | 126 | 10.00% | 123 | 10.00% | 0.000 | 0.000 |
| 0.25 | Ten equal outputs | 1,423 | 10.00% | 1,462 | 10.00% | 0.000 | 0.126 |
| 0.25 | 10 BTH per output | 1,434 | 10.00% | 1,536 | 10.00% | 0.000 | 0.146 |
| 0.125 | One output | 126 | 5.00% | 123 | 5.00% | 0.000 | 0.000 |
| 0.125 | Ten equal outputs | 1,536 | 5.66% | 1,468 | 5.00% | 0.454 | 0.575 |
| 0.125 | 10 BTH per output | 1,536 | 5.66% | 1,536 | 5.88% | 0.068 | 0.103 |
| 0.025 | One output | 642 | 2.97% | 507 | 1.00% | 0.124 | 0.155 |
| 0.025 | Ten equal outputs | 1,536 | 1.66% | 1,536 | 6.42% | 0.662 | 0.731 |
| 0.025 | 10 BTH per output | 1,536 | 1.66% | 1,536 | 1.88% | 0.068 | 0.103 |

With ten equal outputs and the lowest size fee, every purchase succeeded. The larger wallets paid 6.42% and the smaller wallets paid 1.66%. The public fee alone conveyed 0.662 bits about an initially equally likely balance group. Including transaction counts raised that to 0.731 bits. Giving both groups 10 BTH denominations preserved full access, narrowed the fee rates to 1.88% and 1.66%, and reduced the information to 0.103 bits. With one opening output, the larger group paid a lower percentage and completed fewer purchases. At the middle size fee, even the ten-equal-output wallets reversed their ordering. The privacy measure describes these synthetic populations and observed fields. It leaves out historical linkage, real identity, context outside the ledger and the anonymity supplied by independently owned decoys.

## Purchases funded by sale proceeds

Each timing and fee combination below had 4,608 scheduled orders under the 10% ceiling. When other participants receive the payment, they may spend it on a later order. Passive merchants retain it outside the household group. Both versions add actual payment and change outputs to the public record. The final column gives the smallest and largest paired change in completed orders per seed when proceeds went to participants.

| Size unit, BTH | Order timing | Passive merchants, paid | Participants as sellers, paid | Paid using a sale receipt | Paid using prior change | Change in orders per seed |
|---:|---|---:|---:|---:|---:|---:|
| 0.25 | Five blocks apart | 2,829 | 2,927 | 260 | 255 | +6 to +19 |
| 0.25 | Same block | 3,155 | 3,177 | 464 | 253 | +0 to +4 |
| 0.125 | Five blocks apart | 3,123 | 3,130 | 259 | 166 | +0 to +4 |
| 0.125 | Same block | 3,195 | 3,195 | 256 | 238 | +0 to +0 |
| 0.025 | Five blocks apart | 3,254 | 3,254 | 256 | 186 | +0 to +0 |
| 0.025 | Same block | 4,003 | 4,039 | 292 | 948 | +0 to +12 |

At the candidate size fee and five-block spacing, paying other participants enabled 98 additional orders. At the lowest unit the same comparison yielded equal counts even though 256 purchases used sale receipts. In the same-block schedule under that lowest unit, sending purchases to participants added 36 orders. The columns for sale receipts and prior change can overlap on a multi-input transaction.

Over the same twelve rounds, buying and selling also moved coin balances between the two groups. The table averages totals per eight-household group across seeds at the lowest size fee with both ceilings. Net sales means payment principal received less payment principal sent. Subtracting fees gives the change in that group's coin holdings. Small differences between a displayed total and its components reflect rounding.

| Opening inventory | Timing | Smaller net sales, BTH | Smaller fees, BTH | Larger net sales, BTH | Larger fees, BTH | Total fees, BTH |
|---|---|---:|---:|---:|---:|---:|
| One output | Five blocks apart | -16.25 | 4.99 | +16.25 | 0.42 | 5.42 |
| One output | Same block | -32.50 | 6.91 | +32.50 | 2.75 | 9.65 |
| Ten equal outputs | Five blocks apart | +0.00 | 7.87 | +0.00 | 30.26 | 38.13 |
| Ten equal outputs | Same block | +0.00 | 8.08 | +0.00 | 31.34 | 39.43 |
| 10 BTH per output | Five blocks apart | +0.00 | 7.87 | +0.00 | 9.05 | 16.92 |
| 10 BTH per output | Same block | +0.00 | 8.08 | +0.00 | 9.05 | 17.13 |

With one opening output and same-block orders, the smaller cohort made 32.50 BTH more purchases than sales per market and paid 6.91 BTH in fees. Goods and services received in exchange have no value assignment in this model. Gross trade imbalances alone cannot measure welfare. The fee column measures payments into the protocol before any lottery payout. [Payout ownership study](https://github.com/botho-project/botho/pull/2078)

## Model and reproduction

The initial public history holds one native reward per block from 15,280 through 17,279. At every other height from 16,480 through 16,678 it also holds sixteen two-output transfers. Households own selected initial receipts from those transfers. The private amounts and ownership of these opening endowments are assumptions. In each pair of households the model uses the same receipt opportunity heights for the two opening wealth levels. The seed varies the ages of their opening receipts. All inventory variants have the same opening output identifiers, heights and weights in the selector. The model prices orders without creating cryptographic commitments or signatures.

Orders begin at height 17,290, last twelve rounds and repeat every 80 blocks per household. The staggered schedule spaces the sixteen orders in a round five blocks apart. In the batch schedule every buyer quotes against the same parent before any order from that batch settles. Each round permutes the sellers so each household has one opportunity to sell and one to buy. The passive-merchant control retains the same amounts and order times. Each order uses the candidate wallet's automatic selection, disjoint rings, fee kernel and rounding. The model adds only payments it can fund. The next block includes each accepted quote and makes its outputs public. New mining rewards have a different origin and cannot supply decoys for these purchases.

The harness uses fixed 5 BTH demand, common seeds for paired comparisons and no exogenous old-origin traffic after the opening state. It models a closed group of domestic-origin outputs. Real customers may choose different prices, goods, trading partners and payment times. Merchant timing, household denominations and the prevalence of fee ceilings remain unmeasured in a representative population. The study does not assign lottery proceeds, price verifier work or resolve the mixed-class aggregation decision. [Mixed-class privacy and fee study](https://github.com/botho-project/botho/pull/2077)

macOS ARM64 and offline Linux ARM64 on the same physical host produced identical uncompressed CSV bytes with SHA-256 `81a99d3921b14cd205133e56dd8c643c61be40c3c7c36c1da8fb0822fb3475ad`. The runner exports the committed checkout to a temporary source tree and changes the single size-fee unit there for each hypothetical price. The candidate unit is 0.25 BTH. An independent reader checks each transfer's amount, each recipient's credits and each closing balance.

```sh
python3 scripts/research/ct-economics/repeat_fee_units.py /tmp/ct-market.csv --market --release
python3 scripts/research/ct-economics/funded_market_tables.py /tmp/ct-market.csv --check-report docs/research/ct-funded-market.md
```

The figure uses Matplotlib and can be regenerated with `python3 scripts/research/ct-economics/plot_funded_market.py docs/research/generated/ct-funded-market.csv.gz docs/research/generated/ct-funded-market.png`.
