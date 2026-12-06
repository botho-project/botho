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

## What if larger balances also mean larger spending wallets?

Giving both groups the same fraction of their opening balance to spend narrowed the fee gap in the 2025 diary when a mining reward appeared in the newer-origin ring. It also made the buyer's balance group easier to infer from one payment. The comparison below keeps the purchase diary, the two origin-share distributions, the eight public bands and the hypothetical 0.025 BTH size unit fixed. Both buyers start with two receipts. Amounts available for the day are 50 / 50 BTH in the first two rows and 50 / 100 BTH in the last two. The modeled opening balances used to measure burden stay at 100 / 200 BTH throughout.

| Spendable BTH, lower / higher | Members of newer ring | Purchases covered, lower / higher | Lower / higher gross fee burden | 2025 balance-group prediction | Majority baseline |
|---|---|---:|---:|---:|---:|
| 50 / 50 | Ordinary receipts | 84.74% / 84.16% | 1.57× | 56.18% | 56.13% |
| 50 / 50 | Includes a reward | 84.53% / 84.10% | 1.63× | 54.91% | 56.18% |
| 50 / 100 | Ordinary receipts | 84.74% / 84.32% | 1.57× | 57.04% | 56.18% |
| 50 / 100 | Includes a reward | 84.53% / 84.08% | 1.39× | 69.97% | 56.17% |

For the 50 / 100 BTH pair, the reward lifts the minimum fee factor for the newer ring. Gross fees for 100 buyer-days rise from 4.35 to 7.55 BTH even as the groups' burdens move closer together. The predictor uses public fees, origin tags and input count, with its guesses fixed using 2023–24. Its advantage over the majority baseline rises by **12.94 percentage points**. The middle 95% of 999 paired resamples of the 826 held-out respondents put the increase between 9.97 and 15.56 points. The gross burden ratio fell by 0.18, with a resampling interval of −0.29 to −0.06. These intervals describe sampling variation in the 2025 diary under the stated assumptions.

At the candidate 0.25 BTH size unit, the same 50 / 100 BTH reward-ring case covers only 13.63% / 18.06% of planned purchases under the 10%-of-invoice fee ceiling. Across all 192 combinations of wallet size, ring composition, fee unit and pricing rule, zero yielded equal or lower gross fees per BTH of opening balance for the lower group in all three years. The sole 2025 case reaching that threshold used ordinary single-origin payments and covered only 11.38% / 17.80%. A result near parity can therefore reflect which purchases were priced out.

The new simulation evaluates 25%, 50%, 75% and 100% of the lower group's modeled opening balance. The higher group either receives the same amount or the same percentage of its own balance. Both groups face the same two equally likely older-origin shares, set by 1 BTH or 48.293841569792 BTH against 50 BTH of newer funds. Amounts are rescaled into two spendable receipts. The ring comparison varies the presence of a 100%-tagged reward alongside the newer receipts, including when the wallet spends later change. There is no assumed buyer ownership of the reward. Each scenario assumes that a suitable ring exists and change becomes spendable by the next distinct reported minute. The calculations exclude lottery payouts and merchant fee pass-through. The diary records purchases and checking balances. It does not measure Botho wallet sizes, ring composition or actual buyer disclosure. [All 192 settings and paired resamples](generated/ct-liquid-wallets.json) · [Reproducible simulation](../../scripts/research/ct-economics/liquid_wallets.py)

A first-purchase follow-up measured the rings selected for two certified supplier payments and replayed wallet choices against recorded block traffic. [Ring availability, fee incidence and public disclosure](ct-ring-checkout.md)

## Calculation and limits

The starting fees come from 192 settings for each of three diary years. Both groups receive the same hypothetical distribution of older receipts. Each counterfactual spreads its fee pool evenly across five or fifty blocks and returns 80% of fees. Each block draws four distinct tickets uniformly from one of five certified rehearsal inventories. The fifty-block run repeats those five inventories ten times with independent draws. The study enumerates the possible counts of winners in each group and their probabilities. Group assignments, independent draws, equal fees per block and repeating inventories are modeling assumptions. The rehearsal identifies the fixture wallets that controlled eligible outputs. Household ownership on a future mainnet remains unknown.

With equal numbers of buyer-days and a two-to-one opening balance ratio, parity requires twice the lower group's awards minus the higher group's awards to cover twice its gross fees minus the higher group's gross fees. A winning ticket for the lower group contributes two shares to that difference. One for the higher group subtracts one share. Each horizon divides the same total awards into equal shares. The calculation uses fractional BTH and checks that rounding in the published gross fee ratio cannot change the integer winner threshold. Actual blocks use integer picocredits. The experiment covers buyer fees and excludes supplier price changes, new eligibility for confidential receipts and the effects of changing the fee rule on mining.

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/liquid_wallets.py /tmp/botho-surveys --check
python3 scripts/research/ct-economics/test_diary_fee_returns.py
python3 scripts/research/ct-economics/diary_fee_returns.py --output /tmp/diary-fee-returns.json
```
