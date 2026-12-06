# Confidential wallet fees with a sender's maximum

A wallet's choice of inputs changes both the fee it offers and which payments
it can fund. In a paired simulation, automatic selection found a payment below
the sender's ceiling in **757 of 1,792 cases**, up from **598** when the wallet
applied the ceiling to its first funded quote. All 598 previously acceptable
quotes returned the same input count, fee and change under the same seed.

| Opening inventory | Cases | First quote under the ceiling | Wallet searches within ceiling |
|---|---:|---:|---:|
| One output holding the entire balance | 448 | 129 | 129 |
| Ten equal outputs | 448 | 187 | 208 |
| All outputs worth 10 BTH | 448 | 170 | 212 |
| Ten 0.8 BTH receipts plus one reserve output | 448 | 112 | 208 |

For a 1 BTH purchase with ten 0.8 BTH receipts, the first quote spent the
reserve output. Its fee was **0.912316860416 BTH** for the 100 BTH wallet
and **4.898046511104 BTH** for the 1,000 BTH wallet. With a maximum of
0.51 BTH, both wallets instead selected two receipts totaling 1.6 BTH and
quoted **0.503221225472 to 0.506442450944 BTH** across the sampled rings.
Holding a larger reserve accounted for the original fee gap. A customer who
holds only one output has no other denomination to select.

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
**429 of 896**, up from **318**. The trial measures wallet funding and fee
incidence. Public disclosure across an actual population, future spending of
change and fee-pool awards require distinct observations.

## Reproduction

The CSV records every attempted amount, seed, ceiling, input count and fee.
A zero candidate input count means the selector found no qualifying set.
The SHA-256 digest is
`64be6d1056eb3df562070f520d8fde1d827b8fbce99a62ff45d9b1c956c84e0b`.

```sh
export BOTHO_CT_WALLET_CAP_CSV="$(mktemp)"
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib \
  commands::ct1_send::discovery::fee_study::capped_wallet_inventories -- --exact --ignored
```

[Wallet selection study](../../botho-wallet/src/commands/ct1_send/discovery/fee_study.rs) · [Mixed-input fee study](https://github.com/botho-project/botho/pull/2077)
