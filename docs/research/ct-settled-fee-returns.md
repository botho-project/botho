# Who received the fees from five confidential payments?

On the private rehearsal chain, two wallets paid 2.662316860416 BTH in fees. One supplier had mined most of the eligible rewards. It paid no fees in these five blocks and could recover 17 of the 20 new awards. The merchant paid 1.206158430208 BTH to forward two purchases and could recover none of the awards. For the household comparison below, a buyer owning only the two notes used to fund a purchase earns less than 0.001 BTH in expected awards over the four modeled payments.

## Certified payments and a fixed household purchase

The first three certified payments sent 49.35, 0.75 and 49.25 BTH from the original buyer (`payer`) to the merchant (`customer`). The merchant then sent 48 BTH to the first supplier (`fresh`) and 47 BTH to the second supplier (`bulk`). The original buyer and the second supplier both had mining histories. All four accounts are controlled test wallets. “Recovered” means the wallet derived the spend key and checked it against the stored output key. A negative net fee means the wallet received more in awards than it spent in fees. Principal, block subsidies and pre-existing awards are excluded from the cash flows. [Certified buyer payments](../operations/testnet-stress-evidence/2026-12-06-ct-mixed-invoice.json) · [Certified merchant payments](../operations/testnet-stress-evidence/2026-12-06-ct-merchant-incidence.json)

The household simulation gives two buyers separate funding notes from the original buyer’s opening inventory. Both buy goods that deliver exactly 45 BTH to a supplier. The merchant passes its forwarding fee through to each buyer. Each buyer holds one distinct 50 BTH mining reward. The smaller buyer also holds a 1 BTH older confidential receipt and the larger buyer holds a 48.293841569792 BTH older receipt. The two starting budgets are 51 and 98.293841569792 BTH. No other tickets belong to either modeled buyer. [Opening rings and source amounts](../operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json) · [Checkout and forwarding prices](ct-merchant-incidence.md)

The first two tables cover the five observed draws. The third prices the two hypothetical checkouts at the exposures of blocks 17,890 and 17,891 and their two onward payments at 18,112 and 18,114. The 49.35 BTH earlier payment remains an observed control. “Retain” allows the supplier to accept the merchant receipt’s tags. “Background” requires a payment with all origin weights cleared. Each net rate divides the buyer’s checkout and passed-through forwarding fees, less its expected award across all four draws, by its opening budget. Parity asks how much of the remaining awards would have to move to the smaller buyer to bring its rate down to the larger buyer’s rate, holding the latter’s rebate fixed.

The chart shows how supplier terms change the two net rates for each policy.

![Net fee rates for the two budgets across six tag and pricing choices with each supplier rule](generated/ct-settled-fee-returns.png)

The final table gives an observer the two possible funding baskets, one transaction and knowledge of the policy. “Yes” means this observation uniquely separates the two possibilities. The last column additionally gives the observer the correct link to the supplier transaction. The flat size-fee control uses fixed background tags. An observer in the wild would need evidence about alternative funding baskets and the probability of linking payments.

<!-- tables -->
| Rehearsal wallet | Fees paid (BTH) | Awards | Awards recovered (BTH) | Fees less awards (BTH) |
|---|---:|---:|---:|---:|
| payer | 1.456158430 | 3 | 0.361847529 | 1.094310901 |
| customer | 1.206158430 | 0 | 0.000000000 | 1.206158430 |
| fresh | 0.000000000 | 0 | 0.000000000 | 0.000000000 |
| bulk | 0.000000000 | 17 | 1.768005959 | -1.768005959 |

| Block | Fee (BTH) | Eligible tickets | Original buyer's tickets | Supplier-miner's tickets | Awards to buyer / supplier-miner |
|---:|---:|---:|---:|---:|---:|
| 17889 | 0.603079215 | 9293 | 169 | 9124 | 1 / 3 |
| 17890 | 0.250000000 | 9293 | 170 | 9123 | 0 / 4 |
| 17891 | 0.603079215 | 9293 | 171 | 9122 | 1 / 3 |
| 18112 | 0.603079215 | 9361 | 392 | 8969 | 0 / 4 |
| 18114 | 0.603079215 | 9361 | 394 | 8967 | 1 / 3 |

| Supplier tags | Checkout tags | Smaller budget net rate | Larger budget net rate | Expected award per buyer (BTH) | Extra share of other awards needed for parity |
|---|---|---:|---:|---:|---:|
| retain | equal_tags | 1.471% | 0.815% | 0.000042730 | 26.919% |
| retain | proportional | 1.673% | 0.868% | 0.000042730 | 30.072% |
| retain | older_only | 1.471% | 0.763% | 0.000042730 | 30.072% |
| retain | newer_only | 1.740% | 3.000% | 0.000042730 | 0.000% |
| retain | background | 5.782% | 7.475% | 0.000042730 | 0.000% |
| retain | flat | 1.471% | 0.763% | 0.000042730 | 30.072% |
| background | equal_tags | 7.937% | 4.171% | 0.000606522 | 29.472% |
| background | proportional | 5.984% | 4.223% | 0.000512557 | 15.581% |
| background | older_only | 10.093% | 5.237% | 0.000794453 | 30.073% |
| background | newer_only | 6.051% | 5.237% | 0.000418592 | 6.303% |
| background | background | 5.782% | 7.475% | 0.000042730 | 0.000% |
| background | flat | 1.471% | 0.763% | 0.000042730 | 30.072% |

| Checkout tags | Can the checkout fee distinguish the two budgets? | Can the fee and public tags distinguish them? | Fee and tags plus linked supplier fee |
|---|---|---|---|
| equal_tags | Yes | Yes | Yes |
| proportional | No | Yes | Yes |
| older_only | No | No | No |
| newer_only | Yes | Yes | Yes |
| background | Yes | Yes | Yes |
| flat | No | No | No |
<!-- /tables -->

## What changes the distribution

The certified fees produced 2.129853488332 BTH of awards and burned 0.532463372084 BTH. Every pico reconciled. The supplier-miner held between 95.79% and 98.18% of the eligible tickets and received 83.01% of the awards by value. The merchant's confidential sale receipts generated no entries in these native draws. Attributing awards to a specific fixture wallet required its opening keys. The aggregate concentration measured here is specific to this producer history. [Earlier payout ownership study](https://github.com/botho-project/botho/pull/2078) · [Confidential payout enrollment and disclosure study](https://github.com/botho-project/botho/pull/2079)

The two household mining rewards were too young to enter either checkout draw. Both entered the two later draws, each with one ticket among 9,361. Neither won on the certified seeds. The uniform-draw expectation gives each buyer one 9,361st of the distributed fees on those two blocks. Under independent uniform seeds the chance of winning at least one award in the two eligible draws is approximately 0.0854% per buyer. The 10,000-block window allows subsequent draws beyond this study. The result measures the share of these purchase fees a buyer could receive. Estimating lifetime returns requires subsequent network fees and participation.

When a supplier requires background funds, proportional checkout tags give the smaller buyer the higher net rate. To reach parity, the smaller buyer would need a further 15.58% of all awards going elsewhere on those four modeled payments. The equal checkout fee in this case conceals the difference between the budgets, but the public tag proportions distinguish them. Issuing background at checkout reverses the ordering of the net rates. Its fee distinguishes the budgets. Older-only tags and the flat control leave the two checkout observations identical, and each charges a higher fraction of the smaller balance. Across the six alternatives tested with this supplier, none both keeps the two checkout observations identical and gives the smaller budget a rate at or below the larger one. Different supplier terms, acquisition histories, fee rules or household ticket ownership can change this comparison. [Four-amount disclosure experiment](ct-mixed-invoice-access.md)

## How strongly must funding sources track wealth?

A 100 BTH household can afford either spending basket. The same is true of households with 125, 150 or 200 BTH. This second experiment holds the purchase, ticket supply and two baskets fixed while varying which household uses which basket. It puts the rest of each balance in idle confidential savings that earn no tickets on these draws and fixes which two notes fund each purchase. Each pair contains one household from each wealth group, one of each basket and two purchases of the same 45 BTH goods. Changing the assignment preserves both households’ combined fees and awards.

Call a pair *aligned* when the larger-balance household spends the larger of the two older receipts. At 50% alignment, both groups use each basket equally often. The average fee in BTH is then identical. With 100 and 200 BTH balances, the smaller group spends twice the share of its balance and the checkout gives an observer no information about the wealth group. Even a checkout that identifies the funding basket exactly cannot identify wealth when basket and wealth are independent.

The first table gives the minimum alignment needed for the smaller group's average net-fee rate to reach or fall below the larger group's rate. “Unattainable” means even assigning every larger receipt to the higher-balance household fails this test. The second table gives the first passing whole number of aligned pairs in a cohort of 100 pairs. Its observer knows the fee rule, the two possible funding baskets and their frequencies in each wealth group. It sees a single checkout's fee and public output tags. Correct classification is measured against a 50% baseline from equally sized wealth groups.

<!-- mix tables -->
| Supplier terms | Checkout policy | 100 vs 125 BTH | 100 vs 150 BTH | 100 vs 200 BTH |
|---|---|---:|---:|---:|
| retain | equal_tags | Unattainable | Unattainable | Unattainable |
| retain | proportional | Unattainable | Unattainable | Unattainable |
| retain | older_only | Unattainable | Unattainable | Unattainable |
| retain | newer_only | 60.34% | 68.61% | 81.01% |
| retain | background | 63.01% | 73.41% | 89.02% |
| retain | flat | Unattainable | Unattainable | Unattainable |
| background | equal_tags | Unattainable | Unattainable | Unattainable |
| background | proportional | 86.39% | Unattainable | Unattainable |
| background | older_only | Unattainable | Unattainable | Unattainable |
| background | newer_only | 72.19% | 89.94% | Unattainable |
| background | background | 63.01% | 73.41% | 89.02% |
| background | flat | Unattainable | Unattainable | Unattainable |

| Supplier terms | Checkout policy | Larger balance | Aligned pairs out of 100 | Wealth guesses correct | Wealth information per checkout |
|---|---|---:|---:|---:|---:|
| retain | newer_only | 125 BTH | 61 | 61% | 0.035 bits |
| retain | newer_only | 150 BTH | 69 | 69% | 0.107 bits |
| retain | newer_only | 200 BTH | 82 | 82% | 0.320 bits |
| retain | background | 125 BTH | 64 | 64% | 0.057 bits |
| retain | background | 150 BTH | 74 | 74% | 0.173 bits |
| retain | background | 200 BTH | 90 | 90% | 0.531 bits |
| background | proportional | 125 BTH | 87 | 87% | 0.443 bits |
| background | newer_only | 125 BTH | 73 | 73% | 0.159 bits |
| background | newer_only | 150 BTH | 90 | 90% | 0.531 bits |
| background | background | 125 BTH | 64 | 64% | 0.057 bits |
| background | background | 150 BTH | 74 | 74% | 0.173 bits |
| background | background | 200 BTH | 90 | 90% | 0.531 bits |
<!-- /mix tables -->

For 100 versus 200 BTH households whose suppliers require background funds, only the background checkout reaches parity. It requires 89.02% alignment at continuous frequencies. The first passing whole cohort has 90 aligned pairs, where the observer correctly infers the wealth group on 90% of checkouts. When the supplier accepts the receipt's tags, newer-only checkout tags reach parity with 82 aligned pairs and the observer is correct on 82%. This difference makes supplier acceptance economically material even at the same wealth ratio.

The calculation enumerates 101 allocations, including reversed assignments, for each of six policies, two supplier terms and three wealth ratios. Let the low- and high-receipt baskets cost `L` and `H` BTH after expected awards, let `q` be the aligned fraction, and let `k` be the larger-to-smaller balance ratio. The two groups pay `qL + (1−q)H` and `(1−q)L + qH` on average. When `H > L`, their rates are equal at `q = (kH−L)/((1+k)(H−L))`. The script checks every enumerated result against this equality and counts observer successes directly from public fee-and-tag frequencies. Wealth inference here comes from assumed source frequencies. Population estimates would require independent measurements of acquisition, saving and spending behavior. Identity, repeated-payment linkage, variation in purchase frequency and awards earned by other holdings are outside this experiment.

A follow-up replaces equal purchase frequency with three U.S. payment diaries and measures checking-band overlap in a separate U.S. family wealth survey. [Payment frequency and family wealth](ct-payment-frequency.md)

## Reproduction and scope

The ledger replay restores the signed checkpoints and applies all 229 intervening candidate blocks and their original quorum certificates. Before applying each fee-bearing block it enumerates the production candidate list, recomputes the pool, reproduces each winning outpoint and compares every award with the certified block. The replayed closing snapshot must match byte for byte. The native-wallet check attempts to recover each of 9,606 distinct candidate or award keys with all four public fixture accounts. Every entry matched exactly one account. The opening inventory scan authenticates the four distinct funded inputs used for the hypothetical budgets. No private validator keys are required. [Ledger verifier](../../botho/src/ledger/store/ct_origin/settlement/fee_returns.rs) · [Wallet verifier](../../botho-wallet/tests/ct_fee_return_owners.rs)

For the fee sensitivity check, production code reruns all ten distinct hypothetical leg prices on all five archived parent states, using the same candidate order, seed and cap. Each draw has four winners, a 50 BTH cap, zero incoming reserve and zero lottery emission. For each modeled fee it distributes the integer floor of 80%, gives the division remainder to the last winner and reproduces the same winning outpoints. This isolates redistribution conditional on the historical draw conditions. An alternative full chain would have its own blocks and seeds. The modeled checkouts use hidden input-amount weights, fixed ring composition and the inherited issuance measurements. The candidate has yet to settle those mixed-origin checkouts through the ordinary wallet. The ordinary 47 BTH single-origin control passed with one approval after 39.33 seconds of review spanning a new block. [Merchant wallet evidence](ct-merchant-incidence.md)

The macOS and Linux replays use ARM64 on the same physical host. The signed evidence packet contains raw draw lists, wallet ownership checks, snapshot references and replay instructions. The compact public data reproduces the tables with Python 3.10 or later from the repository root.

```sh
python3 scripts/research/ct-economics/settled_fee_returns.py report \
  --check docs/research/ct-settled-fee-returns.md
python3 scripts/research/ct-economics/wealth_source_mix.py \
  --check-report docs/research/ct-settled-fee-returns.md
```

[Public draws and price checks](../operations/testnet-stress-evidence/2026-12-06-ct-fee-draws.json) · [Signed evidence record](../operations/testnet-stress-evidence/2026-12-06-ct-settled-fee-returns.json)
