# Funding two confidential rebates

On the private five-validator chain, a sponsor with an active-epoch grant paid both households from the same receipt. A sponsor spending an older grant could pay once and still owned 3.905882 BTH that it could not use for the second payment. This changed the economics of the previously fitted rebates. At the 0.500 BTH origin cap, keeping both rebates and net fees nondecreasing cost up to **74.35%** of gross checkout fees with active funding and **95.20%** with separate closed-epoch grants. Around 80% was available.

Both sponsors began with an empty wallet and received a 5 BTH grant from a 50 BTH mining reward. The first grant arrived before its issuance epoch closed. The second came from the active epoch. Five local validators with distinct identities used the private checkpoint at height 17,002. A block required four signatures.

The checkout simulation weights epoch factors by the hidden amounts of mixed inputs. The two rebate amounts come from the fitted schedule that keeps net fees level or rising as posted fees increase. With a 0.500 BTH origin-charge cap, a shared 2025 invoice menu, half the balance available for checkout and two-origin portfolios supplying 25% of offers in each group, fourteen offers generated an average rebate of **0.568348329048 BTH** for the smaller checking-balance group and **0.172874286948 BTH** for the larger group. Each sponsor used the ordinary wallet to select its inputs and decoys. The treasury specified the mining reward for each grant. [Original rebate schedules](ct-reported-mixed-inputs.md#can-a-different-rebate-for-each-posted-fee-preserve-progressivity)

## Confirmed payments at the installed price

| Sponsor operation | Closed-epoch receipt | Active-epoch receipt |
| --- | ---: | ---: |
| Fund a 5 BTH grant | 0.706158 BTH fee | 0.551540 BTH fee |
| Pay 0.568348 BTH at age 200 | 0.525770 BTH fee | 0.508590 BTH fee |
| Pay 0.172874 BTH from change | No quote at ages 101, 201 or 609 | 0.508590 BTH fee at age 200 |
| Remaining sponsor balance | 3.905882 BTH | 2.985155 BTH returned after a 0.256442 BTH fee |

All four sponsor payments after grant funding took one approval after 48.38–50.98 seconds of fee review and three additional certified blocks. On the quiet ledger, the first possible ring for the closed sponsor’s change occurs at age 1,840 if no further outputs of that origin arrive. Only 2 of the 185 possible age windows work then. At the closing height the treasury return was four blocks old and had zero eligible rings. The treasury's change from the two initial grants had eligible rings at every offset.

The smaller-group recipient held both 0.568348 BTH rebates, one from each sponsor. The larger-group recipient held one 0.172874 BTH rebate. Neither could pay a 0.066666666667 BTH invoice ($1 at the assumed $15 per BTH) with a 10% fee limit. With the limit removed, the smaller wallet spent its active-epoch rebate, paid a 0.501073741824 BTH fee, and approved once after 48.09 seconds. The larger wallet still lacked enough value. [Recorded payments, ring counts and closing balances](../operations/testnet-stress-evidence/2026-12-06-ct-recurring-rebates.json)

## Funding at candidate prices

The household model covers 2,228 first merchant invoices, including 678 held out in 2025. We retained the rebates fitted on the 2023–24 diaries. Every case assigns 25% of each balance group's offers to two-origin portfolios. The six held-out scenarios combine each group's own or a shared invoice menu with 10%, 50% or 100% of the two-origin balance available for checkout. Fee parity means smaller wallets pay at most the larger wallets' mean net fee per opening BTH. The comparison makes the recorded award pool, about 80% of gross fees, available to finance rebates and delivery. [Household balances and fee awards](ct-reported-mixed-inputs.md)

We use the lower Linux validator price and a 0.0025 BTH size unit. The active sponsor receives one grant, pays both groups and returns its remaining balance. The comparison for a closed epoch reserves two grants near the end of issuance, one for each payout. We price both with a cached or a fresh issuance lookup. We recalculate each later input from its candidate-price change and apply the native origin charge from the measured ring, within the bootstrap interval. The treasury counts its own change and any returned output at face value. Outputs can still need time to become spendable. The expense calculation includes rebates and sponsor fees. The treasury debit also includes unused balances left with closed-epoch sponsors.

The table gives the largest expense across the six 2025 scenarios. The counts show how many funded the rebates and preserved fee parity with full use, then with 99% use by smaller wallets and full use by larger wallets. Both schedules require net fees to stay level or rise as posted fees rise. One also requires rebates to stay level or rise.

| Origin cap | Rebate can fall as posted fee rises | Active expense | Active passes, full / 99% | Closed expense, cached | Closed passes, full / 99% |
| --- | --- | ---: | ---: | ---: | ---: |
| 0.500 BTH | No | 74.35% | 6 / 4 | 95.20% | 0 / 0 |
| 0.500 BTH | Yes | 44.47% | 6 / 6 | 65.32% | 6 / 6 |
| 0.412317 BTH | No | 82.51% | 0 / 0 | 103.55% | 0 / 0 |
| 0.412317 BTH | Yes | 43.45% | 3 / 3 | 64.07% | 3 / 3 |

For the two mean rebates actually delivered, candidate prices put active funding, both payouts and the treasury return at **0.094809 BTH in fees**. The treasury spent 0.836032 BTH including the rebates. Two cached closed-epoch grants cost 0.486799 BTH in fees and debited 10.422317 BTH from the treasury, including 9.194295 BTH still owned by the sponsors at the scheduled date. Fresh issuance lookups raised the two grants' combined fees and delivery costs to 0.589030 BTH. The study prices one cycle and assumes access to the required mining rewards. [All 216 budgets and treasury balances](generated/ct-recurring-rebates.csv)

## How often does a 5 BTH grant suffice?

Each household kept its portfolio type for fourteen offers. We compared independent checkout outcomes within each portfolio with a household repeating the same outcome every time. At the 0.500 BTH cap on the half-liquid common menu, the independent model put the chance of exhausting the seed below one in a billion under either schedule, conditional on both households earning a rebate. With repeated outcomes, the seed could not complete both payouts and a positive treasury return in **6.92%** of such pairs when rebates could fall, and **20.07%** when rebates also had to rise or stay level. The independent calculation brackets every credit on a 0.005 BTH grid. The repeated cases enumerate all pairs directly. Their frequency in actual wallets remains unknown. [Claim-size sensitivity across 24 scenarios](generated/ct-recurring-rebate-capacity.csv)

The same checkout records show why funding alone cannot settle the fee rule. With the 0.500 BTH cap, the public fee, origin band, input count and presence of a reward identified the balance group on completed 2025 first purchases with **73.25% balanced accuracy** at the 25% two-origin share. Holding the half-liquid common menu fixed, the score was 82.72% at a zero share and 68.83% at a 50% share. The sponsor budgets here use the 25% share. Linking a separate rebate to a purchase could change what an observer learns. The study measures checkout signals alone. [Public-signal results at each portfolio mix](generated/ct-reported-mixed-coexistence.csv)

## Would other transfers make the change usable?

A two-output payout supplies its own sibling as one decoy. The wallet needs eighteen more. For a closed epoch with no eligible mining rewards nearby, nine other two-output transfers carrying that origin suffice in a chosen age window. The 200-block schedule gives twenty-one possible window offsets. We inserted the payouts into the 7,773 recorded block counts and assigned each of the 22,411 background transfers to the closed origin with the probability in the first column. For each possible start we computed the joint chance of a usable ring for the second payout and another for the treasury sweep 200 blocks later. The two windows have independent origin assignments conditional on their dated traffic counts.

| Background transfers carrying the closed origin | Second payout, uniform start | Second payout and sweep, uniform start | Both, starts weighted by recorded transfers |
| --- | ---: | ---: | ---: |
| 10% | 24.22% | 11.01% | 17.90% |
| 25% | 85.12% | 78.39% | 90.84% |
| 50% | 89.20% | 84.59% | 95.59% |
| 100% | 89.90% | 85.41% | 95.94% |

Quiet stretches in the history limit on-time delivery even when the entire modeled flow carries the same origin. A scheduler that waits for traffic would change both the delivery delay and the distribution of payout times. The actual share of confidential transfers by origin and what payout timing reveals about a household remain unmeasured. [All origin shares](generated/ct-recurring-rebate-traffic.csv)

## Reproduce the comparison

The checkout model uses the checksum-pinned 2023–25 payment diaries and the published 2023–24 rebate schedules. The native fee test uses the settled rings, including the different change amounts that the candidate prices would leave for the next payout. The signed rehearsal packet also contains the five-validator snapshot, output-opening readers and recorded requests for the wallet probes. Its replay restores the ledger and scans the four wallets on arm64 macOS and Linux.

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /path/to/diaries
python3 scripts/research/ct-economics/test_recurring_rebates.py
python3 scripts/research/ct-economics/recurring_rebate_traffic.py --check
export BOTHO_CT_RECURRING_PRICES="$(mktemp)"
python3 scripts/research/ct-economics/recurring_rebates.py /path/to/diaries --check --native-cases "$BOTHO_CT_RECURRING_PRICES"
cargo test --release --locked -p botho-wallet --features ct1-wallet --test ct1_settlement return_use::recurring_rebate_prices_match_the_native_wallet -- --exact
```
