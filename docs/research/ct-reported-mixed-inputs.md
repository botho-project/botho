# Mixed-input fees across reported balances

Weighting epoch factors by hidden input amounts helped both checking-balance groups pay more first invoices than applying the curve to pooled wealth. The choice had little effect on how well a public observer could distinguish the groups in the matched example below. The harder constraint was paying for rebates. Across the twelve 2023–24 wallet and purchase assumptions, each mixed-input rule required a larger rebate ceiling for fee parity than the fees could finance in another scenario. [Rebate bounds and the scenarios that set them](generated/ct-reported-mixed-rebates.csv)

## What changes at checkout?

We replayed the first merchant invoice from 1,193 US survey days with at least two timed purchases. Opening balances come from the preceding day's reported checking balance. Both balances and invoices use the same assumed conversion of $15 per BTH. For each group we tested its own purchases and a common menu with equal weight from each group. Every comparison of fee rules holds the balance, invoice, pair of available receipts and ring draw fixed. [Diary construction](ct-reported-balances.md)

The table uses the 2025 common menu, half the balance available for checkout, the lower Linux validator price, a 0.412316860416 BTH origin-charge cap and a 10%-of-invoice fee limit. The two receipt sizes use either of the previously measured older-to-newer ratios, with equal probability. The wallet tries affordable single-origin payments first. Each mixed alternative uses the same eight bands for output origin tags. The public observer sees the fee, origin band, input count and presence of a reward in the chosen ring or rings. Its score is balanced accuracy on completed first purchases, with group guesses fixed using 2023–24. [All checkout comparisons](generated/ct-reported-mixed-inputs.csv)

| Mixed-input option after single receipts are tried | Smaller group paid | Larger group paid | Balance group identified |
| --- | ---: | ---: | ---: |
| Single-origin payments only | 97.05% | 98.16% | 64.06% |
| Curve applied to pooled wealth | 97.32% | 98.61% | 63.94% |
| Curve applied to each input's effective wealth, then factors averaged | 98.93% | 99.81% | 63.93% |
| EpochOrigin factors weighted by hidden amounts | 98.93% | 99.81% | 63.93% |

The pooled comparison follows the protocol 10 aggregation order, using epoch issuance and member tag fractions as proxies for authenticated cluster wealth. The third row isolates the order of applying the curve. The fourth uses the proposed epoch factors directly. The two factor rules can charge different amounts even when their coverage rounds to the same percentage. The Rust test checks all 30,576 distinct modeled mixed quotes against the native curve and charge kernel. These are simulated prices for two-origin payments. [Fee rules and authentication requirements](ct-mixed-input-fees.md) · [Native arithmetic check](../../scripts/research/ct-economics/mixed_wealth_steps.rs)

## Can the fees pay for the rebates?

Each completed purchase earns the lesser of its fee and a common rebate ceiling. Fee parity means the smaller group pays at most the larger group's mean net fee per opening BTH. Funding uses the rehearsal's 6.17346 BTH in awards per 7.71683 BTH of fees. Holding the three previously selected rebate ceilings fixed gave a deficit before delivery in all 72 held-out 2025 comparisons across prices, receipt availability, menus and fee rules. Many low-fee payments earned a full refund. [Fee and award totals](generated/ct-reported-mixed-inputs.csv)

The following bounds use only 2023–24 and the 0.412316860416 BTH origin cap. We evaluated net fees and the award budget at every distinct fee and interpolated between them. Refunds are linear between successive fees. The first column is a lower bound on a ceiling that achieves parity in every training scenario. The second is an upper bound on a ceiling those scenarios can all fund. The separation also excludes ceilings between the earlier 0.001 BTH grid points. [Continuous bounds](generated/ct-reported-mixed-rebates.csv)

| Rule | At least this much for parity | At most this much for funding |
| --- | ---: | ---: |
| Curve applied to pooled wealth | 0.15096 BTH | 0.08943 BTH |
| Separately curved effective wealth | 0.13380 BTH | 0.03040 BTH |
| Hidden-amount-weighted epoch factors | 0.13358 BTH | 0.02878 BTH |

## Who finances a mixed population?

We also pooled the fees of two wallet populations facing identical first invoices. One carries the single-origin portfolio from the prior study, either the whole balance in one mature receipt or two equal halves. Its first ring contains a native reward. The second holds two origins and can access 10%, 50% or 100% of its opening balance. The same share of each balance group uses this second portfolio. An offer from one of these wallets still uses a single receipt whenever the first affordable route permits it. Ring availability uses the measured 22,411-transfer timing series, a newer receipt age of 180 blocks, a 240-block separation and an even split of matching transfers between origins. The older funded ring has ordinary receipts. These are portfolio and traffic assumptions. Actual household holdings and use remain unmeasured. [Ring availability calibration](ct-ring-checkout.md)

On the 2025 common menu at 50% liquidity, the 0.412316860416 BTH origin cap and 0.276 BTH rebate required at least **42.26%** of offers to come from two-origin portfolios under hidden-amount-weighted epoch factors for net parity. The pooled award budget could support at most **31.37%**, even with free delivery. With the 0.500 BTH cap and 0.274 BTH rebate, shares from zero through **32.73%** could achieve parity and fund a 0.03224 BTH transfer per wallet every fourteen offers. That upper bound assumes an existing 5 BTH sponsor receipt and a cached issuance lookup. At a 25% two-origin share a public observer identified the group on **71.58%** of completed first purchases with the lower cap and **71.79%** with the higher one. The observer pools offers before conditioning on completion. [Population shares, delivery costs and observer scores](generated/ct-reported-mixed-coexistence.csv)

With the lower origin cap, the hidden-amount-weighted rule had a feasible population mix after delivery in only one of the six 2025 cases. If smaller wallets could use 99% of their rebates while larger wallets used all of theirs, that last case also failed. The 0.500 BTH cap admitted a mix in all six cases under either use assumption. Mainnet qualification still needs evidence on the ownership mix, repeat sponsor funding, private delivery and later purchases. The mixed-input fee decision stays open. [Mixed-input decision](https://github.com/botho-project/botho/issues/2052)

## Reproduce

Use the three checksum-pinned Diary archives referenced by the reported-balance study. Only aggregate tables are committed. The local quote file contains synthetic note amounts and can be regenerated for the Rust comparison.

```sh
python3 scripts/research/ct-economics/test_reported_mixed_inputs.py
export BOTHO_CT_REPORTED_MIXED_QUOTES="$(mktemp)"
python3 scripts/research/ct-economics/reported_mixed_inputs.py /path/to/diaries --check --quote-cases "$BOTHO_CT_REPORTED_MIXED_QUOTES"
cargo test --release --locked -p botho --test ct_economics_simulation mixed_input::mixed_wealth_steps::reported_balance_quote_arithmetic -- --ignored --exact --nocapture
```
