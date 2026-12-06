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

## Would these receipts have enough decoys under measured timing?

The native 72-hour rehearsal recorded 22,411 indexed transactions. Its first 7,760 blocks form 97 disjoint 80-block windows. Of those, 88 contained at least sixteen arrivals. One timing control spreads sixteen orders through each window by selecting the midpoints of sixteen equal-count groups of arrivals. Another takes the middle sixteen consecutive arrivals. Both use recorded transaction heights and keep the same orders and first-round funding decisions from the single-output passive-merchant market.

For each smaller customer's change, the calculation enumerates every possible wallet window at age 79. Each cell weights the 88 eligible native windows, the eight market seeds and the eight smaller wallets equally. The two synthetic timing controls each have a single arrival schedule. The table gives the chance that the customer can assemble a one-input ring from these first-round payments.

| Timing of the sixteen orders | Median span in blocks | Neither group capped | Only larger wallets capped |
|---|---:|---:|---:|
| Same block | 0 | 100.00% | 62.50% |
| Five blocks apart | 75 | 0.00% | 0.00% |
| Spread across native arrivals | 75 | 0.00% | 0.00% |
| Sixteen consecutive native arrivals | 5 | 72.53% | 26.30% |

The middle sixteen native arrivals typically spanned five blocks. The smaller wallets' chance of forming a ring then fell from 72.53% to 26.30% when larger wallets used their ceiling. Spreading the same sixteen orders through the native window yielded zero under both policies at this age. The native trace measures when a controlled workload arrived. It supplies no observations of confidential origin or buyer wealth. These probabilities condition on the same payments going through, without repricing them at the shifted times or adding later purchases. [Native transaction counts](generated/ct-native-traffic.csv) · [Campaign and workload scope](ct-wallet-repeat-purchases.md#applying-the-timing-of-a-measured-workload)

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

### How often does the public fee distinguish the two groups in another market?

An observer learned the public fee frequencies for smaller and larger wallets from seven seeds, then guessed the opening balance group of each settled payment in the eighth. Each seed took a turn as the test. The score averages the percentage correctly identified in each wealth group, then averages the eight tests. A hidden group chosen by a fair coin scores 50%. Both timings and all twelve rounds contribute. The observer knows that the purchase is 5 BTH and both groups have the same ceiling. It sees the fee in the first column for each unit and can also see input and output counts in the second. Each guess uses one payment. Ties and previously unseen public values earn half credit.

| Opening inventory known to observer | Candidate 0.25, fee | Candidate 0.25, fee and counts | Research 0.025, fee | Research 0.025, fee and counts |
|---|---:|---:|---:|---:|
| One output | 50.00% | 50.00% | 70.52% | 70.52% |
| Ten equal outputs | 50.00% | 62.47% | 83.11% | 89.19% |
| 10 BTH per output | 50.00% | 62.99% | 62.04% | 62.04% |
| All three pooled | 50.00% | 62.19% | 62.05% | 63.61% |

At the research unit, the observer using the fee and counts correctly distinguished the two groups 89.19% of the time in markets known to start with ten equal outputs. When the opening design was hidden and all three designs were pooled for training and testing, the score fell to 63.61%. At the candidate unit every settled payment in these panels reached the same 0.5 BTH fee. The counts still distinguished the groups 62.19% of the time with inventories pooled. These scores measure generalization across random seeds under the stated purchase and inventory assumptions. The distribution of customer inventories on a live network is unknown.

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

## What two customers could actually spend on the private chain

Five private validators continued from the earlier checkpoint at height 17,359. During the next thirteen blocks two wallets paid each other 36 BTH in thirteen transfers, creating 26 old-origin outputs. The smaller supplier held 17,927.293841569792 BTH in 361 outputs at the checkpoint. The larger held 849,996.987683139584 BTH in 17,000 outputs. Both paid 0.706158430208 BTH for a 1 BTH payment from a 50 BTH input. Twelve transfers were for 1 BTH and one was for 24 BTH. Total fees for the thirteen transfers were 9.180059592704 BTH.

An early comparison wallet used the same public test key as the larger supplier. Its one-approval purchase after 33.74 seconds spent a 50 BTH mining reward. The receipt-spending test used a newly derived account. Independent full-history scans found it empty before its 24 BTH deposit at height 17,381. The original customer still held 22.490478333952 BTH in two change outputs. Each then tried an uncapped 1 BTH payment at scheduled block ages. The committee certified one new block during each successful fee review. The producer then paused until the customer approved.

| Source tested | Ages with no funded quote, blocks | First funded quote age | Settlement height | Fee, BTH | Review, seconds | Approvals |
|---|---|---:|---:|---:|---:|---:|
| Earlier customer change | 100, 200, 360, 400, 420, 440, 460, 480, 500, 520, 540 | 560 | 17,885 | 0.5 | 33.30 | 1 |
| New customer receipt | 12, 60, 100, 140, 180 | 220 | 17,603 | 0.5 | 34.45 | 1 |

With the observed traffic, the first possible one-input ring window occurred at age 160 for the new receipt and age 460 for the earlier change. If the only new payment had been the new customer’s deposit, that receipt would first have had a possible window at age 1,160. Keeping only the five payments at the starting checkpoint gives age 600 for the earlier change. A possible window can still be missed by the wallet’s random draw.

For the earlier customer change, 13/57 possible age windows could supply nineteen decoys at the successful quote. The history retaining only the earlier transfers supplied them in 0/57. Its signed ring used 17 decoys from the thirteen-transfer sequence, owned there by 2 known fixture accounts.
All nineteen decoys in that ring had verified fixture owners (10 from the larger supplier, 8 from the smaller supplier, 1 from the original customer).

For the new customer receipt, 7/23 possible age windows could supply nineteen decoys at the successful quote. The history retaining only the earlier transfers and this customer's deposit supplied them in 0/23. Its signed ring used 17 decoys from the thirteen-transfer sequence, owned there by 2 known fixture accounts.
Ignoring only the mistaken control payment's two outputs left 6/23 possible windows. Ignoring only the thirteen-transfer sequence left 0/23. Each calculation keeps the other observed outputs fixed.
All nineteen decoys in that ring had verified fixture owners (10 from the smaller supplier, 9 from the larger supplier).

The two operating systems restored the same closing snapshot at height 17,885 and verified 527 consecutive quorum certificates, 17 new payments, their exact fees and the spent outputs. Owner counts use private fixture openings. A successful twenty-member ring on this chain establishes spendability under the recorded traffic. The number of independent owners behind comparable mainnet rings remains unknown. [Certified rehearsal evidence](../operations/testnet-stress-evidence/2026-12-06-ct-funded-turnover.json)

## What the launch decision can use

Three questions currently have different answers in the evidence.

| Decision | Evidence available before launch |
|---|---|
| Publish the proportions of sources in a mixed payment? | In the matched mixed-input study, exact public proportions and hidden amount weights charged identical fees. At a known 10 BTH input total the public proportions revealed all 4.25 modeled bits about the split. The rounded fee under hidden weights revealed 2.72 bits. [Mixed-input comparison](https://github.com/botho-project/botho/blob/d6209420/docs/research/ct-privacy-progressivity.md) |
| Will larger households pay a higher effective rate? | In this funded domestic market the sign of the difference changed with opening denominations and the size fee. Other customers' fee limits also affected which purchases were possible. Actual household denominations, transaction timing and the relationship between origin and wealth are still unknown. |
| Does fee collection reduce wealth concentration? | Five-validator draws in the payout study included mature native awards while excluding the mature confidential outputs examined. The separate native simulation attained a 0.05 Gini reduction at both ten and twenty years in zero of twelve paired runs. The funded market here measures gross fees and balances before payouts. [Payout evidence](https://github.com/botho-project/botho/pull/2078) · [Long-run benchmark](https://github.com/botho-project/botho/blob/d6209420/docs/research/ct-privacy-progressivity.md) |

Keeping the exact source split private preserves the measured fee incidence in that mixed-input comparison. Selecting an aggregation rule still requires an authenticated calculation over the inputs and an assessment of the information in the resulting public fee. In the domestic market, smaller households' ability to buy changed even at the same fee rule and starting wealth. Both missing purchases and actual payout recipients matter when comparing progressivity claims.

## Model and reproduction

The initial public history holds one native reward per block from 15,280 through 17,279. At every other height from 16,480 through 16,678 it also holds sixteen two-output transfers. Households own selected initial receipts from those transfers. The private amounts and ownership of these opening endowments are assumptions. In each pair of households the model uses the same receipt opportunity heights for the two opening wealth levels. The seed varies the ages of their opening receipts. All inventory variants have the same opening output identifiers, heights and weights in the selector. The model prices orders without creating cryptographic commitments or signatures.

Orders begin at height 17,290, last twelve rounds and repeat every 80 blocks per household. The staggered schedule spaces the sixteen orders in a round five blocks apart. In the batch schedule every buyer quotes against the same parent before any order from that batch settles. Each round permutes the sellers so each household has one opportunity to sell and one to buy. The passive-merchant control retains the same amounts and order times. Each order uses the candidate wallet's automatic selection, disjoint rings, fee kernel and rounding. The model adds only payments it can fund. The next block includes each accepted quote and makes its outputs public. New mining rewards have a different origin and cannot supply decoys for these purchases.

The harness uses fixed 5 BTH demand, common seeds for paired comparisons and no exogenous old-origin traffic after the opening state. It models a closed group of domestic-origin outputs. Real customers may choose different prices, goods, trading partners and payment times. Merchant timing, household denominations and the prevalence of fee ceilings remain unmeasured in a representative population. The study does not assign lottery proceeds, price verifier work or resolve the mixed-class aggregation decision. [Mixed-class privacy and fee study](https://github.com/botho-project/botho/pull/2077)

macOS ARM64 and offline Linux ARM64 on the same physical host produced identical uncompressed CSV bytes with SHA-256 `81a99d3921b14cd205133e56dd8c643c61be40c3c7c36c1da8fb0822fb3475ad`. The runner exports the committed checkout to a temporary source tree and changes the single size-fee unit there for each hypothetical price. The candidate unit is 0.25 BTH. An independent reader checks each transfer's amount, each recipient's credits and each closing balance. A hosted Linux runner also reproduced every order byte for byte at commit `38464b0b`. [Hosted market replay](https://github.com/botho-project/botho/actions/runs/47595864380/job/145912589740)

```sh
python3 scripts/research/ct-economics/repeat_fee_units.py /tmp/ct-market.csv --market --release
python3 scripts/research/ct-economics/funded_market_tables.py /tmp/ct-market.csv --check-report docs/research/ct-funded-market.md
python3 scripts/research/ct-economics/market_receipt_timing.py /tmp/ct-market.csv docs/research/generated/ct-native-traffic.csv --check-report docs/research/ct-funded-market.md
```

The figure uses Matplotlib and can be regenerated with `python3 scripts/research/ct-economics/plot_funded_market.py docs/research/generated/ct-funded-market.csv.gz docs/research/generated/ct-funded-market.png`.
