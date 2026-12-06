# Who pays for sending confidentially?

All 64 test wallets paid higher net fees when each switched its own outgoing payments to the confidential route, with the other 63 wallets' choices held fixed. With native opening grants, the median increase over the 72-hour simulation was **0.02508 BTH, or 30.9% of the wallet’s gross fees**. The switch also reduced the number of the wallet’s ordinary outputs publicly linked to an award by a median of **92.5**. Both effects matter to someone deciding which wallet route to use. A payment recipient’s route depends on the sender’s choice.

## Changing one wallet at a time

Each wallet began with 0.8 BTH. For each of the 64 comparisons, 32 of the *other* wallets sent confidentially throughout. The named wallet first sent every payment natively and then sent every payment confidentially. Both runs used the same invoices, gross fees, block timing and draw randomness. A wallet’s net fee is its gross fees for sending minus all awards that it received during the run, including awards on incoming payments, grants, and its own change. Changing the named wallet’s route can also change who wins among the remaining eligible outputs.

| Grant route | Wallets paying more net after switching | Median increase in net fees (BTH) | Increase as % of own gross fees, median (range) | Median decrease in linked ordinary outputs owned by switcher |
| --- | ---: | ---: | ---: | ---: |
| Native | 64 / 64 | 0.02508 | 30.9% (14.7–40.3%) | 92.5 |
| Confidential | 64 / 64 | 0.03244 | 40.0% (25.3–54.7%) | 102 |

Every switcher had fewer of its ordinary outputs publicly connected to awards, a decline of 70–115 outputs with native grants and 81–128 with confidential grants. The count follows an award back to the original output, including when an award wins again. Each distinct output counts once. The controller supplied the ownership labels because these were its own test wallets. A public observer sees winning outpoints and their ancestry. Combining those links with information available to a merchant or another observer would require a separate measurement.

## Reconciling the native rehearsal

The November 23–26 isolated rehearsal included 22,240 ordinary payments and 171 opening-grant batches across 7,773 blocks. The 64 wallets paid **5.18920 BTH** in ordinary fees. The external grant funder paid a further **2.527630547735 BTH**. The chain burned **1.543366109622 BTH** and paid **6.173464438113 BTH** in 25,326 awards.

| Origin of winning output or its ancestor | Awards (BTH) | Distinct original outputs linked to awards |
| --- | ---: | ---: |
| Ordinary payment received | 1.13740 | 4,689 |
| Ordinary sender’s change | 1.13682 | 4,756 |
| Opening grant received | 0.81086 | 1,937 |
| External grant funder’s change | 0.05668 | 126 |
| Mining reward | 3.031704438113 | 1,950 |

The 64 wallets together received **3.08508 BTH** and paid **2.10412 BTH** after awards. Nearly as much award value reached ordinary senders through their change as reached recipients through their payments. Treating both as a rebate to the recipient would roughly double the amount attributable to incoming ordinary payments in this run.

The two validator exports agreed at every height. The controller’s journal and grant receipts assigned an owner to every payment and change output. The reduction checks confirmations from five validators, transaction amounts, input and output totals, fees by block and the controller’s record of verified delivery. The native replay reproduces every historical draw and all 64 closing balances. The separately recorded award ancestry also reproduces the five rows above and all closing balances. [Rehearsal evidence](../operations/testnet-stress-evidence/2026-11-26-x2-endurance.json) · [Native award replay](ct-award-adoption.md)

## When many wallets switch

The following runs assign 0, 16, 32, 48, 58 or 64 wallets to send every ordinary payment confidentially. The four intermediate sizes use 32 deterministic assignments each. Each assignment is run with both grant routes. The ranges are minima and maxima across assignments. Every simulation pays the recorded gross fees, including the funder’s setup fees. A group’s percentage divides its aggregate net fees by its own aggregate gross fees. The final two columns count outputs and payments across both groups.

| Grant route | Confidential senders (of 64) | Net fees / gross fees, confidential senders | Net fees / gross fees, native senders | Ordinary payment outputs linked to awards | Recorded payments needing a different award input |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native | 0 | — | 40.5% | 9445 | 0 |
| Native | 16 | 59.2–63.5% | 35.6–38.0% | 7842–8091 | 17109–17189 |
| Native | 32 | 60.4–63.2% | 29.6–32.5% | 5905–6142 | 17155–17219 |
| Native | 48 | 61.7–63.2% | 20.0–25.1% | 3382–3573 | 17178–17228 |
| Native | 58 | 61.1–63.1% | 8.8–19.7% | 1383–1511 | 17192–17248 |
| Native | 64 | 62.2% | — | 0 | 17217 |
| Confidential | 0 | — | 46.7% | 10385 | 17445 |
| Confidential | 16 | 72.9–76.7% | 41.9–43.6% | 8599–8808 | 17648–17700 |
| Confidential | 32 | 76.7–79.4% | 36.0–38.8% | 6517–6695 | 17669–17738 |
| Confidential | 48 | 84.3–86.2% | 24.4–31.8% | 3766–3930 | 17744–17790 |
| Confidential | 58 | 92.2–93.2% | 10.9–23.5% | 1550–1649 | 17803–17837 |
| Confidential | 64 | 100.0% | — | 0 | 17871 |

At half adoption with native grants, confidential senders paid **60.4–63.2%** of their gross fees after awards, while native senders paid **29.6–32.5%**. Changing the opening grants to confidential delivery raised those ranges to **76.7–79.4%** and **36.0–38.8%**. When all ordinary payments were confidential, native opening grants still generated **1.96214 BTH** for the test wallets. With confidential opening grants as well, all **6.173464438113 BTH** in awards went to mining-reward families.

## Which payments would need different inputs?

In the recorded rehearsal, **17,871 of 22,240** ordinary payments each spent one prior award. The replay holds historical block and transaction ranks fixed and checks whether the same award output position would still pay the same wallet the same amount. With all ordinary sends confidential, that check failed for **17,217** payments with native opening grants and **17,871** with confidential opening grants. The campaign exercised the spending of lottery awards. The frequency observed here belongs to that workload.

All 64 balances stayed nonnegative at the end of every block across the 260 group runs. Those calculations credit invoices and change according to the modeled schedule. An actual rerouted wallet would have to discover spendable inputs on the relevant path, select them, obtain a fee quote and complete the payment. Even a matching wallet and amount at the historical award position does not establish the same spend key or transaction. Measuring completion and charging the resulting transaction fees requires a live wallet exercise.

## Implications for the mixed-input rule

Holding gross fees fixed exposed a cost of confidential routing under either grant design. A comparison of the two proposed mixed-input fee formulas would miss that cost if it assigned the same rebate to every wallet. This exercise gives every wallet identical opening funding. It measures a routing incentive and one source of public linkage. It does not supply household wealth labels or identify a progressive pricing rule. The [matched-invoice study](ct-award-adoption.md#what-would-smaller-wallets-need-to-recover) separately varies balances and invoice histories. The original grants and the 72-hour window influence the estimates here.

## Can awards close the fee gap for smaller wallets?

The matched-invoice simulation assigns 100 BTH to each smaller wallet and 200 BTH to each larger one. Both groups face the same purchases within each case. At the 2025 reference size charge of 0.025 BTH, **neither pricing rule brought smaller wallets down to the larger wallets’ net fee rate when equal proportions of both groups sent confidentially**. That held for both sources of invoices, both opening-grant routes, and every one of the 32 routing assignments. It held even when the smaller wallets received the largest awards available among wallets taking each route.

This calculation combines the [matched-invoice gross fees](ct-ring-checkout.md#giving-both-wallet-sizes-the-same-invoices) with awards from the 32-native, 32-confidential sender replays. The smaller group gets 32 award records, the larger group the other 32. For each possible count of smaller confidential senders from 0 through 32, the **expected** amount assigns the smaller-wallet label uniformly within each route. The **best** amount gives the smaller group the highest recorded award totals available on each route. That bound allows perfect hindsight. The wallets in the rehearsal started equally funded, so assigning household balances and holding award allocations fixed is a modeling assumption.

Two ways to fund the awards give different answers. If the two groups together pay **all network fees**, their available return is the fraction of the 7.71683 BTH in collected fees that reached ordinary wallets. At the 2025 reference charge, even assigning the smaller group any 32 wallets of its choice failed to reach parity for either fee rule or invoice source. Across all 36 comparisons covering three years and three size charges, only 10 reached parity in any assignment for either grant route. None reached parity with 16 confidential senders in each balance group, even under the best assignment.

If an **external funder continues to pay setup fees** in the same proportion as during the rehearsal, the groups pay only the ordinary wallets’ 5.18920 BTH share while collecting the same awards. The table gives the largest number of smaller wallets that can send confidentially and still reach parity. Each range spans the 32 replay assignments. For either invoice source, both groups buy from the same invoice set.

| 2025 invoice source | Fee calculation | With external funding, maximum confidential senders among 32 smaller wallets, native grants (expected / best) | Same maximum, confidential grants (expected / best) |
| --- | --- | ---: | ---: |
| Lower | Average wealth first | 4–6 / 7–9 | 4–5 / 6–8 |
| Lower | Average fee factors | 3–5 / 6–8 | 3–5 / 6–8 |
| Higher | Average wealth first | 7–8 / 11–12 | 6–7 / 9–11 |
| Higher | Average fee factors | 5–7 / 9–10 | 5–6 / 7–9 |

Even with that external funding, the most favorable of the four 2025 comparisons allowed **12 of 32 smaller wallets** to send confidentially while reaching parity, against **20 of 32 larger wallets**. Across all four comparisons the maximum under random assignment within each route was **8 of 32** smaller wallets. If an observer knows the outgoing route of one uniformly sampled wallet in those parity cases, guessing “larger” for confidential and “smaller” for native is correct at least **62.5%** of the time, or **75%** under the within-route expectation. The prior is 50%. This conditional calculation uses a known wallet’s route. Measuring what an observer could infer about unidentified transactions would require evidence on wallet linkage and payment frequency.

For gross fees `S` and `L`, combined ordinary-wallet awards `P` and smaller-wallet awards `X`, parity requires `2(S − X) ≤ L − (P − X)`. The simulation scales the matched-invoice gross fees to each combined fee budget, holds their ratio fixed, and tests the inequality using exact rational arithmetic. The [case results](generated/ct-award-wallet-incidence.json) give assignment counts for every number of smaller confidential senders. A result of −1 for the maximum means that no assignment of routing counts reached parity in that seed. Actual household funding sources, mining income, adoption choices and repricing after input selection remain unmeasured.

## Reproduction

The [numbered test-wallet fixture](generated/ct-award-owners.json.gz) lists grant recipients, ordinary senders and recipients, amounts, fees and previously selected award positions. The [machine-readable results](generated/ct-award-wallet-routing.json) include the 260 group cases and 128 single-wallet comparisons with their before and after values. The native ticket fixture supplies draw order, maturity and amounts. The code uses Python 3.10 or newer.

```sh
python3 scripts/research/ct-economics/award_owners.py --check
python3 scripts/research/ct-economics/award_wallet_incidence.py --check
```

To rebuild the numbered fixture from retained exercise sources, supply the November controller archive and the common public validator export. The reducer checks both against pinned digests before extracting the necessary receipt data.

```sh
python3 scripts/research/ct-economics/award_owner_fixture.py controller.tar.gz common.jsonl.gz ct-award-owners.json.gz
```
