# Do fee awards make mixed-input payments progressive?

With eight public tag bands and independent ownership of old receipts, the lower-balance group paid 3.126 BTH in gross fees per 100 combined buyer-days in the 2025 diary. The higher-balance group paid 3.810 BTH and started with twice the balance. Owning just the notes that funded checkout gave each group less than 0.00024 BTH back in expectation. Under that ownership assumption, even the most favorable sequence of winners leaves the lower group paying more per BTH of opening balance. [Shopping-day prices](ct-mixed-change.md) · [Certified ticket inventories](ct-settled-fee-returns.md)

The table holds the 2025 purchases, gross fees and size unit of 0.025 BTH fixed. Each row assigns ownership of the eligible native outputs. A buyer in the lower group starts with 100 BTH and a buyer in the higher group with 200 BTH. Net fees are expected group totals across 50 buyer-days apiece. The last two columns give the probability that the lower group pays an equal or smaller fraction of its opening balance.

| Eligible native tickets | Lower net fees, BTH | Higher net fees, BTH | 5 fee-bearing blocks | 50 fee-bearing blocks |
|---|---:|---:|---:|---:|
| All tickets held outside the two groups | 3.126 | 3.810 | 0% | 0% |
| Only the two original funding baskets belong to buyers | 3.126 | 3.809 | 0% | 0% |
| Original payer's tickets belong to lower group, supplier outside | 2.972 | 3.810 | 0.0166% | <0.0001% |
| Original payer's tickets belong to lower group, supplier's to higher | 2.972 | −1.585 | <0.0001% | <0.0001% |
| Tickets divided equally, odd ticket outside | 0.352 | 1.036 | 58.79% | 69.02% |
| Tickets divided in proportion to starting balances, rounded to whole tickets | 1.277 | 0.110 | 9.18% | 0.00064% |

An equal ticket split gives the lower group the smaller expected net burden in all 192 fee and availability settings in 2025, but in just 40 of the 192 settings in 2024. In the eight-band case, the chance of the lower group paying the same or less over 50 blocks falls from 88.51% in 2023 to 26.18% in 2024 and rises to 69.02% in 2025. Proportional tickets return roughly the same amount per BTH of opening balance to both groups, preserving the original gap in expectation. Negative net fees mean a group takes home more in awards than it paid in fees.

Fee receipts and payment privacy measure different things here. In the eight-band 2025 checkout case, 84.77% and 84.05% of intended purchases were covered. A classifier trained on 2023–24 public payment features guessed the buyer's balance group correctly on 56.02% of covered purchases, against a 56.09% training-majority baseline. The public tag still disclosed a 12.5 percentage-point interval for the older input's value share. The study credits awards after checkout. Spending paths and the public records they produce therefore stay fixed across ticket assignments. The classifier has no identified winner or linked transaction history. [Held-out observer and alternative ownership assumptions](ct-mixed-change.md)

## How many tickets would buyers need?

Let *L* and *H* be the two groups' shares of all eligible tickets, weighted by the fees awarded in each block. Tickets held outside the groups contribute to neither share. With gross group fees *Fₗ* and *Fₕ* and an award pool *P*, equal or lower expected net fees per unit of opening balance for the lower group require **2L − H ≥ (2Fₗ − Fₕ) / P**. The factor of two comes from the modeled 100 and 200 BTH opening balances. This threshold concerns expected payouts. Individual draws still vary.

| Diary year, eight bands at 0.025 BTH | Minimum lower group's ticket share if the two groups own all tickets | Minimum combined share of all tickets if the two groups own equal numbers |
|---|---:|---:|
| 2023 | 45.72% | 74.30% |
| 2024 | 52.41% | Unreachable (would require 114.48%) |
| 2025 | 48.01% | 88.03% |

In the 2025 case, if other holders own half the tickets, the lower group needs 62.68% of the tickets left for the two buyer groups to reach parity in expectation. Thus an equal split *between buyers* only helps under particular assumptions about who else is eligible. An empirical check needs the groups' shares of all eligible tickets as well as their purchases and opening balances. The rehearsal supplies the inventory size and award mechanism, while future buyers' shares remain unknown.

The fee unit changes which purchases enter that calculation. At the candidate unit of 0.25 BTH, the same eight-band rule covered 13.74% of the lower group's intended 2025 purchases and 18.01% of the higher group's, under the study's 10%-of-invoice fee ceiling. At the hypothetical 0.025 BTH unit, the corresponding figures were 84.77% and 84.05%. The award arrives after checkout, so it cannot bring an unaffordable purchase under that ceiling.

## Calculation and limits

The starting fees come from 192 settings for each of three diary years. Both groups receive the same hypothetical distribution of older receipts. Each counterfactual spreads its fee pool evenly across five or fifty blocks and returns 80% of fees. Each block draws four distinct tickets uniformly from one of five certified rehearsal inventories. The fifty-block run repeats those five inventories ten times with independent draws. The study enumerates the possible counts of winners in each group and their probabilities. Group assignments, independent draws, equal fees per block and repeating inventories are modeling assumptions. The rehearsal identifies the fixture wallets that controlled eligible outputs. Household ownership on a future mainnet remains unknown.

With equal numbers of buyer-days and a two-to-one opening balance ratio, parity requires twice the lower group's awards minus the higher group's awards to cover twice its gross fees minus the higher group's gross fees. A winning ticket for the lower group contributes two shares to that difference. One for the higher group subtracts one share. Each horizon divides the same total awards into equal shares. The calculation uses fractional BTH and checks that rounding in the published gross fee ratio cannot change the integer winner threshold. Actual blocks use integer picocredits. The experiment covers buyer fees and excludes supplier price changes, new eligibility for confidential receipts and the effects of changing the fee rule on mining.

```sh
python3 scripts/research/ct-economics/test_diary_fee_returns.py
python3 scripts/research/ct-economics/diary_fee_returns.py --output /tmp/diary-fee-returns.json
```
