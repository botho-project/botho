# Mixed-input fees across reported balances

Weighting epoch factors by hidden input amounts helped both checking-balance groups pay more first invoices than applying the curve to pooled wealth. The choice had little effect on how well a public observer could distinguish the groups in the matched example below. The harder constraint was paying for rebates. Across the twelve 2023–24 wallet and purchase assumptions, each mixed-input rule required a larger rebate ceiling for fee parity than the fees could finance in another scenario. [Rebate bounds and the scenarios that set them](generated/ct-reported-mixed-rebates.csv)

## What changes at checkout?

We replayed the first merchant invoice from all 2,228 eligible US survey days with a merchant purchase. Of those, 678 days from 551 respondents form the 2025 holdout. We also repeated the analysis on the 1,193 days with two timed purchases used in the earlier study. Opening balances come from the preceding day's reported checking balance. Both balances and invoices use the same assumed conversion of $15 per BTH. For each group we tested its own purchases and a common menu with equal weight from each group. Every comparison of fee rules holds the balance, invoice, pair of available receipts and ring draw fixed. [Diary construction](ct-reported-balances.md)

The table uses the 2025 common menu, half the balance available for checkout, the lower Linux validator price, a 0.412316860416 BTH origin-charge cap and a 10%-of-invoice fee limit. The two receipt sizes use either of the previously measured older-to-newer ratios, with equal probability. The wallet tries affordable single-origin payments first. Each mixed alternative uses the same eight bands for output origin tags. The public observer sees the fee, origin band, input count and presence of a reward in the chosen ring or rings. Its score is balanced accuracy on completed first purchases, with group guesses fixed using 2023–24. [All checkout comparisons](generated/ct-reported-mixed-inputs.csv)

| Mixed-input option after single receipts are tried | Smaller group paid | Larger group paid | Balance group identified |
| --- | ---: | ---: | ---: |
| Single-origin payments only | 97.69% | 98.33% | 64.82% |
| Curve applied to pooled wealth | 97.96% | 98.57% | 64.80% |
| Curve applied to each input's effective wealth, then factors averaged | 99.42% | 99.89% | 64.69% |
| EpochOrigin factors weighted by hidden amounts | 99.42% | 99.89% | 64.70% |

The pooled comparison follows the protocol 10 aggregation order, using epoch issuance and member tag fractions as proxies for authenticated cluster wealth. The third row isolates the order of applying the curve. The fourth uses the proposed epoch factors directly. The two factor rules can charge different amounts even when their coverage rounds to the same percentage. The Rust test checks all 46,284 distinct modeled mixed quotes against the native curve and charge kernel. These are simulated prices for two-origin payments. [Fee rules and authentication requirements](ct-mixed-input-fees.md) · [Native arithmetic check](../../scripts/research/ct-economics/mixed_wealth_steps.rs)

## Can the fees pay for the rebates?

Each completed purchase earns the lesser of its fee and a common rebate ceiling. Fee parity means the smaller group pays at most the larger group's mean net fee per opening BTH. Funding uses the rehearsal's 6.17346 BTH in awards per 7.71683 BTH of fees. Holding the three previously selected rebate ceilings fixed gave a deficit before delivery in all 72 held-out 2025 comparisons across prices, receipt availability, menus and fee rules. Restricting the sample to days with two purchases gave the same funding result in all 72 comparisons. Many low-fee payments earned a full refund. [Fee and award totals](generated/ct-reported-mixed-inputs.csv)

The following bounds use only 2023–24 and the 0.412316860416 BTH origin cap. We evaluated net fees and the award budget at every distinct fee and interpolated between them. Refunds are linear between successive fees. The first column is a lower bound on a ceiling that achieves parity in every training scenario. The second is an upper bound on a ceiling those scenarios can all fund. The separation also excludes ceilings between the earlier 0.001 BTH grid points. [Continuous bounds](generated/ct-reported-mixed-rebates.csv)

| Rule | At least this much for parity | At most this much for funding |
| --- | ---: | ---: |
| Curve applied to pooled wealth | 0.15323 BTH | 0.11780 BTH |
| Separately curved effective wealth | 0.12768 BTH | 0.03142 BTH |
| Hidden-amount-weighted epoch factors | 0.12733 BTH | 0.02902 BTH |

## Who finances a mixed population?

We also pooled the fees of two wallet populations facing identical first invoices. One carries the single-origin portfolio from the prior study, either the whole balance in one mature receipt or two equal halves. Its first ring contains a native reward. The second holds two origins and can access 10%, 50% or 100% of its opening balance. The same share of each balance group uses this second portfolio. An offer from one of these wallets still uses a single receipt whenever the first affordable route permits it. Ring availability uses the measured 22,411-transfer timing series, a newer receipt age of 180 blocks, a 240-block separation and an even split of matching transfers between origins. The older funded ring has ordinary receipts. These are portfolio and traffic assumptions. Actual household holdings and use remain unmeasured. [Ring availability calibration](ct-ring-checkout.md)

On the full 2025 common menu at 50% liquidity, the 0.412316860416 BTH origin cap and 0.276 BTH rebate exhausted the pooled refund budget at **26.22%** two-origin offers under hidden-amount-weighted epoch factors. Reserving a 0.03224 BTH transfer per wallet every fourteen offers lowered the largest share compatible with net parity and funding to **4.99%**. At the 0.500 BTH cap and 0.274 BTH rebate, shares from zero through **29.88%** met both conditions after delivery. The payout assumes an existing mature 5 BTH sponsor receipt and a cached issuance lookup. At a 25% two-origin share the public observer identified the group on **73.05%** of completed first purchases with the lower cap and **73.25%** with the higher one. It pools offers before conditioning on completion. [Population shares, delivery costs and observer scores](generated/ct-reported-mixed-coexistence.csv)

The lower cap admitted a mix after delivery on three of the six full-sample 2025 cases. All three gave the groups the same invoices. It failed on each group's own purchases at all three liquidity levels. The 0.500 BTH cap admitted a mix in all six cases, including when smaller wallets could use 99% of their rebate while larger wallets used all of theirs.

Purchase frequency matters. When the same half-liquid common-menu study is restricted to days with two purchases, the lower cap needs at least **42.26%** two-origin offers for net parity and can fund at most **31.37%** before delivery. The 0.500 BTH cap allows up to **32.73%** after delivery in this subset. Mainnet qualification still needs evidence on the ownership mix, repeat sponsor funding, private delivery and later purchases. The mixed-input fee decision stays open. [Mixed-input decision](https://github.com/botho-project/botho/issues/2052)

## Can a different rebate for each posted fee preserve progressivity?

We allowed one rebate for each distinct public fee, using the hidden-amount-weighted epoch factors. A table fitted to 2023–24 minimizes the largest share of fees spent across the training scenarios while giving smaller balances net fee parity. A separate arithmetic check verifies a lower bound on that share. We then hold the table fixed for 2025. The comparison below requires both the rebate and what the payer ultimately owes to stay level or rise as the posted fee rises. Delivery reserves one transfer every fourteen offers from a mature 5 BTH sponsor receipt.

| Origin cap | Minimum share of fees needed in training, with delivery | Highest share spent in 2025 | 2025 cases meeting parity and funding |
| --- | ---: | ---: | ---: |
| 0.500 BTH | 73.15% | 72.74% | 6 of 6 |
| 0.412316860416 BTH | 81.00% | 80.91% | 2 of 6 |

The table assumes that two-origin wallets account for 25% of offers in each balance group and that everyone can use their whole rebate. With the 0.500 BTH cap, varying that share from zero through 49.71% preserved both conditions across all six held-out cases. When smaller wallets could use only 99% of their rebates, **no share** passed all six. If only the payer's net fee must rise or stay level, rebates can fall at higher posted fees. That table cost 43.14% in training and passed all six at shares through 39.68% even with 99% use by smaller wallets.

Requiring each portfolio to fund itself also changes the result. At the 0.500 BTH cap, preserving just the ordering of net fees required at least 84.69% of gross fees before delivery, above the roughly 80% available. The rebate depends only on an already public fee. The study does not measure whether a separate payout can be linked to a checkout. [Rebate tables, lower bounds and held-out outcomes](generated/ct-reported-fee-refunds.json)

## Reproduce

Use the three checksum-pinned Diary archives referenced by the reported-balance study. Committed outputs contain aggregate estimates, fitted rebates and their bounds. Use GLPK 5.0 with `--write` to refit the tables. Checking them uses Python alone. The local quote file contains synthetic note amounts and can be regenerated for the Rust comparison.

```sh
python3 scripts/research/ct-economics/test_reported_mixed_inputs.py
python3 scripts/research/ct-economics/reported_fee_refunds.py /path/to/diaries --check
export BOTHO_CT_REPORTED_MIXED_QUOTES="$(mktemp)"
python3 scripts/research/ct-economics/reported_mixed_inputs.py /path/to/diaries --check --quote-cases "$BOTHO_CT_REPORTED_MIXED_QUOTES"
cargo test --release --locked -p botho --test ct_economics_simulation mixed_input::mixed_wealth_steps::reported_balance_quote_arithmetic -- --ignored --exact --nocapture
```
