# What it costs to deliver and spend a fee return

In the 72-hour native rehearsal, all 64 wallets spent fee awards. A confidential payment carrying the largest modeled three-day return would behave differently. Its value was 0.096599173762 BTH. A sponsor paid 0.706158430208 BTH to send exactly that amount to a training wallet on a private five-validator chain. How often a wallet is paid and what else it can spend alongside the return both affect its value to the customer.

## When rehearsal wallets used native awards

The replay follows each award outpoint from credit to the input of a recorded transfer, checking the owner and amount. The wallets began with 0.8 BTH each. They received 19,700 awards worth 3.08508 BTH and spent 17,871 worth 2.85290 BTH by height 7,772. Across the three days each wallet received between 0.04000 and 0.05738 BTH. The first observed spend occurred 11 blocks after the award. The 720-block lottery eligibility rule governs when an output can itself win an award. [Recorded wallet inputs](ct-award-wallet-routing.md) · [Spend counts and values](generated/ct-return-spending.json)

| Blocks after credit | Awards with full follow-up | Awards spent by that age | Share of award value spent | Range by wallet, by value |
| ---: | ---: | ---: | ---: | ---: |
| 30 | 19,700 | 1,540 (7.8%) | 10.94% | 2.54–19.75% |
| 360 | 18,887 | 14,140 (74.9%) | 79.64% | 59.04–99.76% |
| 720 | 17,685 | 16,439 (93.0%) | 94.46% | 82.02–100% |
| 1,440 | 15,318 | 15,318 (100%) | 100% | 100% in all 64 wallets |

Each row includes only awards old enough for the full observation window. By 720 blocks, 12 of the 64 wallets had spent the full value of their eligible awards. By 1,440 blocks all 64 had done so. Unspent awards at the closing tip still belonged to their recipients. The workload used scripted activity and equally funded wallets, so it supplies no estimate of collection rates at different household balances.

## Separate confidential payouts

In a counterfactual replay the 64 wallets share 6.173464438113 BTH in proportion to their 22,240 completed purchases. Per wallet that produces 0.096044006096–0.096599173762 BTH for the full period. Restricting the return to the wallets’ own financing gives 0.064585007193–0.064958330935 BTH. The confidential candidate charges at least 0.25 BTH times the larger of the input and output counts, before the origin charge. At this price one dedicated payment per purchase costs at least **5,560 BTH**. One per wallet at the end costs at least **16 BTH**, or **32 BTH** if each sender also needs change. Both totals exceed the entire available pot. [Award financing and individual allocations](ct-fee-return-budget.md)

Even if returning the funds costs the recipient nothing, a recipient holding only these notes cannot pay one picocredit. The wallet-pricing regression tries the highest possible total for every input count from one to 16, allowing notes from different wallets to be pooled and charging zero for their origin. A customer who also has a larger receipt faces a different question, because a second input can fit within the size fee already charged for two outputs. [Wallet-pricing regression](../../botho-wallet/tests/ct1_settlement.rs)

## A purchase with the return and another receipt

A fresh private committee started at height 17,002 of an archived mainnet-genesis rehearsal. Five local validators confirmed the sponsor’s transfer at height 17,003. The customer then received one 50 BTH mining reward in the same origin epoch at height 17,041. The committee advanced to height 17,244 to provide ordinary age-matched funding inventory for both receipts. The return was 241 blocks old and the reward was 203 blocks old. The experiment measures a customer who possesses both receipts at that age.

At that parent, diagnostic rings held the funding source fixed. The return alone could not pay one picocredit. For a 1 BTH invoice the reward alone and the pair both quoted **0.706158430208 BTH**. Adding the return increased the customer’s capacity for a payment with change by the full **0.096599173762 BTH**. The predeclared invoice rule selected the first 0.01 BTH increment above the reward’s capacity with change. The reward alone could not pay the resulting **49.30 BTH** invoice.

For the actual purchase the customer entered the invoice and the ordinary wallet chose its own rings. It displayed **49.30 BTH** to the recipient, a **0.706158430208 BTH** fee and **0.090440743554 BTH** change. During **45.01 seconds** of review one new block was certified. The customer approved once. The wallet submitted once against the newer parent and all five validators confirmed the purchase at height 17,246. A reopened wallet recovered that decision through another replica.

On macOS and Ubuntu arm64, readers checked both transactions and their quorum certificates, opened all four outputs with the published training keys, and matched the two purchase input images to the 50 BTH reward and the sponsor’s return. Fresh databases restored from the public snapshot produced the same closing state and spent heights. Both systems ran on one host. The sender, recipient and cohort labels come from the private exercise. The public transaction exposed a two-input spend and a fee. The cost to the sponsor and the extra purchasing capacity for this recipient are separate measurements. [Rehearsal amounts, controls and closing state](../operations/testnet-stress-evidence/2026-12-06-ct-return-spending.json)

## How often can a diary wallet be paid?

The separate 100 and 200 BTH diary simulation uses the proposed validator prices. It pays one confidential transfer per wallet every stated number of days. The sponsor deducts transfer fees from the redirected award budget before dividing the balance per completed purchase. The original recipients keep the remaining share of their awards. Both household groups must have nonnegative net fees and the smaller group must pay no more per BTH of opening balance. One redirection rate must work across both invoice panels, three diary years, five cache miss rates and every previously tested allocation of old awards. [Price inputs](ct-closed-issuance.md) · [Prior allocations](ct-fee-return-budget.md)

| Payout frequency | Minimum share of awards redirected, exact one-input payout | Minimum share when the sponsor needs change |
| --- | ---: | ---: |
| Daily | No feasible share | No feasible share |
| Every 7 days | 87.05% | 89.18% |
| Every 30 days | 85.56% | 86.00% |
| Every 90 days | 85.27% | 85.42% |
| Costless delivery assumption in the earlier study | 85.13% | 85.13% |

The table uses the lower Linux validator price, individually weighted fee factors and a 0.0025 BTH size unit. With change, redirecting 90% requires waiting at least six whole days between payouts. Redirecting 100% reduces that minimum to three days. Daily payments failed for all 16 prices. At weekly, monthly and 90-day intervals four of eight weighted-factor prices qualified, and all eight pooled-wealth prices missed the target, for both payout shapes. [All payment periods](generated/ct-return-periods.csv) · [Minimum whole days](generated/ct-return-period-thresholds.csv)

The frequency comparison assumes full collection, a positive claim for each wallet in each period, a prepared funding input, and the lowest modeled fee for the stated payout shape. They hold purchases fixed and exclude setup, extra inputs, spending costs and any future recycling of the transfer fees. Longer intervals also leave a customer waiting for funds. Eligibility proofs and private delivery still need a working design. At the same lower Linux price, the fee and public origin tag on a completed payment identified the modeled balance group with up to **69.01% balanced accuracy** on 2025 invoices. An observer who knew 30 offers and could see the number completed scored up to **62.09%** with full participation. The training panels covered 2023–24. The observers see different records, and their combined accuracy and ability to link periodic payouts remain unmeasured. [Fee and tag results](generated/ct-fee-return-settings.csv) · [Unequal delivery and linked claim counts](ct-return-participation.md)

The same model can price a transfer that is delivered but cannot be used during the period. It charges the sponsor for every transfer and counts only the usable share against each group’s burden. The rest stays with the original recipient. With weekly payouts requiring change and 90% of awards redirected, at least **99.63%** of smaller wallets’ return value must be usable when larger wallets can use all of theirs. If both groups can use the same fraction, the minimum is **99.26%**. Paying every 30 days lowers the two thresholds to **98.24%** and **96.47%**. These are group-level break-even fractions. The native rehearsal had different prices, funding and balances, so its spend frequencies cannot supply the missing fractions. [Usable shares by period and group](generated/ct-return-period-access.csv)

The follow-up prices recipient spending, compares the same invoices for 100 and 200 BTH wallets, and measures what their public fees reveal. [Matched return study](ct-matched-return-use.md)

## Reproduce

Run the following commands at the repository root. The Python checks use the retained native wallet records, replay inputs and matched-invoice panels. The Rust test calls the candidate wallet’s fee function.

```sh
python3 scripts/research/ct-economics/test_return_spending.py
python3 scripts/research/ct-economics/return_spending.py --check
python3 scripts/research/ct-economics/return_delivery_cost.py --check
cargo test --locked -p botho-wallet --features ct1-wallet --test ct1_settlement
```
