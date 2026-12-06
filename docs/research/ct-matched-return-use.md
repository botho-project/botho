# What does a small fee return buy?

A private five-validator committee delivered the same **0.096599173762 BTH** return to wallets holding 100 BTH and 200 BTH. With the candidate’s installed fees, neither wallet gained a payable first purchase among 2,228 recorded purchase-days. The 100 BTH wallet did gain access to the deliberately selected 99.09 BTH invoice. More frequent returns can also cost the recipient more to spend. Once the simulation charges both parties, none of the 16 prices tested supported weekly payouts under the household fee target. [Invoice coverage](generated/ct-return-invoice-coverage.csv) · [Payout costs](generated/ct-return-redemption-cost.csv)

## The same invoice on the private ledger

Each wallet recovered one principal receipt at its default address and one return at subaddress 17. All four outputs had the same origin epoch. The sponsor manually funded both returns at the largest modeled three-day allocation in the earlier 64-wallet study and paid 0.706158430208 BTH to deliver each one. Both wallet balances were fully liquid in these two receipts. The matched experiment used an independently keyed four-of-five committee anchored at a native rehearsal checkpoint at height 17,002. A full ownership scan found both test accounts empty at that checkpoint. A separate scan of the pre-purchase ledger checked every unspent receipt and reward in each account. [Previous purchase and sponsor costs](ct-return-spending.md)

During setup, a busy status response interrupted the local controller after the sponsor submitted the 200 BTH transfer. After restart, all five validators reported the same certified decision. A reopened wallet verified the original payment through another replica. The capture recorded one submission.

At height 17,464 the later return was 200 blocks old. Two views of each account scanned the same chain. The ordinary recovered wallet used its default customer subaddress range from zero through 10,000. The control set that range to subaddress zero, where its principal was held. Both scans included the reserved change address, which held no funds. Neither view specified input rings. The common test invoices were 25 BTH, the first cent beyond each wallet’s principal-only capacity with change (99.09 and 198.68 BTH), and the smaller wallet’s exact principal drain (99.337683139584 BTH). Each view requested three independent quotes at each edge and one at each other amount. Customers declined every displayed quote. These 32 trials made no submissions.

At 99.09 BTH the principal-only view of the 100 BTH wallet refused all three draws. With its return visible, the wallet quoted all three times. At 198.68 BTH the 200 BTH wallet quoted zero times with its principal alone and once in three draws with its return visible. These are random wallet draws on the common parent. The separate enumeration below gives the probability for every possible draw.

| Ordinary settlement of 99.09 BTH | 100 BTH wallet | 200 BTH wallet |
| --- | ---: | ---: |
| Inputs | 2 | 1 |
| Fee, BTH | 0.912316860416 | 1.324633720832 |
| Change, BTH | 0.094282313346 | 99.585366279168 |
| Seconds of fee review | 45.01 | 45.01 |
| Approval prompts accepted | 1 | 1 |
| Unsigned attempts refused before approval | 0 | 0 |
| Submissions | 1 | 1 |
| Funding history requests | 546 | 546 |
| Certified height | 17466 | 17468 |

For this one invoice the fees were 91.23 and 66.23 basis points of the respective 100 and 200 BTH opening principals. One new block was certified while each customer reviewed the fee. Both ordinary wallets submitted against the newer parent and five replicas confirmed each payment. The smaller wallet spent its principal and return. The larger wallet paid with its principal and retained the return at subaddress 17. Each freshly recovered customer wallet fetched about 47.5 MB of funding history before paying. Reopened wallets verified the decisions through two other replicas. macOS and Ubuntu arm64 readers on one host checked all seven transaction wires, their quorum certificates, 14 output openings, each spent image, the unspent larger-wallet return and the pre-purchase funding inventory in a restored snapshot. [Receipts, controls and closing state](../operations/testnet-stress-evidence/2026-12-06-ct-matched-returns.json)

At the closing height, the larger wallet held 99.681965452930 BTH. Both wallets then declined a second 25 BTH invoice before approval. [Successive purchases and the availability of change](ct-second-checkout.md)

## What a reused training account changed

The first attempt used a different committee and a reused account. Its 100 BTH principal was visible, but a scan of the entire archive also recovered **17,000 older mining rewards totaling 850,000 BTH**. The larger account held only the intended 200 BTH and its return. Even with subaddress 17 hidden, the reused account quoted 99.09 BTH using two inputs totaling 150 BTH, the 100 BTH receipt and a 50 BTH reward. Its 25 BTH quote cost **0.912316860416 BTH**, the same fee as the independently inventoried 100 BTH wallet. We stopped that attempt before either sale was signed. Two offline readers reproduced both inventories from its separately archived five-replica snapshot. This gives a concrete example of different total balances producing the same public price for a purchase.

## Why a return can pay one more invoice without raising the maximum

The installed size fee is 0.25 BTH times the larger of the input and output counts. A payment with change therefore has the same size fee with one or two inputs. On this ledger the second input also left each wallet in its original rounded origin-charge bucket. But each input requires its own 19 distinct decoys. At the common parent the ordinary age-window policy had 441 equally likely pairs of offsets per wallet. The production matcher and a separate count of eligible outputs agreed on every pair. Across both wallets and all five tested ages they agreed on 57,194 window pairs. [Wallet matcher regression](../../botho-wallet/src/commands/ct1_send/discovery/fee_study/matched_returns.rs) · [Rounded fee bounds](../../botho-wallet/tests/ct1_settlement/return_use.rs)

| At 200 blocks | 100 BTH wallet | 200 BTH wallet |
| --- | ---: | ---: |
| Draws with a ring for the principal | 441/441 | 441/441 |
| Draws with a ring for the return alone | 441/441 | 420/441 |
| Draws with disjoint rings for both | 346/441 | 320/441 |
| Expected increase in largest invoice leaving change | 0.075790 BTH | 0.070095 BTH |
| Increase in largest invoice including exact drains | 0 BTH | 0 BTH |

A 100 BTH receipt covers amounts through 99.087683139583 BTH with change. When two disjoint rings exist, adding the return raises that limit to 99.184282313345 BTH. A payment of exactly 99.337683139584 BTH still uses the principal alone, saves the second output fee, and drains that receipt. The 99.09 BTH purchase lies inside the gap between those two ways of spending. The return alone cannot cover the installed fee. At 100 blocks neither wallet had enough distinct decoys even for one input. The unmodified wallet replayed the certified history at height 17,364 for each recovered account. Both declined to quote a 25 BTH purchase after 543 funding-history requests, before any approval or submission. The 400-, 720- and 1,440-block rows assume the wallets hold their receipts unspent until those ages. Every possible member of those funding windows already existed by height 17,464. Subsequent blocks lie outside the windows. [Every age, tariff and capacity](generated/ct-return-inventory-capacity.csv)

## Recorded purchases and public fees

We took the first timed merchant purchase on each eligible 2023–25 U.S. Diary of Consumer Payment Choice respondent-day. Each invoice is converted to BTH using the purchase’s share of the respondent’s prior checking balance and the study’s 100 or 200 BTH scale. Both wallets face the same amounts and survey weights within each invoice panel. There are 862 purchase-days in 2023, 688 in 2024 and 678 in 2025. The wallet starts from its original receipts on each offer. The calculation checks every affordable combination with valid rings, with either no fee limit or a limit of 10% of the invoice. Coverage measures the survey-weighted fraction of these first offers that a wallet could fund. [Survey inputs and eligibility](../../scripts/research/ct-economics/checkout_sizes.py) · [Aggregate invoice weights](generated/ct-return-invoice-bins.json)

At 200 blocks and the installed fee, access to the return added zero payable diary invoices to either wallet under both limits. With a proposed 0.0025 BTH size unit and the lower Linux validator price, some small returns can fund a purchase alone. At zero cache misses, the 10% limit on the higher-balance 2025 invoice panel admitted an extra **2.09 percentage points** for the smaller wallet and **1.99 points** for the larger one through this route. The largest gains requiring both receipts were 1.60 points for the smaller wallet (2023) and 0.59 points for the larger one (2024), both on the higher-balance invoice panel at 100% misses. Proposed prices use the measured closed-input floor for single-input payments with change and the measured two-input floor for combined payments. The projection applies that two-input floor to exact two-input drains as well. No diary offer hit an exact drain at any price. [Coverage by route](generated/ct-return-invoice-coverage.csv) · [Validator measurements](ct-closed-issuance.md)

How distinct did those payments look? An observer saw only the public fee and input count on completed purchases. It learned each of these two wallets’ signal frequencies from 2023 and 2024, giving both training years equal weight, and guessed the paying wallet for 2025. Balanced accuracy averages the correct-guess rate of each wallet. The observer knew the two possible portfolios and the tariff. Both wallets faced the same invoice panel. We tested two spending policies over feasible routes. One preferred principal, then a combined payment, then the return. The other chose the lowest fee, breaking ties by input count and then principal. These hypothetical routing rules allow comparison under the proposed prices.

At the installed price, the fee and input count distinguished the two portfolios on **100%** of completed 2025 diary payments with either routing policy. At the proposed lower Linux prices, scores were **95.30–100%** across both panels, routing policies and fee limits. In the lowest-scoring case either wallet could pay some invoices with the identical small return. With access only to the principal, scores were 100% at every tested price. This measures distinguishability between two known balances concentrated in single principal receipts on one ledger. A population estimate requires independent wallets with varied balances, receipt sizes, ages and spending histories. The earlier half-liquid, mixed-inventory study answered a different question and observed up to 69.01% at the lower Linux price. [Held-out results and shared signals](generated/ct-return-invoice-privacy.csv) · [Mixed-inventory results](ct-return-participation.md)

A separate trial varied how 100 BTH and 1,000 BTH wallets split their funds. With three background payments per block and no fee ceiling, an observer distinguished the balances in an equal mixture of four inventory types with 73.44% balanced accuracy at the installed price. Reducing the public origin charge to a quarter left the observer at 73.44%. Removing it lowered accuracy to 55%. The smaller wallets then paid more BTH per common purchase than the larger wallets, so an equal credit could not give the two groups equal net burden while keeping both bills nonnegative. [Receipt denominations, public fee precision and economic incidence](ct-receipt-mix-privacy.md)

## What payout period covers both delivery and spending?

A separate calculation starts from the established mixed-inventory diary budgets and historical awards. In each period, a sponsor sends each wallet one return with change. Each wallet spends its entire return once by joining it to an already affordable purchase that would otherwise use one principal input with change. The sponsor pays the proposed one-input, two-output size floor for each delivery. For the recipient we subtract the principal-only size floor from the two-input size floor. We hold the rounded origin charge fixed when the recipient adds the return, as happened in the private rehearsal. Crossing an origin-charge boundary would change the result. For some proposed prices, the second route is cheaper than spending an older receipt alone. The difference enters the recipient’s bill with its sign. We hold purchases, coverage, full delivery and the gross award pool fixed throughout. The two receipts must also have compatible origins. A return issued in a new epoch cannot join a principal from a closed one under the candidate’s rules. This scenario excludes standalone return payments, setup costs and fee recycling. [Earlier delivery-only calculation](ct-return-spending.md) · [Household fee and coverage inputs](generated/ct-closed-issuance-incidence.json)

One award-redirection rate must work across three years, both matched invoice panels, five cache-miss rates and every tested historical award assignment. Both groups must receive a nonnegative benefit after spending costs and pay nonnegative net fees. Net fees per opening BTH for the smaller group must be at most those for the larger group. The following results use individually weighted factors, the lower Linux validator price and a 0.0025 BTH unit. “Active” and “closed” refer to the origin epoch of the principal that could already pay the invoice.

| Smaller principal | Larger principal | Minimum awards redirected at 30 days | Shortest period at 90% redirection | Shortest period at 100% |
| --- | --- | ---: | ---: | ---: |
| Active | Active | 89.05% | 25 days | 9 days |
| Active | Closed | 93.45% | 52 days | 19 days |
| Closed | Active | 84.53% | 8 days | 13 days |
| Closed | Closed | 86.21% | 9 days | 13 days |

The shortest period can increase at 100% redirection because the test also requires a nonnegative bill, and adding a return can save a recipient money under the proposed prices. No weekly setting passed under any combination of the two principal ages. For two closed principals at the price above, the lower-balance invoice panel in 2024 at zero misses required at least 91.14% redirection to equalize burdens. The lower-balance panel in 2025 at 100% misses required at most 87.44% to keep the smaller group’s net bill nonnegative. For two active principals, one panel would require more than the entire award pool. At 30 days, four of eight weighted-factor prices passed with two active or two closed principals. Only two passed with a smaller active and larger closed principal. All eight pooled-wealth prices failed for every age combination. At 90 days, four weighted prices and zero pooled prices passed for each age combination. These are group averages conditional on the two wallets having sufficient funds and usable rings at spending time. A mainnet fee decision still needs broader receipt inventories, behavior over successive payments, and independent review of the authenticated fee inputs and private delivery mechanism. [Feasible rate intervals](generated/ct-return-redemption-cost.csv) · [Minimum whole days](generated/ct-return-redemption-frequency.csv)

## Reproduce

From the repository root, run the following commands. Add `--diaries /path/to/archives` to the invoice coverage check to rebuild the retained survey-weight bins from the three pinned public ZIP files.

```sh
python3 scripts/research/ct-economics/test_matched_return_use.py
python3 scripts/research/ct-economics/matched_return_use.py --check
python3 scripts/research/ct-economics/return_invoice_privacy.py --check
python3 scripts/research/ct-economics/receipt_mix_privacy.py --check
python3 scripts/research/ct-economics/return_redemption_cost.py --check
cargo test --locked -p botho-wallet --features ct1-wallet --test ct1_settlement
cargo test --locked -p botho-wallet --features ct1-wallet --lib matched_returns::matched_return_invoice_on_every_observed_window_pair
```
