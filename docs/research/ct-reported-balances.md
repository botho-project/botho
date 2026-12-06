# Fees across reported balances

A public origin-charge ceiling of 0.412316860416 BTH and a rebate of up to 0.276 BTH per purchase passed the fee-burden and award-budget tests in all six 2025 holdouts before delivery. With a 10% sender fee limit, the remaining budget could pay for a transfer every seven two-purchase days from an existing mature 5 BTH receipt, or every 41 such days using the larger sponsor input. Two linked public fees distinguished the modeled balance groups with 77.77% balanced accuracy on the common purchase menu. Only 513 of 999 whole-respondent resamples preserved both the net fee ordering and funding for one cached 5 BTH delivery every seven qualifying days. [Net-rate and delivery assumptions](#one-rebate-rule-for-every-wallet)

At the lower proposed validator price, smaller wallets paid almost the same fraction of their opening balance as larger wallets. The direction of the difference depended on the year and on whose purchases the wallets faced. With the reported balances and each household's own purchases, the smaller group paid 1.07 basis points more per offered day in 2023, 0.37 basis points less in 2024 and 0.19 basis points more in 2025. In 2025 the gap ranged from −0.25 to +0.62 basis points when we removed one respondent and all their days. At the installed price the same omission check gave +44.41 to +46.60 basis points. These ranges measure the influence of individuals in this sample. [Annual group outcomes](generated/ct-reported-balances.csv)

## What the fee reveals

The survey contributed 1,193 days with two timed merchant purchases. Two hypothetical wallet populations received the preceding day's reported checking balance, converted at $15 per BTH. The smaller group reported $1,000 to below $2,000, and the larger group $2,000 to below $4,000. In the 2025 comparison their weighted mean starting balances were 96.42 and 192.94 BTH. Each wallet received either one mature note or two mature equal notes, with equal probability. The survey supplies the spread in balances and purchase amounts. The conversion price, note layout and transaction histories are assumptions.

The table gives both populations the same weighted menu of two-purchase days, drawn equally from the two survey panels. Each balance is paired with every menu independently. The columns show the mean of each household's fees divided by its own opening balance, and the balanced accuracy of a guess based on two linkable public fees. The observer learns fee frequencies from 2023 and 2024 and is scored on completed 2025 pairs. Charging both wallets the installed price gave 94.45% accuracy. Changing to the lower proposed price preserved nearly all of that signal. [Fee study and population construction](../../scripts/research/ct-economics/reported_balances.py)

| Checkout price, without a sender fee limit | Smaller group, bp/day | Larger group, bp/day | Group accuracy from linked fees |
| --- | ---: | ---: | ---: |
| Installed | 147.79 | 99.28 | 94.45% |
| Lower proposed validator price | 51.19 | 50.77 | 94.41% |
| Lower price, origin charge capped at 0.500 BTH | 50.33 | 38.22 | 88.84% |
| Lower price, capped at the 100 BTH note's 0.412316860416 BTH charge | 48.82 | 34.07 | 77.92% |
| Lower price, capped at the 60 BTH note's 0.274877906944 BTH charge | 41.03 | 23.32 | 68.21% |
| Lower price, origin charge capped at 0.250 BTH | 38.78 | 21.27 | 68.21% |
| Same flat fee for every completed purchase | 75.54 | 37.94 | 50.00% |

The lower price assumes a 0.0025 BTH size unit and zero misses when reusing the historical issuance calculation on Linux. Each ceiling applies to the rounded origin charge before adding the size fee. Every change amount, second invoice and sender fee limit is recomputed at the new price. The flat fee of 0.385889648746 BTH was the mean charge per completed purchase at the lower price on the 2023–24 common menus with reported balances. In the 2025 common-menu replay it collected 0.7011 BTH per offered day against 0.7284 BTH for the lower price. The flat fee gives an observer one possible fee value. Other payment and payout metadata remain visible. [Underlying price measurements](ct-closed-issuance.md)

With no sender fee limit the lower-price wallets completed both purchases on 81.47% and 81.92% of common-menu days. A 10%-of-invoice ceiling cut those figures to 11.86% and 3.69%. Capping the origin charge at 0.412316860416 BTH brought the shares to 12.34% and 6.75%. The corresponding linked-fee score was 77.77%. The 0.25 BTH cap raised coverage to 16.11% and 14.06%. Credits paid after checkout cannot fund an invoice that is too expensive at the prompt.

## One rebate rule for every wallet

The rehearsal returned 6.173464438113 BTH in awards from 7.716830547735 BTH in fees, about 80%. We reserve the remaining share and test whether the recorded award fraction would fund a rebate. Under each price schedule, every completed purchase earns the smaller of its fee and one common ceiling. Each customer can recover at most the fee they paid. For each of the twelve 2023–24 comparisons, the smaller cohort's net fee per starting BTH must be at most the larger cohort's, and both cohorts' combined payouts must fit the award budget. The simulation tests ceilings in 0.001 BTH increments up to the largest training fee. It takes the midpoint of the widest passing interval, rounding down to the grid, before testing the same ceiling on all six 2025 holdouts. The six cases are three funding and menu assumptions, each with and without a sender fee limit. This is a retrospective sensitivity study. [Rebate calculation](../../scripts/research/ct-economics/checkout_rebate_caps.py) · [Held-out budgets and net rates](generated/ct-reported-balance-rebates.csv)

| Checkout price | Rebate ceilings passing all training cases, BTH | Rebate used, BTH | 2025 cases within award budget and net-rate target |
| --- | ---: | ---: | ---: |
| Installed | 0.694–0.706 | 0.700 | 4 of 6 |
| Lower proposed price | 0.239–0.340 | 0.289 | 6 of 6 |
| Origin cap 0.500 BTH | 0.232–0.316 | 0.274 | 6 of 6 |
| Origin cap 0.412316860416 BTH | 0.262–0.291 | 0.276 | 6 of 6 |
| Origin cap 0.274877906944 BTH | None | — | — |
| Origin cap 0.250 BTH | None | — | — |
| Same flat fee | None | — | — |

Of the three schedules that passed all six holdouts, capping the origin charge at 0.412316860416 BTH gave the lowest linked-fee classification accuracy on the 2025 common reported-balance menu. Under this schedule the 0.276 BTH rebate used 73.64% of all fees with no sender limit. Smaller and larger wallets then paid 8.27 and 11.18 basis points of opening balance per offered day. The remaining award budget was 0.034758 BTH per offered household-day.

With a sender limit of 10% of the invoice, the same rebate used 76.40% of all fees. Net rates were 2.41 and 2.46 basis points, with only 0.005244 BTH per household-day left for delivery. If the larger wallets could spend their entire rebate, smaller wallets would have to realize **99.63%** of theirs to preserve that ordering. If both groups could spend the same fraction, the threshold was 99.42%. Such differences in use can erase the simulated advantage.

The sponsor in the earlier private trial paid 0.706158430208 BTH to deliver a return. Repricing the same sponsor input with change, the lower active-epoch size floor and the 0.412316860416 BTH ceiling gives 0.211158430208 BTH. Paying each wallet once at that cost would require at least **seven qualifying two-purchase days per payout** without a sender limit and **41** with the 10% limit. These intervals use the pooled margin per wallet and count offered two-purchase days. A wallet may go many calendar days between them. Different sponsor inputs, payout eligibility and batching change the figure. The exercise assumes the full historical award fraction is available for these wallets and credits reach their owners. Private award accounting, actual delivery, the fee to spend a return and what linked payouts reveal still need a working settlement design. [Certified payout and recipient spending](ct-return-spending.md)

The longer-review rehearsal supplies a second funding example. An ordinary wallet spent an existing mature 5 BTH receipt, paid 2 BTH to a merchant, returned change and incurred a 0.525769803776 BTH fee. The observed origin charge was 0.025769803776 BTH. Repricing that closed-origin input gives a 0.032241281133 BTH delivery with a cached issuance calculation and 0.083356388181 BTH when a fresh scan is needed. The maximum rebate over seven two-purchase days is 14 × 0.276 = 3.864 BTH, so the 5 BTH input can cover the payout and either fee. [Certified 5 BTH input and actual fee](https://github.com/botho-project/botho/blob/aeb8f89f60efaffefec7dbde1e88868d368770d1/docs/operations/testnet-stress-evidence/2026-12-06-ct-fast-fee-review.json)

Under the 10% sender limit, the common-menu budget leaves 0.036710 BTH per wallet over seven qualifying days. One cached 5 BTH delivery leaves **0.004469 BTH** to obtain that input or meet other costs. If the rest cost 0.211158430208 BTH apiece, at most **2.50%** of payouts could use the larger sponsor input. If all payouts use 5 BTH inputs, at most **8.74%** could require a fresh scan at the measured higher price. These are separate sensitivities with checkout prices held fixed. Buying or splitting funds specifically to supply 5 BTH notes consumes this margin. On fresh restores of the 17,468-block ledger, ordinary release wallets on macOS and Linux selected the 5 BTH receipt and quoted the maximum 3.864 BTH return at the installed fee of 0.525769803776 BTH, with 0.610230196224 BTH in change. Both runs stopped at review. At the proposed price an additional transfer with change just to obtain each note would cost at least 0.005 BTH, exceeding the 0.004469 BTH margin. Repeated access to suitable receipts remains unmeasured. [Payout mix and margins](generated/ct-reported-balance-rebates.csv)

## How stable is the seven-day payout?

We resampled the 319 respondents who supplied the 378 eligible days in 2025. Each of the 999 draws resampled 319 people with replacement, carrying all their eligible days and original survey weights together. A respondent drawn twice contributes twice to the opening-balance distribution and twice to the invoice menu. The common menu still gives equal weight to each checking-balance group. The rebate ceiling, price and fee-based group predictions stay fixed at their 2023–24 settings. We vary the 2025 respondent mix for the three policies that passed the six original holdouts. The empirical ranges describe sensitivity to that mix. The sample design and the true frequency of linkable purchases introduce further uncertainty. [Respondent resampling](../../scripts/research/ct-economics/reported_balance_resampling.py) · [All six outcomes](generated/ct-reported-balance-resampling.csv)

The table uses a 10%-of-invoice sender fee limit. A successful resample must leave the smaller group paying at most the larger group's net fee rate and finance one cached 5 BTH delivery per wallet every seven qualifying two-purchase days. The final column credits smaller wallets with 99% of their rebates and larger wallets with 100%, while charging the sponsor for the entire award.

| Origin charge at the lower validator price | Linked-fee balanced accuracy, full sample | Middle 95% of resampled scores | Both economic conditions, full rebate use | Both conditions, smaller group uses 99% |
| --- | ---: | ---: | ---: | ---: |
| Uncapped | 92.03% | 86.88–96.21% | 961 / 999 | 866 / 999 |
| Capped at 0.500 BTH | 90.96% | 87.92–93.70% | 991 / 999 | 893 / 999 |
| Capped at 0.412316860416 BTH | 77.77% | 73.10–81.95% | 513 / 999 | 111 / 999 |

At the 0.412316860416 BTH ceiling, 721 draws preserved the net-rate ordering and 717 could fund the delivery. Only 513 achieved both. The middle 95% of smaller-minus-larger net fee gaps ran from −0.229 to +0.106 basis points per offered day. The seven-day sponsor margin ran from −0.01180 to +0.02178 BTH. With no sender limit all three schedules passed both economic tests on all 999 draws, including at 99% rebate use for the smaller group. These tests price the favorable cached 5 BTH funding case and assume two offered purchases per qualifying day.

## Funding assumptions

We use the two principal heights from the earlier private committee for the mature notes, with the same height assignment for both balance groups. The larger wallet can have a larger receipt without guaranteeing a distinct price because the public origin charge is rounded. First rings in this comparison contain a native reward. The second quote draws from the measured origin inventory with ten additional matching two-output transfers in the first ten blocks. Blocks take ten seconds, the customer reviews for 45 seconds and unchanged terms fit the original eight-height approval. The replay spends the designated mature reserve after an accepted first purchase or tries the change from a single receipt. The calculation covers one input per purchase. Other funding routes, wallet reorganization, payouts and customer responses to the fee schedule could change the results. [Second checkout model](ct-second-checkout.md)

Each group's survey weights sum to one per year. The three populations give each opening-balance panel its own reported purchases, give both panels the same purchase menus with their reported balances, or give both panels those same menus with fixed 100 and 200 BTH balances. The common-menu populations preserve the full within-year distribution of purchase amounts and time gaps. In the own-purchase comparison, removing one respondent removes all their 2025 days from both groups and keeps the training years fixed. The held-out groups are checking-balance ranges. No Botho household balance distribution or purchase-linking frequency has been measured.

## Reproduce

Use the three checksum-pinned public Diary archives. The three CSVs contain group aggregates. The optional wallet comparison writes temporary modeled note amounts and expected native origin charges. The release Rust wallet test checked all 1,445,457 distinct amounts represented in the simulation, including opening notes and first-purchase change. The proposed caps and rebate schedules run in the simulation.

```sh
python3 scripts/research/ct-economics/test_reported_balances.py
export BOTHO_CT_SECOND_FEES="$(mktemp)"
python3 scripts/research/ct-economics/reported_balances.py /path/to/diaries --check --wallet-cases "$BOTHO_CT_SECOND_FEES"
python3 scripts/research/ct-economics/reported_balance_resampling.py /path/to/diaries --check
cargo test --release --locked -p botho-wallet --features ct1-wallet --test ct1_settlement return_use::second_checkout_price_on_reward_and_payment_rings -- --exact
```
