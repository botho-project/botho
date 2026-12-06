# Can the wallet pay the next merchant?

A wallet that had just paid 99.09 BTH still owned **99.681965452930 BTH**. At the same certified height it could not quote a 25 BTH purchase. The payment had left 99.585366279168 BTH in new change. Its only older receipt was worth 0.096599173762 BTH. Restoring all 17,468 blocks on macOS and Linux reproduced the balance and the refusal. Each client made 546 funding-history requests and stopped before approval. The other customer had only 0.094282313346 BTH left. [Closing wallet replay](../operations/testnet-stress-evidence/2026-12-06-ct-second-checkout.json) · [Original signed purchases](ct-matched-return-use.md)

## Two recorded purchases

We replayed the first two timed merchant invoices on **1,193 shopper-days** from the U.S. Diary of Consumer Payment Choice. There were 446 days in 2023, 369 in 2024 and 378 in 2025. Within each checking-balance panel both modeled wallets face the same prices, reported minutes and survey weights. We convert both dollar invoices using the previous day's checking balance and the established 100 or 200 BTH scale. A day with two qualifying purchases enters once. The second invoice consumes what the first left. [Survey eligibility and price conversion](../../scripts/research/ct-economics/checkout_sizes.py) · [Reported purchase times](ct-change-reuse.md)

One wallet starts with 100 BTH and the other with 200 BTH. Each receives one principal in the closed origin epoch, or two already mature payments of equal value. For the latter comparison we assign the two existing principal receipt heights to one customer in each alternative history. The wallet spends its older half first. Each first purchase occupies the final sale's two-output slot. Its observed heights, other public receipts and issuance stay fixed. The second purchase uses a single input, either the first purchase's change or the untouched half. A two-input fallback, a new deposit or a credit at another merchant could cover additional invoices. Opening a wallet with two mature notes presupposes someone funded both and allowed them to mature. [Wallet selection and pricing](../../botho-wallet/src/commands/ct1_send/discovery.rs)

The simulated first quote arrives at a block boundary. After the specified review, the payment enters the next block. The second wallet quote uses the parent available at the second reported minute. Two purchases reported in the same minute leave no confirmed first payment under this convention. We show zero- and 45-second reviews at fixed three-, five-, ten-, twenty- and forty-second block intervals. The candidate uses these timing tiers according to load. The simulation varies the interval and same-origin traffic separately, conditional on the first payment settling at its displayed price. [Timing tiers](../../botho/src/block.rs) · [All 720 scenario-years](generated/ct-second-checkout.csv)

The table uses the 2025 lower-balance invoice panel, five-second blocks, a 45-second review and the installed fee with no ceiling. Completion is the weighted share of all two-purchase days on which **both wallets** could make **both payments** by the recorded times. Fees are basis points of each wallet's opening balance, totaled across the two purchases on common completions. A shared random ring draw gives the paired wallets the same public funding conditions.

| Opening notes per wallet | Background payments of this origin after the first sale | Two purchases completed | Fees, 100 / 200 BTH wallet | Balance guess from second fee |
| --- | --- | ---: | ---: | ---: |
| One principal | Zero | 21.49% | 182.46 / 132.46 bp | 100.00% |
| One principal | One in each of the next ten blocks | 76.67% | 153.55 / 103.55 bp | 64.66% |
| One principal | One every tenth block through block 100 | 44.78% | 162.00 / 112.00 bp | 75.18% |
| One principal | Two in each of the next ten blocks | 82.58% | 152.61 / 102.61 bp | 63.53% |
| Two equal halves | Zero | 90.68% | 141.23 / 91.23 bp | 100.00% |

On the higher-balance invoice panel, the quiet-chain figures were 22.46% with a single principal and 96.80% with two halves. With forty-second blocks, quiet-chain change reached no second checkout across any of the three years. When each fee was limited to 10% of its invoice, two pre-funded halves covered both purchases for zero of the lower-panel 2025 days and 0.58% by weight on the higher panel. A mature receipt addresses timing. The installed size fee still prices out many small invoices. [Completion, fee limits and costs](generated/ct-second-checkout.csv)

## Who pays, and what the fee reveals

When the two wallets spend from comparable single receipts on this ledger, one native reward in a ring can increase the public fee. The calculation enumerates every uniformly offset age window. Within an eligible window it computes the chance that all 19 decoys are confidential outputs, sampling without replacement and excluding the real output. It prices each possible outcome, consumes the first principal and charges a second fee only when the second purchase is covered. The Rust comparison checks the modeled origin surcharge for 10,571 distinct note amounts against the wallet's own calculation. Every accepted first diary invoice left change at each price. [Window and fee calculations](../../scripts/research/ct-economics/second_checkout.py) · [Native fee regression](../../botho-wallet/tests/ct1_settlement/return_use.rs)

The observer learns the public fee frequencies of the two hypothetical portfolios from 2023 and 2024, then guesses the payer of completed 2025 second purchases. Balanced accuracy weights the two groups equally. If the observer can link the first and second purchases, the **first fee alone identified the modeled group in every evaluable setting**. The first input was one of two known face amounts and every eligible first ring included a native reward. The privacy results depend on the known portfolios and on what the observer can link. [Held-out fee results](generated/ct-second-checkout-privacy.csv)

On the common two-purchase days in the table, the groups would each need a 1 BTH credit to equalize the net fees per opening BTH. With two mature halves, this would use 61.79% of their combined fees if credits were free to deliver. Pricing one delivery to each wallet at the previously observed 0.706158430208 BTH raises that to **105.42%**. With one principal on the quiet chain the corresponding totals were 44.70% and 76.27%. The matched calculation uses only the shoppers' own fees and assumes full use of both credits. Periodic batching, funding from other transactions, a different delivery price or further charges when the recipients spend their credits change the budget. [Matched fee budgets](generated/ct-second-checkout.csv) · [Periodic delivery and spending](ct-matched-return-use.md)

## Lower validator prices on the same purchases

We repriced both checkouts at the proposed lower Linux validator price and a 0.0025 BTH size unit. The closed-origin one-input payment with change costs 0.006471477357 BTH before the origin surcharge at zero cache misses, or 0.057586584405 BTH at 100% misses. The exact-drain floor uses the existing single-input estimate. We recompute the first change amount before pricing the second invoice. Delivery keeps the measured sponsor's input and origin surcharge and substitutes the proposed 0.005 BTH active-epoch size floor. [Validator measurements](ct-closed-issuance.md)

With ten payments in the first ten blocks, the lower-panel 2025 wallets completed both invoices on 76.67% of days at the installed fee and 78.12% at either proposed price, without a fee ceiling. At zero misses the two-purchase fees fell from 153.55 and 103.55 basis points of the 100 and 200 BTH opening balances to 54.61 and 53.97 basis points. The second fee alone still distinguished the balance group with 64.66% balanced accuracy in all three cases. Equalizing net rates then took a 0.012943 BTH credit per wallet. With modeled delivery, that used 27.57% of the common fees, before recipient spending costs.

The 10% fee ceiling gave a different result. Both invoices cleared on only 0.91% of days at the installed price, 6.40% at zero misses and 4.95% at 100% misses. At zero misses the first invoice alone cleared for both wallets on 9.58% of days. The near-chance 50.22% second-fee score therefore describes a small group of completed purchases. If the two purchases can be linked, the first price still distinguishes the two known starting inventories. Both modeled payments have one input, so selecting a mixed-input rule cannot by itself change these results. [Coverage at both proposed prices](generated/ct-second-checkout.csv) · [Fee distinguishability](generated/ct-second-checkout-privacy.csv)

## Fees across all offered days

The 100 BTH wallet paid more per opening BTH in all **180 comparisons** when each household paid only for the purchases it could actually complete. This count includes days when neither purchase succeeded and days when a refused first invoice left enough for the second. The difference stayed positive when we dropped any one respondent and all their eligible days, keeping the other diary weights. These comparisons use five-second blocks, 45 seconds of review and two specified starting balances. [All household outcomes](generated/ct-second-checkout-incidence.csv) · [Calculation](../../scripts/research/ct-economics/second_checkout_incidence.py)

For example, 143 respondents supplied the 164 lower-panel days in 2025. With the lower proposed price, zero cache misses and ten early payments, the two wallets each completed 1.78 purchases per offered day without a ceiling. The average fees were 51.83 and 51.25 basis points of opening balance. With the 10% ceiling, purchases fell to 0.475 and 0.191 per offered day. The smaller wallet paid 14.88 basis points per day and the larger wallet 5.28. The smaller wallet could pay the second invoice after refusing the first on 14.99% of all days, compared with 3.07% for the larger wallet. Equalizing those realized rates with a credit per completed purchase would require 0.253115 BTH per payment, using 66.19% of the two wallets' gross fees before delivery or spending costs. [Purchase counts, fee gaps and credit budgets](generated/ct-second-checkout-incidence.csv)

## When the observer does not know the receipt sizes

We assigned half of each balance group a single receipt and the other half two equal receipts. A 100 BTH input can now belong to a smaller wallet spending its sole receipt or a larger wallet spending one of its two halves. The observer knows the mixture and learns public fee frequencies on completed pairs in 2023 and 2024. Scores with a fee ceiling can describe very rare completed pairs, so the table also gives each group’s completion probability. Each customer's receipt arrangement stays private. We apply the same weights to offered days and then condition on seeing two completed purchases. [Receipt-size mixture and held-out classifier](../../scripts/research/ct-economics/second_checkout_layouts.py)

With ten early transfers, installed prices and no ceiling, the first fee alone classified the 2025 lower-panel wallet correctly **77.09%** of the time on a balanced sample. The second fee alone scored **76.98%**. Seeing the two fees together raised accuracy to **93.16%**. In that mixture the smaller and larger wallets completed both purchases on 83.67% and 85.34% of offered days. They paid 136.83 and 91.52 basis points of opening balance per offered day. At the lower Linux price and zero misses, linked accuracy was 93.22% and the burdens fell to 46.19 and 45.79 basis points. Real households' receipt sizes and the frequency with which an observer can link two purchases are unknown. [All receipt mixtures, prices and completion shares](generated/ct-second-checkout-layouts.csv)

## How much same-origin traffic would help?

We took the 12,420 native payments in the final 3,886 blocks of the earlier endurance rehearsal and replayed every possible starting position in that traffic cycle. In the projection each observed transfer independently has a specified chance of producing two eligible receipts of the change's closed origin. An ordinary block reward now belongs to a newer origin. For each wallet window and starting position, the binomial tail gives the chance of enough eligible transfers to assemble one 20-member ring. These are projected origin shares at measured traffic counts. [Observed block counts](generated/ct-native-traffic.csv) · [Thresholds and fixed-share results](generated/ct-second-checkout-traffic.csv)

| Age of the new change | Ring at 10% same-origin traffic | Minimum same-origin share for a 50% chance | Minimum share for a 90% chance |
| --- | ---: | ---: | ---: |
| 100 blocks | 0.51% | 53.02% | Unattainable |
| 200 blocks | 8.07% | 26.77% | Unattainable |
| 400 blocks | 35.86% | 13.43% | Unattainable |
| 720 blocks | 61.48% | 7.47% | 53.11% |
| 1,440 blocks | 79.82% | 3.75% | 22.55% |

At 200 blocks, even assigning every recorded transfer to this origin gave a ring on only 83.51% of draws. With zero later transfers, the first possible window arrives at age 2,040 and succeeds on one of 205 draws. The wider window can then reach the last rewards from the closed epoch. [Historical traffic replay](../../scripts/research/ct-economics/second_checkout_traffic.py)

## Reproduce

From the repository root, run the following commands with the three source-pinned public Diary ZIP files. The price comparison file is temporary. The ledger replay uses the signed evidence packet from the original matched experiment.

```sh
python3 scripts/research/ct-economics/test_second_checkout.py
python3 scripts/research/ct-economics/second_checkout_traffic.py --check
export BOTHO_CT_SECOND_FEES="$(mktemp)"
python3 scripts/research/ct-economics/second_checkout.py /path/to/diaries --check --wallet-cases "$BOTHO_CT_SECOND_FEES"
python3 scripts/research/ct-economics/second_checkout_incidence.py /path/to/diaries --check
python3 scripts/research/ct-economics/second_checkout_layouts.py /path/to/diaries --check
cargo test --locked --release -p botho-wallet --features ct1-wallet --test ct1_settlement second_checkout_price_on_reward_and_payment_rings
python3 scripts/research/ct-economics/verify_second_checkout.py /path/to/ct-matched-return-use-bfa9ab63-20261206
```
