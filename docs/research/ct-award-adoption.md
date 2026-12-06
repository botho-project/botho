# Who can receive fees when payments become confidential?

If every ordinary payment in the 72-hour rehearsal had delivered confidential outputs from the start, every BTH returned through the candidate’s lottery would have gone to a mining reward or one of its subsequent awards. At 90% confidential use, families of earlier native payment outputs still received roughly one fifth of the money. How much of that money reaches small wallets depends on who owns those outputs. [Rehearsal traffic](../operations/testnet-stress-evidence/2026-11-26-x2-endurance.json) · [Candidate draw and wallet evidence](ct-settled-fee-returns.md)

## Where the money went

The recorded native chain collected **7.716830547735 BTH** in fees, burned **1.543366109622 BTH**, and awarded **6.173464438113 BTH** over 6,333 blocks. The emission contribution and closing pool were both zero. Each award names the previous output that won it. Following those links back to an original transfer or mining reward defines its family and assigns **3.141760000000 BTH** to payment outputs, including change, and **3.031704438113 BTH** to mining rewards. Payment families won 20,063 of 25,326 awards (79.2%) and received 50.9% of the money. Early fees accumulated before the first tickets matured. In the final 720 blocks payment families received 85.3% of the money.

In the simulation, routing a transaction confidentially means that none of its outputs enters the native lottery. The receiving wallet still gets its confidential payment. A wallet with an eligible mining reward or an older native receipt can continue winning, including through descendants of an award. Each of the four intermediate adoption rates uses 32 deterministic assignments of the 22,411 payments. Ranges are the smallest and largest results from those assignments. The last column gives smaller wallets every payment-family award. It counts the matched-invoice cases that reach parity using either the full history or the last 720 blocks. The calculation assumes neither household group owns mining-family awards.

| Payments routed confidentially | Paid BTH going to native payment families | Same share in final 720 blocks | Original mature payment outputs publicly linked to awards | Cases reaching parity out of 36, full run / final 720 blocks |
|---:|---:|---:|---:|---:|
| 0% | 50.9% | 85.3% | 26.2% | 36 / 36 |
| 25% | 47.6–48.6% | 77.3–81.5% | 21.9–22.5% | 36 / 36 |
| 50% | 42.3–44.1% | 69.8–73.7% | 16.7–17.5% | 36 / 36 |
| 75% | 31.0–34.7% | 53.0–57.7% | 9.5–10.4% | 31–35 / 36 |
| 90% | 16.8–22.2% | 28.7–38.1% | 4.1–4.8% | 3–10 / 26–36 |
| 100% | 0.0% | 0.0% | 0.0% | 0 / 0 |

The public-link column uses the same 43,961 original payment outputs large enough and old enough to qualify by the last draw. On the recorded chain, 11,508 of them can be traced to at least one award through published winning outpoints. Moving payments to the confidential path removes those new receipts from this form of public linkage and from the draw. Each count is an output. A person may own several outputs, and wallet balances and personal identities remain unknown.

**Switching an existing chain has a different short-term result.** When all 12,420 payments from block 3,887 onward use the confidential path, native payment families still collect **1.85382 of the 2.31840 BTH** paid after the switch (80.0%). Every such payment family started before the switch. They still receive 77.2% of the money in the last 720 blocks. The entire rehearsal is shorter than the 10,000-block eligibility window, and a new award can itself mature. This trace cannot establish a steady-state migration rate.

### Projecting three ticket lifetimes after a switch

This second simulation starts after the last recorded block, so **all 22,411 original transfers were native**. It cycles through the last 3,886 observed blocks of transaction counts, output eligibility, fees and rewards for 30,000 synthetic blocks. One branch continues sending native payments. In a paired branch, every new payment is confidential. The two branches share future block randomness and transaction timing. Four paired runs use different random seeds and start at different points in the same traffic cycle. The ranges below describe those four modeled histories.

| Blocks after the switch | Old payment families, native payments continue | Old payment families, all new payments confidential | Direct awards to old payment outputs, all new payments confidential | Distinct old payment outputs whose families win, confidential case |
|---:|---:|---:|---:|---:|
| 1–10,000 | 54.5–56.8% | 76.5–77.5% | 36.2–38.1% | 15804–15973 |
| 10,001–20,000 | 9.4–10.6% | 51.4–52.6% | 0.0% | 7025–7195 |
| 20,001–30,000 | 1.5–1.8% | 33.9–34.6% | 0.0% | 3749–3836 |

After every original payment ticket had expired, its family could still win through a younger award. With all new payments confidential, **51.4–52.6% of returned BTH** went to these earlier payment families in blocks 10,001–20,000 after the switch. In blocks 20,001–30,000 they still received **33.9–34.6%**, spread across 3,749–3,836 original payment outputs. Continuing native payments reduced the old families’ share to **1.5–1.8%** in that third window as new recipients also acquired tickets. A household entering after an all-confidential switch solely through a confidential receipt would have no ticket in any of these draws.

The opening inventory reproduces every original winning outpoint using the first eight bytes of each transaction or block hash and its output index. The simulator checks for collisions and preserves the original candidate rotation through height 7,772. Each later height uses fresh pseudo-random identifiers and a new synthetic draw seed. A projected winner generates a fresh eligible ticket for the same family once it matures. The synthetic blocks hold late-campaign fees, subsidy policy and payment activity fixed. Actual adoption, future recipients, and equilibrium incidence remain unknown. [Projection results](generated/ct-award-migration.json)

A subsequent study recovered the owners of the rehearsal’s payment and change outputs from the controller’s records and reconciled every test wallet’s closing balance. It measures who gives up awards when only one wallet changes its payment route. [Wallet-level fee returns](ct-award-wallet-routing.md)

## What would smaller wallets need to recover?

The household comparison uses 100 and 200 BTH opening balances, equal group weights and identical invoices within each of the 36 [matched-invoice cases](ct-ring-checkout.md#giving-both-wallet-sizes-the-same-invoices). The smaller group paid 1.44–2.21 times as much per opening BTH before awards. For each case, assume the groups own all payment-family awards and none of the mining-family awards. Scale the payment-family award pool to the groups' combined gross fees using the fraction of collected fees reaching payment families in the replay. This is a sensitivity calculation combining two data sets. The household owners of the endurance tickets are unknown.

Even in the original all-native case, the smaller group would need **54.4% to 80.3%** of the payment-family BTH for its net fees per opening BTH to fall to the larger group's rate. An equal division fails in every case. At 90% confidential use, assigning the smaller group *all* available payment-family BTH reaches parity in only **3 to 10 of 36 cases**, depending on which transactions remained native. Using only the award and fee flows in the final 720 blocks at 90% adoption raises that upper bound to **26–36 cases**. A short late sample can therefore give a much more favorable picture than the full run. At 100% adoption there are no payment-family awards in this from-genesis simulation. A small wallet that mines, or receives a miner’s proceeds through a separate payment, has different cash flows from these two modeled buyers.

For gross fees `S` and `L` and total payment-family returns `P`, giving fraction `q` of those returns to smaller wallets gives net rates `(S − qP) / 100` and `(L − (1 − q)P) / 200`. When `P > 0`, parity requires `q ≥ (1 + (2S − L) / P) / 3`. For `P = 0`, compare gross rates directly. The 36 cases reuse three years of diaries, two choices of invoice source, three size charges and two calibrated fee rules. Each diary year contributes multiple related comparisons.

### Comparing the two pricing rules on the same 2025 purchases

The table fixes the transaction-size charge at 0.025 BTH, gives each wallet two receipts, sets the newer receipt’s age to 180 blocks and routes 90% of endurance payments confidentially. Each pair of rows gives the 100 and 200 BTH wallets identical diary invoices. The observer sees the fee and public output tags on a covered purchase and trains on the earlier diary years. Its constant-guess accuracy is 50.0–50.8%. An award share above 100% exceeds the available money. [Checkout model and input composition](ct-ring-checkout.md#giving-both-wallet-sizes-the-same-invoices)

| 2025 invoice source | Fee calculation | Invoices cleared by smaller wallet | Wallet-size guesses correct | Share of payment-family awards needed by smaller wallets, full run | Share needed, final 720 blocks |
|---|---|---:|---:|---:|---:|
| Lower | Average wealth first | 78.9% | 67.8% | 112.9–138.5% | 79.6–94.7% |
| Lower | Average fee factors | 86.1% | 66.1% | 114.3–140.4% | 80.5–95.9% |
| Higher | Average wealth first | 78.0% | 67.1% | 105.0–128.1% | 75.1–88.7% |
| Higher | Average fee factors | 84.6% | 66.7% | 109.6–134.2% | 77.7–92.2% |

Averaging the fee factors cleared more checkouts for the smaller wallet and reduced the observer’s success on both invoice sets. It also raised the fraction of payment-family returns needed to equalize net fees per opening BTH. Neither rule had enough of those returns over the full replay. In the final 720 blocks, both had enough *if* smaller wallets held a large majority of those returns. The historical award records leave that ownership unknown. An observer combining public award links with checkout signals remains untested. The mixed-input pricing decision remains open.

## Reproducing the comparison

Two archived validators agreed on every exported block through height 7,772, hash `8dd3361c88bea2cffb12256de955cfe94bd84e2a47803c25b8b21d6e30f950f9`. The ranked fixture retains output order, threshold eligibility, draw seeds, rotation positions, fee accounting and the original ordered awards. The native replay must reproduce each winner, amount, burn and block payout. A separate wallet lineage census checks the original mining/payment split. The 5,930 awards on prior awards are each attributed to their own original family. [Ranked fixture](generated/ct-award-tickets.jsonl.gz) · [Machine-readable outcomes](generated/ct-award-adoption.json)

The replay holds historical fees, block rewards, output order and randomness fixed while varying transaction-level eligibility. It follows the 720-block maturity rule, inclusive 10,000-block age limit, 10,000-candidate rotated window, four draws without replacement, payout cap, integer rounding and reserve carry. Simulated awards can mature, compete and win again. The archive supplies one launch-period traffic pattern. Alternate transaction contents would change block hashes and seeds on a live network. Users might also change how they spend, mine or route payments when fees change. The counterfactuals isolate the effect of ticket eligibility.

Run the following commands from the repository root with Python 3.11 or newer.

```sh
python3 scripts/research/ct-economics/test_award_adoption.py
python3 scripts/research/ct-economics/award_adoption.py --check
python3 scripts/research/ct-economics/award_migration.py --check
```

To regenerate the fixture, use two separate scratch copies of the archived validator ledgers and the signed wallet census. For each ledger set `BOTHO_AWARD_LEDGER` to its directory and `BOTHO_AWARD_TRACE` to a distinct JSONL output path. Then run the exporter and reduce its two outputs.

```sh
cargo test --release --locked -p botho --test ct_economics_simulation award_trace::export -- --ignored --exact
python3 scripts/research/ct-economics/award_fixture.py n1.jsonl n5.jsonl lineages.jsonl.gz ct-award-tickets.jsonl.gz --key-prefixes ct-award-key-prefixes.bin
```
