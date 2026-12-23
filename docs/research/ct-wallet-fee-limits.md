# Confidential wallet fees with a sender's maximum

A wallet's choice of inputs changes both the fee it offers and which payments
it can fund. In a paired simulation, automatic selection found a payment below
the sender's ceiling in **777 of 1,792 cases**, up from **577** when the wallet
applied the ceiling to its first funded quote. All 577 previously acceptable
quotes returned the same input count, fee and change under the same seed.

| Opening inventory | Cases | First quote under the ceiling | Wallet searches within ceiling |
|---|---:|---:|---:|
| One output holding the entire balance | 448 | 112 | 112 |
| Ten equal outputs | 448 | 176 | 227 |
| All outputs worth 10 BTH | 448 | 160 | 219 |
| Ten 0.8 BTH receipts plus one reserve output | 448 | 129 | 219 |

For a 1 BTH purchase with ten 0.8 BTH receipts, the first quote spent the
reserve output. When its ring included a native reward, its fee was
**0.912316860416 BTH** for the 100 BTH wallet and **4.898046511104 BTH** for
the 1,000 BTH wallet. With a maximum of 0.51 BTH, those wallets instead
selected two receipts totaling 1.6 BTH and quoted **0.500000 to
0.506442450944 BTH** across the sampled rings. Holding a larger reserve
accounted for the original fee gap. A customer who holds only one output has
no other denomination to select.

Across the 200 newly fundable cases, the median fee reduction was larger for
the 1,000 BTH wallets. Each comparison prices the same purchase twice. The
starting quote exceeded the ceiling, so these reductions compare offered
prices. The simulation records no revenue from a declined payment.
[Repeated purchases with the resulting change](ct-wallet-repeat-purchases.md)

| Wallet balance | Newly fundable cases | Same input count | One additional input | Median fee reduction from first quote |
|---|---:|---:|---:|---:|
| 100 BTH | 72 | 42 | 30 | 9.3% |
| 1,000 BTH | 128 | 68 | 60 | 45.2% |

A sender willing to pay at most 10% of the purchase could make none of the
0.5 or 1 BTH purchases in either cohort. The candidate charges at least
0.25 BTH for one input and one output, and at least 0.5 BTH when it returns
change. The 10% ceiling is a study assumption. Its effect on smaller payments
persists even when the wallet can select small receipts.

| Purchase | First quote within 10% | Wallet finds a quote within 10% |
|---|---:|---:|
| 0.5 BTH | 0 / 128 | 0 / 128 |
| 1 BTH | 0 / 128 | 0 / 128 |
| 5 BTH | 2 / 128 | 25 / 128 |
| 10 BTH | 97 / 128 | 97 / 128 |
| 50 BTH | 128 / 128 | 128 / 128 |

## How much the size fee contributes

Repricing the wallet's first offer gives a separate comparison of the fee
rule. Each cell counts the offers within 10% of the purchase, out of 128.
The same inputs and rings are used at each price. Only the per-unit size fee
changes. The origin charge, its rounding and the recipient amount stay
fixed. All 640 first offers were funded before applying a ceiling, and all
one-input offers returned change. With two or more inputs the input count
sets the number of chargeable units for either output shape.

| Purchase | 0.25 BTH per unit | 0.125 BTH per unit | 0.025 BTH per unit |
|---|---:|---:|---:|
| 0.5 BTH | 0 | 0 | 2 |
| 1 BTH | 0 | 0 | 2 |
| 5 BTH | 2 | 50 | 97 |
| 10 BTH | 97 | 97 | 97 |
| 50 BTH | 128 | 128 | 128 |

Halving the size fee brings 48 more 5 BTH first offers within the limit.
Even with a 90% cut, 126 of 128 first offers still exceed the limit for a
1 BTH purchase. A customer using other inputs could get a different price.
These counterfactuals do not measure changes in traffic, validator revenue
or customer behavior under a new rule.

## What a public fee revealed about the wallet balance

For a matched 1 BTH purchase, the two balances and four inventories are
equally common. The table gives the average information in the final fee
and input count about the buyer's wealth cohort, conditional on a purchase
being funded. A ledger observer sees the resulting payments. The counts
also include the wallet attempts that the simulation could observe locally.

| Extra background payments per block | Sender ceiling | Funded, 100 BTH wallets | Funded, 1,000 BTH wallets | Wealth information per funded payment, bits |
|---:|---|---:|---:|---:|
| 0 | No ceiling | 32 / 32 | 32 / 32 | 0.311 |
| 0 | 0.51 BTH | 8 / 32 | 8 / 32 | 0.000 |
| 3 | No ceiling | 32 / 32 | 32 / 32 | 0.289 |
| 3 | 0.51 BTH | 18 / 32 | 21 / 32 | 0.002 |

In the first capped row, only the wallets with small receipts and a reserve
could pay. Both cohorts paid the same fee. With three extra payments per
block, other inventories sometimes supplied rings that fit the ceiling. The
figures depend on those inventories, eight sampled ring draws and equal
starting priors. They describe the fee and input count alone. Historical
transactions, timing and the other public ring data could reveal more.

## How long small receipts need to age

Two 0.8 BTH receipts arrived 37 blocks apart in the private rehearsal. Each
needs 19 age-matched decoys to fund the same 1 BTH payment. With one native
reward per block and only the three funding transfers, a window around the
younger receipt still lacked enough outputs at age 179. At age 180 every
pair of window offsets could supply two disjoint rings. At three additional
two-output payments per block, every pair could supply them by age 20.

| Younger receipt age in blocks | Eligible offset pairs, sparse traffic | Eligible offset pairs, three extra payments per block |
|---:|---:|---:|
| 19 | 0% | 0% |
| 20 | 0% | 100% |
| 179 | 0% | 100% |
| 180 | 100% | 100% |
| 244 | 100% | 100% |

The calculation enumerates every offset in the wallet's age window for
each real input. It excludes both spendable receipts from both decoy pools,
counts at least 19 eligible outputs per ring and requires 38 across their
union. It includes the change from the funding transfers. The percentages
measure whether enough public outputs exist for that pair of windows.
The traffic assumption and the 37-block spacing matter. Two receipts at the
same height would compete for more of the same decoys.

The running wallet agreed at two sampled ages. The attempt started at
height 17,235 could quote the large receipt and declined the capped purchase.
At height 17,263, with the younger receipt 187 blocks old, the wallet offered
two inputs for a fee of 0.506442450944 BTH. Both age checks ended before
submission.

## Two certified payments from the same wallet

The customer sent 1 BTH twice on five private validators. With a 0.51 BTH
maximum, the revised wallet spent both 0.8 BTH receipts. One block advanced
during the 34.1 seconds the fee was on screen.
The wallet confirmed the transfer after one approval. For the subsequent
uncapped purchase it spent the original 24 BTH receipt. Both wallet versions
had already offered that same uncapped price at the initial tip. The preceding
wallet rejected the 0.51 BTH ceiling. Both wallets used automatic discovery.

| Paid from | Fee, BTH | Change, BTH | Signed transaction bytes | Warm proof verification, macOS / Linux |
|---|---:|---:|---:|---:|
| Two 0.8 BTH receipts | 0.506442450944 | 0.093557549056 | 6,928 | 17.6 / 18.4 ms |
| One 24 BTH receipt | 0.603079215104 | 22.396920784896 | 5,374 | 12.4 / 13.7 ms |

The two-input payment cost the customer 0.096636764160 BTH less
(16.0%). It used 1,554 additional bytes. The customer already
owned the receipts. The senders paid 0.706158430208 BTH for each of the two
deposits. Sending extra transactions solely to obtain smaller denominations
would introduce those funding costs.

Both proof measurements are medians of 15 warm, single-thread verifications
of the recorded wire on the same ARM64 host. They exclude certificate checks,
wallet recovery, disk and network. All five validators agreed on both receipts.
A separate reader verified both output amounts and the quorum signatures.
It used the customer's test wallet keys to establish exactly which incoming
receipts funded each purchase.
[Certified evidence and source revisions](../operations/testnet-stress-evidence/2026-12-06-ct-wallet-fee-ceiling.json)

## What was priced

Each case is a fresh ordinary payment from a synthetic wallet holding 100 or
1,000 BTH. The recipient amount is 0.5, 1, 5, 10 or 50 BTH. The ceiling is
0.51 BTH, 1 BTH, or 10% of the purchase, counting coincident ceilings once.
Eight seeds select age-matched, disjoint rings for each combination. These
are hypothetical inventories with equal representation in the grid. They
supply no estimate of their frequency in a live population.

The wallet runs its production input selector and exact fee calculation,
including the one-output exact-spend rule and its 19 distinct decoys per
input. The first quotation is also calculated with automatic selection, then
compared with the sender's ceiling. When that first quote is affordable, the
test checks the fee, input count and change against the revised selection.
The simulation reads every selected ring back, checks its public members
and recomputes its charge, fee and change. A wallet can have a balance above
the purchase and still lack a selected combination with suitable decoys and
an acceptable fee. The search considers two sets of real inputs per epoch
after a quote exceeds the ceiling.

All wallets see the same 100 possible private receipts, two blocks apart.
The modeled origin epoch has 863,950 BTH of gross issuance at height 17,290.
The relevant 2,000 domestic blocks each contain one native reward. The two
traffic settings add either zero or three background payments per block,
each creating two confidential outputs in the same epoch. Their role here
is to supply ring members. A different sampled ring can change the fee on
the same denomination. With zero extra payments the wallet found **328 of
896** capped payments, up from **280**. With three extra payments it found
**449 of 896**, up from **297**. The trial measures wallet funding and fee
incidence. Public disclosure across an actual population, future spending of
change and fee-pool awards require distinct observations.

## Reproduction

The CSV records every attempted amount, seed, ceiling, input count and fee.
A zero candidate input count means the selector found no qualifying set.
The SHA-256 digest is
`3875a349abaab3088b601a64528da4617245425b8e5872a65622bba356a65f20`.
[All 1,792 paired quotes](generated/ct-wallet-fee-limit-quotes.csv)

```sh
export BOTHO_CT_WALLET_CAP_CSV="$(mktemp)"
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib \
  commands::ct1_send::discovery::fee_study::capped_wallet_inventories -- --exact --ignored
python3 scripts/research/ct-economics/wallet_fee_visibility.py "$BOTHO_CT_WALLET_CAP_CSV"
python3 scripts/research/ct-economics/receipt_ring_supply.py
```

[Wallet selection study](../../botho-wallet/src/commands/ct1_send/discovery/fee_study.rs) · [Mixed-input fee study](https://github.com/botho-project/botho/pull/2077)
