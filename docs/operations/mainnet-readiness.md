# Mainnet readiness: requirements and evidence

**Mainnet launch is blocked.** The full checklist review below is dated
2026-09-20. The December updates cover confidential wallet approvals and fee incidence. The November update covers the isolated endurance candidate, wallet payments and operator monitoring.
The September review compared baseline `65687275d394eec0265dc7f2a59566d47ca2bd87`
(2026-09-19) with merged source at
[`4ef0af75603ec6c6fb58ec06031a8c38823bccad`](https://github.com/botho-project/botho/tree/4ef0af75603ec6c6fb58ec06031a8c38823bccad)
and public issue/PR evidence. Open branches are identified separately below;
they are not part of that merged baseline. The September review relied on
existing operator and audit records. Issue closure and CI results
do not establish that a later launch candidate passes every gate.

This is the current launch checklist linked from [PLAN](../../PLAN.md) and
[the external audit scope](../security/external-audit-scope.md). Existing
acceptance criteria and ADRs govern the gates; this document neither ratifies
proposed decisions nor waives a requirement. **Incomplete** means required
work remains; **unproven** means the required execution/sign-off evidence is
missing here; **implemented** describes code, not production verification.

**Current work scope (2026-09-20): audit preparation, without commissioning
an external audit.** Complete implementation, independent internal review,
adversarial testing, wallet interoperability and launch/recovery rehearsals
before investing in an engagement. Resolve known substantive findings and
retain reproducible evidence against an exact release candidate. Firm
selection, engagement and spending are deferred; the external assessment
remains a later launch gate. Internal testing cannot guarantee that an
external reviewer will find no further defects.

## December 6 award delivery and spending

A five-validator rehearsal confirmed two rebates from one active-epoch 5 BTH grant, with one approval per payment after 48–51 seconds of fee review. The closed-epoch sponsor retained 3.905882 BTH in change and could not pay the second rebate at age 609 blocks. Neither recipient could pay a $1 invoice under a 10% fee limit at the installed price. At the modeled 0.500 BTH origin cap, keeping both rebates and net fees nondecreasing required up to 74.35% of gross fees with active funding and 95.20% with separate cached closed-epoch grants. About 80% was available. Allowing the rebate to fall at higher fees reduced active funding needs to 44.47% and passed all six 2025 incidence tests at 99% smaller-wallet use. The public checkout data still identified the checking-balance group with 73.25% balanced accuracy in the reference case. The fee decision remains open. [Recurring rebates, spending and treasury balances](../research/ct-recurring-rebates.md)

A matched replay of first purchases on 2,228 diary days found that weighting epoch factors by hidden input amounts improved checkout coverage over pooling wealth. With half the balance available in two origins and the same 2025 invoices in both groups, a 0.412316860416 BTH origin cap funded rebates and modeled delivery while preserving net fee parity only through 4.99% two-origin offers. A 0.500 BTH cap allowed up to 29.88%. At a 25% share, public first-payment data classified the checking-balance group with 73.05% and 73.25% balanced accuracy respectively. Those fixed-rebate limits change when only two-purchase days are included. Allowing a rebate per posted fee, with both rebates and net fees rising or staying level, fit the 0.500 BTH cap at a 25% mix in all six held-out cases. If smaller wallets could use only 99% of those rebates, no mix passed all six. The wallet population mix and the mixed-input fee rule remain open. [Matched mixed-input fees, privacy and funding](../research/ct-reported-mixed-inputs.md)

Using reported checking balances, a simulation capped the public origin charge at 0.412316860416 BTH and returned the lesser of the fee and 0.276 BTH per purchase. A single rebate ceiling fitted to the 2023–24 diaries met the net fee-rate target and the recorded award budget in all six 2025 holdouts before delivery costs. In the common-menu comparison with a 10% sender fee limit, linked public fees distinguished the groups with 77.77% balanced accuracy. The remaining budget could pay for one transfer every seven qualifying two-purchase days from an existing mature 5 BTH receipt with a cached lookup, leaving 0.00447 BTH per wallet. The larger sponsor input required 41 such days. Smaller wallets needed to realize 99.63% of their rebates if larger wallets used all of theirs. Across 999 whole-respondent resamples with the sender limit, the 0.412316860416 BTH cap preserved the net-rate ordering and funded one cached 5 BTH payout every seven qualifying days in 513 draws. The 0.50 BTH cap passed 991 draws and raised linked-fee classification accuracy to 90.96%. Private payout delivery, usable returns and acceptable balance disclosure remain open. [Price and rebate simulation](../research/ct-reported-balances.md)

On the private five-validator chain, a customer reviewed a 49.30 BTH payment for 45.01 seconds and approved once across one new certified block. A 0.096599173762 BTH receipt made the invoice payable alongside a 50 BTH reward, with no additional fee. Sending that small receipt initially cost its sponsor 0.706158430208 BTH. Readers on macOS and Linux recovered the rebate’s spent image, the native reward’s spent image and the same closing state. [Private payment evidence](testnet-stress-evidence/2026-12-06-ct-return-spending.json)

All 64 equally funded native rehearsal wallets spent every award with 1,440 blocks of follow-up. A separate simulation of weekly confidential payouts with sender change found that if 90% of network awards are redirected and 200 BTH wallets can use their entire return, the 100 BTH wallets must be able to use at least 99.63% of theirs to equalize net fees per opening BTH. This uses the lower Linux validator price, individually weighted fee factors and a 0.0025 BTH size unit. At that price, the public fee and origin tag identified the simulated balance group with up to 69.01% balanced accuracy. The mixed-input fee rule and private award delivery remain open. [Award spending, delivery costs and household incidence](../research/ct-return-spending.md)

On a separately keyed five-validator committee anchored at the private checkpoint, ordinary wallets holding 100 and 200 BTH each paid a 99.09 BTH invoice with one approval after 45.01 and 45.01 seconds of fee review. Only the smaller wallet spent its return. Across 2,228 recorded first purchases, giving either wallet this return added zero payable invoices at the installed fee. The public fee and input count distinguished these two concentrated portfolios on every completed 2025 holdout purchase. Under the separate mixed-inventory assumptions, none of 16 prices met the weekly household target after charging both payout delivery and recipient spending. The mixed-input fee decision remains open. [Matched payments, privacy and payout periods](../research/ct-matched-return-use.md)

At the matched ledger’s closing height, the larger wallet still owned 99.681965452930 BTH and could not quote another 25 BTH payment because nearly all of its balance was newly confirmed change. In a new private rehearsal, two ordinary wallets each paid 25 BTH twice using two pre-funded mature receipts. All four purchases took one approval after 60.47 to 61.74 seconds of review and five new certified blocks. Across 1,193 two-purchase diary days, the 100 BTH wallet paid more per opening BTH than the 200 BTH wallet in all 180 ten-second-block household comparisons. In an equal mixture of one- and two-receipt wallets at installed prices, two linked public fees classified the modeled balance with 96.33% balanced accuracy in the ten-second-block 2025 lower panel with ten early matching transfers and no fee ceiling. [Second checkout and the cost of funding a reserve](../research/ct-second-checkout.md)

## December 6 confidential payments from two origin epochs

A 49.35 BTH payment settled on the private five-validator chain after one
approval and 47.04 seconds of fee review. Three new blocks increased issuance in
the selected epoch while the customer reviewed the 0.603079215104 BTH fee.

Across 27,072 modeled wallet quotes, the funding order changed which household
group paid more for the same 25 BTH purchase. The smaller households paid more
as a fraction of their opening balance under either funding order. With equal independent odds for
each reward's origin, a 0.65 BTH ceiling funded 71.88% of smaller households
and 99.999905% of larger households. Acquisition frequency also changed what
the public source epoch revealed. Inferring household incidence requires evidence on how often households receive
coins from each source. Fee-policy selection and independent review remain open.
[Two-epoch study](../research/ct-epoch-inventories.md) · [Checkpoint and payment evidence](testnet-stress-evidence/2026-12-06-ct-epoch-inventories.json)

The same committee subsequently confirmed a 50 BTH invoice from a 1 BTH
older receipt and a 50 BTH newer reward. The two payments cost
0.853079215104 BTH and required two approvals. On those inputs, the modeled
one-payment fee with hidden amount weights and fixed equal output tags was
0.5 BTH. Proportional output tags in a separate controlled comparison
identified all four possible older input amounts even when the fee was
constant. The choice of output tags and one-approval settlement across
origins remain open. [Mixed-invoice study](../research/ct-mixed-invoice-access.md) · [Certified receipts](testnet-stress-evidence/2026-12-06-ct-mixed-invoice.json)

## December 6 merchant fees and spendability

On the same private chain, the merchant could not quote a 48 BTH supplier bill immediately after receiving the 50 BTH invoice or 100 blocks later. At age 220 the ordinary wallet produced a quote. A separate spend selected the newer 49.25 BTH receipt and paid the supplier 48 BTH after 30.01 seconds of fee review and one approval. The fee was 0.603079215104 BTH. For a separate 47 BTH bill, the wallet selected its own input and ring, kept the quoted fee through a new block during 39.33 seconds of review, and confirmed with one approval.

Across 5,580 modeled downstream outcomes, the output tags changed who could pay a supplier and which buyer paid a higher share of its balance. With a fixed 45 BTH background supplier bill passed through to the buyer, proportional tags cost the 51 BTH and 98.293842 BTH portfolios 5.98% and 4.22% respectively. Issuing background cost them 5.78% and 7.47%. Interpreting those rates for households still needs source and purchase frequencies, supplier acceptance and the distribution of lottery receipts. The mixed payment rule remains open. [Merchant study](../research/ct-merchant-incidence.md) · [Replay evidence](testnet-stress-evidence/2026-12-06-ct-merchant-incidence.json)

Replaying all five payment-fee draws found that 17 of 20 awards went to the supplier that had mined most of the eligible rewards. The merchant paid two fees and earned no award. For two funded buyers facing the same 45 BTH background supplier bill, none of six modeled alternatives both concealed which of those two baskets was used at checkout and charged the smaller balance an equal or lower expected net rate. When both 100 and 200 BTH households could use either basket, background checkout reached parity only if at least 89.02% of pairs assigned the larger receipt to the larger balance. At 90 of 100 pairs, an observer who knew those frequencies classified the wealth group correctly on 90% of checkouts. The mainnet fee rule remains open. [Settled fee returns and disclosure](../research/ct-settled-fee-returns.md)

Three U.S. payment diaries supplied 26,724 respondent-days to test unequal purchase frequency. At the 2025 central checking bands and an assumed 10% opportunity per recorded payment, the lower group paid 1.76 times the higher group's balance-relative net rate when source and balance were independent. Background checkout reached parity at 82.2% alignment when spending within each group was independent of the receipt held. Allowing selective spending, every pattern that reached parity exposed enough in the public fee for an informed observer to guess the Botho balance group at least 73.9% of the time, up from 53.2% before checkout. A separate family survey put the accuracy of a checking-band rule for above-median net worth at 57.0%, against a 52.2% constant guess. Botho acquisition histories, adoption and independent review remain outstanding. [Payment frequency and family wealth](../research/ct-payment-frequency.md)

A transaction-level replay priced 1,324 everyday purchases from the 2025 diary on two certified funding portfolios. With a 10% fee ceiling, the reference size charge gave single-receipt coverage of 11.8% and 15.7% in the lower and higher balance groups. A one-tenth size charge raised coverage to 78.6% and 76.8%. With either basket equally likely, the lower group then paid 1.61 times the gross checkout fee per balance and buyer-day. At fee-burden equality the fee and origin tags supported a correct balance-group guess on 73.7% of covered payments, compared with 52.6% from the mix of covered payments alone. These simulations leave the launch charge and mixed-input rule open. [Purchase sizes, fee budgets and receipt assignment](../research/ct-checkout-sizes.md)

The automatic 47 BTH supplier payment had seventeen mining rewards in its twenty-member ring. Using recorded timing for 22,411 test transfers and the first merchant purchase on 2,228 diary days, simulations found that applying the calibrated curve to each input before averaging factors improved 2025 checkout coverage by 7.21 and 4.24 percentage points in the lower and higher checking-balance groups. Both rules collected about 1.61 times as much in gross fees per BTH of opening balance from the lower group. Transaction-size charges accounted for most of that gap across all 288 scenario-years. Repricing the reference case at a zero size charge improved coverage, and left the lower group paying 1.49 times the higher group’s fees per BTH under the individual-factor rule. The effect of the two rules on the public balance-group classifier remained unresolved. Receipt origins and household portfolios were simulated. The confidential fee rule remains open. [Ring availability and fee breakdown](../research/ct-ring-checkout.md)

When both wallet sizes faced identical 2025 invoices, the smaller wallet paid 1.76–1.82 times the gross fees per unit of opening balance at the 0.025 BTH size charge with individually weighted factors. A classifier trained on the previous two years guessed the modeled wallet size from a covered payment 66–67% of the time, versus about 50% for a constant guess. Fee policy and wallet disclosure remain open. [Matched-invoice comparison](../research/ct-ring-checkout.md#giving-both-wallet-sizes-the-same-invoices)

Across the 72-hour native rehearsal, payment outputs and their subsequent awards received 3.14176 of 6.17346 BTH returned through the lottery. Routing 90% of payments confidentially from genesis left enough payment-family awards to close the smaller wallets’ fee-rate gap in only 3–10 of 36 matched-invoice cases, even when they received all those awards and neither group mined. The final 720 blocks alone supported parity in 26–36 cases on the same assumptions. Switching halfway through left pre-existing payment families receiving 80.0% of the remaining awards by value. A separate 30,000-block projection from the native closing inventory still paid 33.9–34.6% of the third 10,000-block window’s awards to earlier payment families after full conversion, all through awards on earlier awards. The households’ ownership of eligible outputs remains unmeasured. [Fee returns under confidential adoption](../research/ct-award-adoption.md)

The rehearsal controller attributed 1.13740 BTH in awards to ordinary receipts and 1.13682 BTH to ordinary sender change. Across 64 paired simulations, switching a single wallet to confidential sends raised its net fees in every case. With native opening grants the median cost was 0.02508 BTH over 72 hours, or 30.9% of its gross fees. The median reduction in that wallet’s ordinary outputs publicly linked to awards was 92.5. All wallets began with the same 0.8 BTH. These results identify a routing incentive while leaving wealth incidence and the mixed-input pricing rule open. [Wallet-level routing study](../research/ct-award-wallet-routing.md)

When the observed awards were paired with 100 and 200 BTH wallets facing identical 2025 invoices, neither pricing rule equalized their net fees per opening BTH at the reference charge with equal confidential adoption. With the rehearsal funder still paying setup fees, parity in the most favorable assignment allowed at most 12 of 32 smaller wallets to send confidentially, compared with at least 20 of 32 larger wallets. Without the external fee budget the four reference comparisons missed parity at every routing split. These allocations assume that household wealth labels can be assigned to the recorded awards. [Matched-invoice award allocation](../research/ct-award-wallet-routing.md#can-awards-close-the-fee-gap-for-smaller-wallets)

A replay of 329 certified blocks found that a closed-epoch issuance lookup took about 104 ms on Linux. Including it reversed the verification-cost ranking of two ordinary payments. In the 2025 matched lower-group invoices, a simulation charging buyers the higher full-validation price cut coverage for the 100 and 200 BTH wallets from 86.09% and 87.41% to 62.44% and 44.92%. A fee-and-tag observer then identified the sender’s modeled balance group on 73.45% of completions. Holding the two-input price fixed and removing the older-receipt premium restored coverage to 78.87% and 79.93%. Across both mixed-input rules and all 408 comparisons, the smaller wallet retained the higher net fee burden per opening BTH at equal confidential adoption. The economic design and the validator cost basis remain open. [Verification cost and checkout coverage](../research/ct-verification-cost.md)

The closed-epoch cache candidate reduced four-stage Linux validation of two ordinary payments from 595.1 and 567.4 ms to 283.6 and 149.8 ms. All seven archived payments retained their fees and funding digests. Two matched wallets covered 70.02% and 78.03% of 2025 lower-group invoices under the repeat-lookup price, compared with 62.44% and 44.92% under the always-scan price. The smaller wallet retained the higher net fee burden per starting BTH in all 480 comparisons at equal confidential adoption. [Validator replay and economic sensitivity](../research/ct-closed-issuance.md)

Reallocating the ordinary wallets’ existing awards failed to equalize net fees per opening BTH across 480 matched-invoice comparisons. Four of eight validator price settings with individually weighted fee factors could do so across both invoice groups, all three years and all five cache miss rates. They required redirecting about 85% of all network awards. Across these four settings, the lowest worst-case balanced accuracy for classifying the modeled balance group from a fee and origin tag was 69.01%. A linked batch return exposing purchase count alone reached 62.09% across 30 modeled attempts. Wallet eligibility, private delivery and the income left to existing award recipients remain open. [Fee-return budgets and privacy](../research/ct-fee-return-budget.md)

## December 6 wallet fee ceilings

In a five-validator rehearsal a customer sent 1 BTH after 34.1 seconds of fee
review and one approval. A 0.51 BTH maximum led the wallet to spend two small
receipts for a fee of 0.506442450944 BTH. The same customer paid
0.603079215104 BTH when it used one larger receipt for another 1 BTH
payment. A certified snapshot restored all five transfers, including the three
that funded the customer. Across 1,792 simulated attempts the revised wallet
found 757 quotes within the ceiling, up from 598. Smaller receipts affect
both the apparent wealth signal in a paid fee and the customer's ability to
pay while enough age-matched outputs accumulate. Selecting the confidential
fee rule and validating population incidence remain open.
[Wallet fee and ring study](../research/ct-wallet-fee-limits.md) · [Rehearsal evidence](testnet-stress-evidence/2026-12-06-ct-wallet-fee-ceiling.json)

## December 5 confidential payment rehearsal

The launch target for an ordinary confidential payment is one approval, with
time to read the fee. The standalone wallet candidate displays the recipient,
amount, fee, change and last permissible spend height. With a locally pinned
committee, it can sign again for the same inputs and terms on a certified
descendant. After submission it must verify exclusion from the signed block
before replacing the transaction. The candidate grants eight spend heights
from the quote and limits a send to eight attempts.

Each run below used five local validators, two proof-of-work producers and a
nonproducing wallet relay. Each of the thirty payments prompted once. The
short schedule tested one and sixteen inputs with 1, 3 and 10 seconds to read
the fee. The longer schedule tested one, three, eight and sixteen inputs with
15 or 30 seconds to read. An updated producer waits up to two seconds after a
parent change before proposing an empty block. Mining continues during that
interval, and a ready producer can propose a funded block as soon as it has
the payment.

| Run | Producers with the wait | Confirmed | Accepted submissions excluded | Median block interval |
| --- | ---: | ---: | ---: | ---: |
| Wallet candidate, short schedule | 0 of 2 | 3/6 | 25 of 28 | 4.21 s |
| Wallet candidate, short schedule | 1 of 2 | 5/6 | 16 of 21 | 4.02 s |
| Wallet candidate, short schedule | 2 of 2 | 6/6 | 7 of 13 | 5.56 s |
| Combined build, short schedule | 2 of 2 | 6/6 | 4 of 10 | 5.94 s |
| Combined build, longer schedule | 2 of 2 | 6/6 | 4 of 10 | 5.26 s |

In the mixed run the sixteen-input payment expired after ten seconds of
review and four accepted submissions. The producer using the immediate
schedule won all four blocks and each certified block excluded the payment.
Both producers used the updated schedule in the combined build at
`35b08c36`. Across its twelve cases every confirmed payment preserved the
recipient amount, fee and change. One eight-input payment confirmed at the
last height authorized by the customer.

Across all five runs, an independent reader opened all 84 submitted signed
transactions, including the two that returned a parent-change response.
Every wire preserved both output amounts, the fee and the selected input set.
The five closed-ledger copies per run agreed across 186 certified heights.
Separate decline, fee-cap, expiry and unpinned-wallet checks produced zero
submissions and zero new receipts. The retained packet is
`ct-wallet-single-approval-35b08c36-20261205`.
[Per-payment outcomes, timing and exact revisions](testnet-stress-evidence/2026-12-05-ct-wallet-approval.json)

These were loopback committees on one ARM64 Mac. The observed mixed-version
miss and the block intervals above the five-second target keep short-block
delivery open. Measure ordinary payments and actual approval prompts across
the intended network and wallet platforms on the reviewed candidate before
freeze. The separate protocol review evaluates multi-height proof validity.
[Short-block delivery](https://github.com/botho-project/botho/issues/2070) ·
[Validity decision](https://github.com/botho-project/botho/issues/2072) ·
[Release-candidate acceptance](https://github.com/botho-project/botho/issues/1310)

## November 23–26 endurance result

Five isolated validators ran protocol 10.0.0 from source `afca399a` for exactly
72 hours. Each validator recorded all 21,880 scheduled campaign payments and
360 rehearsal payments. The controller reconciled the final balances with zero
accounting difference and zero reserved inputs. All seven phase gates passed.
The ledger review matched 56,273 distinct inputs and 7,773 shared blocks.
[Campaign evidence and source record hashes](testnet-stress-evidence/2026-11-26-x2-endurance.json)

The final controller report classified workload delivery as `completed` and
coverage as `incomplete`. The fee floor masked the signed tiers on all 22,240
payments. The run supplied no same-opportunity trace of which transactions a
producer selected under contention, and it did not exercise dynamic fee
activation or quote recovery. These are outstanding release-candidate checks.
The November 19–21 entries below describe earlier rehearsals.
[Fee qualification criteria](https://github.com/botho-project/botho/issues/1731) ·
[Endurance criteria](https://github.com/botho-project/botho/issues/1576)

## Isolated endurance qualification, 2026-11-19

The November 19 six-host rehearsal reconciled all 360 payments with zero
accounting difference. Every payment met its five-second submission limit.
The generator missed the target rate in 29 of 340 rolling windows, earning
the plan's `accepted_generator_limited` grade. All five validators reached
block 767 at scheduled shutdown. Both backup disks passed SHA-256 checks
for all six host archives. AWS retired the six hosts and their disks at an
estimated total of $7.95. On November 20 UTC,
five local VMs reopened those ledgers. With n1 offline for 30 minutes,
the four survivors advanced 45 blocks. After restart, n1 caught up in
5.76 seconds. Part A's rejoin check on the cloud fleet remains open.
At 23:26 UTC on November 21, an inventory covering both qualification tag
schemes found four stopped fleets in `us-west-2` and zero running qualification
hosts. The two October fleets carry the legacy qualification tag. The formal
72-hour campaign also requires a reviewed harness on upstream `main`. The November 21 UTC check still found `c9212bac` there,
with protocol 6 in its x-series campaign template. The cloud rehearsal used the
protocol-10 harness at `4f850db5`. The local operator now checks the
selected harness and node protocol before requesting campaign hosts.
[X-series qualification criteria](https://github.com/botho-project/botho/issues/1576)

The 12-hour ramp on the October 31 and November 6 fleets delivered all
9,120 scheduled payments on each fleet. The controller observed all-five
confirmations inside the ramp for 9,105 and 9,107 payments, respectively.
Two archived validator ledgers per fleet matched all 18,240 transaction
hashes and inclusion heights across the runs. Both schedules offered
760 payments per hour. The October 30 fleet reconciled 6,993 of the
same 9,120 slots, skipped 2,090 and left 37 planned. Signed local report
`b186ebd3` and packet `testnet-ramp-measurement-20261121` retain the
hourly counts. In the original 810-per-hour W12 run, admission stopped at
campaign hour 38.71. During the eight complete ramp hours the controller
observed 6,284 confirmations (785.5 per hour), then 482 more before the
hold. Two archived validator ledgers matched the 6,766 reconciled payments.
Signed local commit `5421f396` and packet `w12-ramp-baseline-20261121`
record the interrupted baseline. The ramp report at `41ee8aa6` reproduced
the eight-hour rate from the W12 journal and the twelve-hour rates from
all three later fleets. A full 12-hour measurement at 810 offers per hour
and the formal protocol-10 campaign remain open.
[Ramp measurement issue](https://github.com/botho-project/botho/issues/1568)

On November 21, five validators on one Linux VM recorded all 540 payments
offered at two-second intervals over 18 minutes. The x86-64 node
and signer used `52c3483c`, with controller `098b920b`. All five ledgers
agreed at block 1,235. Independent checks matched 2,700 receipts and the
spend heights of all 879 inputs on every validator. The closing accounting
difference was zero. The 64 wallets started from a funded checkpoint.
That run measured payment fees and used funding from an earlier plan.

All 540 submissions met the four-second deadline at the proxy. The longest
measured delay from offer to arrival was 2.256 seconds. Sixteen of 510 rolling
windows missed the 59–61 second target. In each miss, the largest timing
difference between the two endpoint payments was time spent waiting
for a wallet scan. The full submission span was 1,076.993 seconds against
a 1,078-second target with a one-second tolerance. The controller graded
the rehearsal `accepted_generator_limited`. Packet
`testnet-two-second-rehearsal-20261121` retains this run and the separate
interrupted attempt, which had 248 payments in all five ledgers when it
stopped.

Later on November 21, the same release funded 64 fresh wallets and
reconciled 540 payments in run `q20261121-x2-fullpeak-a`. The controller
recorded the hash of its own funding file. All five closed ledgers matched
the 171 signed funding batches and 540 signed payments, and agreed at
block 922. All 64 closing balances matched. The funding and payment
accounting differences were zero.

Campaign staging accepted the two-second rehearsal’s payment fee bound of
0.0008 test BTH against a 0.001 cap and its 99th-percentile funding quote
of 0.020616775574 test BTH against a 0.1 cap. The plan replay covered
23,020 scheduled offers. On the local proxy all 540 submissions arrived
within four seconds. The slowest took 1.878 seconds. Wallet scan time
accounted for the largest endpoint difference in each of the 21 rolling
windows that missed the target, leaving the grade
`accepted_generator_limited`. At most 28 payments could have been pending
together and 13 appeared in the busiest block. Packet
`testnet-two-second-funding-handoff-20261121` retains the signed evidence.
The hosted 12-hour ramp and the formal 72-hour campaign remain open.

Across eight archived runs, the November 6 campaign had at most 26 of its
17,200 payments pending at once. Its busiest block contained 14 campaign
payments. The November 19 cloud rehearsal reached at most 27 pending, with
15 in one block. The earlier 810/hour W12 ramp reached an upper bound of
64, including 64 submissions without observed confirmations at the hold.
Two ledgers from November 6, all five from November 19, and 19 more archived
ledgers matched the journal inclusion counts for their respective runs.
The controller allows one outstanding payment per sender and at most 64
senders. The default proposer has 99 transfer places after reserving the
mint. These runs leave selection between competing fees untested. Signed
local commit `8b92f6dc` and packet `testnet-proposal-pressure-20261121`
retain the reports and independent SQL and ledger checks.
[Fee-priority qualification](https://github.com/botho-project/botho/issues/1731)

Local node commit `b82bcf21` records which transfers a validator
considered at the same slot and parent, their raw fees, and which it
selected when its proposal was full. A federated test checked all 100
eligible transfers against the 99 places in the resulting nomination.
The node library passed 1,779 tests on each of Linux x86-64 and macOS
ARM64 with 15 ignored. Both disks retain the source and logs in
`testnet-proposal-selection-trace-20261121`. A live observation of
competing eligible payments remains open.

The November 20 preflight found that GitHub permits only squash merges.
In a disposable checkout, applying the three draft PRs and the local UTC
change left 92 files different from the tested native release at
`52c3483c`. Applying the retained patch reproduced its exact Git tree.
The campaign source check rejected that local node even when a simulated
upstream commit contained identical files. The November 18 archive passed
for its original Linux node with 18,125 samples and rejected the new
executable.

On November 21 UTC the local memory-fleet operator booted the original node
(`c9212bac`), the recovery draft (`96c8ec17`) and the integrated release
(`52c3483c`) as isolated Linux x86-64 relays. All three reported protocol
10 and their expected revisions. A recovery binary carrying the November
label failed the revision check even with its own correct SHA-256. With a
simulated upstream merge, the operator froze the verified node in an
eight-hour memory plan, rejected a binary swap before allocation, and
pinned the original node for all five validators. The live upstream source
check still stopped on protocol 6. The probe is at signed local commit
`d9366d8e`, with receipts in `testnet-memory-node-preflight-20261121`.

On November 21 UTC, the pre-allocation check at signed local commit
`a12d2061` replayed both retained copies of the November 18 memory and
November 19 payment evidence. The original Linux node (`c9212bac`) and
signer matched both archives for the three-second plan. A harness-only
merge can reuse those measurements if the source and fleet checks pass.
With the original node, changing the signer or shortening the rehearsal
interval to two seconds preserved the memory
result and invalidated the fee comparison. The 22,240 payments in the
fee replay are planned events, including the 360 rehearsal slots. The
formal campaign and the live Part A rejoin are still open. The receipts
are in `testnet-campaign-evidence-20261121`.

The later November 21 rehearsal supplies both fee measurements for the
two-second plan on `52c3483c`. Using each backup independently, the
pre-allocation check and PR #2038 at `21bee084` reproduced the fee
decision for 23,020 planned offers. The draft harness staged a controller
and five observer packages locally from the original rehearsal plan,
controller report and funding file. The November 18 memory archive applies
to `c9212bac`. The pre-allocation check rejected it for `52c3483c` because
the selected node executable has a different SHA-256. That build still
requires its own hosted memory run and a live Part A validator rejoin.
Local commit `e0e34920` includes the original input hashes in the
pre-allocation fee receipt. Linux x86-64 and macOS ARM64 produced the
same receipt, retained in `testnet-campaign-preallocation-20261121`.

AWS authorized all eight dry-run requests for a dedicated six-host memory
cohort in Oregon. At November 20 list prices, its eight-hour host window
was estimated at $7.05 and the campaign's 82-hour host window at $72.25.
Those estimates exclude data transfer, tax and subsequent disk retention.
No fleet was created. The file-by-file comparison and regional rates
are in `mainnet-memory-launch-preflight-20261120`.

On November 20 UTC, five local validators running the same node revision
passed the 360-payment rehearsal with controller `38284292`. All 340
rolling windows met the 59–61 second target at the controller and at ingress.
The proxy measured spans of 59.048–60.942 seconds and received every
payment within 1.046 seconds of its offer. The previous local rehearsal
missed six windows. Each revision ran once on a single workstation.

The closing accounting difference was zero. ARM64 and x86-64 release
inspectors each matched all 1,800 receipts. After shutdown, an independent
reader found all 360 payments at the recorded heights and fees in each
validator ledger. All five agreed at block 1,205 and recorded the same
spend heights for all 527 inputs. Two disks retain the ledgers, signed
payments and timing evidence in `x2-phase-rehearsal-20261120`.

The local review branch `qualification/protocol10-campaign-review` at
`dc5f2f89` contains the rehearsed controller and a test-only CA fixture.
All 896 controller tests passed with Python 3.12 on macOS ARM64 and Ubuntu
24.04 x86-64, including the private-CA and OpenSSH checks. Both plan
validations and all four Rust fee tests passed on both platforms.

After a local squash merge, the operator verified 18,125 cloud memory
samples and staged five observers and one controller using the November 19
cloud fee records. The packaged controller reproduced the fee decision
for all 22,240 planned payments. Its twelve runtime files matched the
November 20 payment rehearsal byte for byte. The staging trial used
disposable local identities and a simulated provider. The source bundle
and results are in `x2-reviewed-harness-integration-20261120`.

The November 6 x2 fleet reconciled 17,200 campaign payments with zero
accounting difference and passed recovery steps D1 through D4. During D5
the producer stalled at height 5,727 after quorum loss. The controller held
with 4,680 planned payments still to offer. The subsequent node fix moved
the faucet balance scan off the event loop.
[Incident](https://github.com/botho-project/botho/issues/1984) ·
[Merged fix](https://github.com/botho-project/botho/pull/1986)

The November 6 heap report attributed decreases of 265.46 and 259.63 MiB
to n1 and n2 across scheduled process restarts. Five archived observer
logs contained 59,791 valid heap readings after the controller held. In
the 24 hours before the first scheduled stop, each validator kept one
process. Their resident anonymous memory slopes ranged from −0.016 to
+0.169 MiB/hour, with zero observed process swap. The final 24 hours
through the hold included three process lifetimes each on n1 and n2.
Local fix `10e98edf` reports each lifetime separately and accepts the
journal hold time as the cutoff. The PR #2038 integration at `b4de4e36`
and the main-based fix reproduced the same reports. The measurements
cover the protocol-9 executable at `8d085a3a`. Source bundles, sample
counts and the independent slope check are in `testnet-campaign-heap-20261121`.

The November 6 fleet reconciled all 240 payments scheduled across D4
and recovery, 120 in each window. Its five validators supplied 1,200
matching receipts. The n1 and n5 ledgers stored identical bytes for the 45 blocks
during the configured packet-loss window and 44 during recovery. The runner
acknowledged setup and restoration 1,800.382 seconds apart. Its archive
contains no packet drop count. On the October 31 fleet the runner also
acknowledged restoration, but the controller stopped before issuing a D4
verdict.

Signed local update `106978a0` records the kernel queue's packet and drop
counters during D4. An unprivileged Linux read counted 104 packets sent and
24 dropped in a loopback test. The receiving socket delivered 104 of 128 datagrams.
The historical replay and kernel measurement are in
`testnet-d4-queue-evidence-20261121`.

Signed local harness `caa9ac69` checks all scheduled recovery steps
against the campaign activation, controller report and operator journal.
Across five campaigns, nine steps had complete execution records and
seven also had passing controller verdicts. The October 31 fleet had
both for D1–D3 and the November 6 fleet for D1–D4. The other three
campaigns had prechecks only. The backup command now preserves the
operator journal, campaign plan and activation. Restoring the October 31
and November 6 inputs reproduced both reports after verification of
their six host archives per fleet. All 969 harness tests passed on macOS
ARM64 and Linux x86-64 under emulation. The results are in
`testnet-operator-recovery-receipts-20261121`.

On November 21 UTC, the operator log and two systemd journals confirmed
that both D5 validators restarted on schedule. They reported synced at
block 5,727 about ten seconds later. The next 99 fleet polls, starting
with their return, recorded height 5,727. Request 597362 then recorded
HTTP 502 from the producer on `fee_getRate`, triggering the controller
hold 24 minutes 55 seconds after both restore commands finished. The
producer returned HTTP 502 on 120 subsequent status reads. Each other
validator answered all 120. Local revision `03ed9987` includes the
validator, method and journal request ID in these diagnostics. The
records are in `testnet-rpc-hold-20261121`.

On November 21 the protocol-10 harness in draft PR #2038 passed a local D5
test when the validators reached block 103 solely by catching up to a
block one survivor had already reported. Signed local revision `ec82062e`
requires the closing common block to exceed the highest tip observed
through restoration. On replay the stalled November 20 fleet stayed at
770 and failed this check. The recovering fleet went from 769 to 814,
with the first new block on all five validators 26.626 seconds after both
restore commands completed. The replay matched the recorded heights and
block hashes against all ten archived validator ledgers. The source,
packaged controller checks and recordings are in `testnet-d5-height-20261121`.

A November 21 replay found that the previous controller passed D1 when one
of its 240 scheduled payments was missing from the journal. Local revision
`e72870bf` checks each intent, slot time, sender, recipient and principal
against the frozen plan. It kept D1 open until the original payment record
was restored and rejected five substitutions. The intact D1–D4 records
still passed with 880 payments and 4,400 validator receipts. Resuming a
copy of the archived journal at the campaign deadline left 4,680 payments
unfinished and the campaign incomplete. The packaged controller and both
replay platforms agreed. The records are in `testnet-campaign-schedule-20261121`.

Signed local commits `bd65d02a` and `1f01a7de` apply the checkpoint and
scheduled-payment checks directly to the published harness at `21bee084`.
The packaged controller reproduced the November 6 payment verdicts and
held on each of five incorrect checkpoint responses. In a local model of
GitHub's squash merges, the updated harness, recovery and networking
changes retained the Chrono advisory. Including the separate UTC
migration cleared the dependency check. Simulated staging rejected
the recovery executable against the November memory receipt before
contacting the provider. The results are in `testnet-harness-review-20261121`.

Local revision `181b48fb` measures which node-loop iterations longer than
one second overlap a block apply. The node exports a counter and logs one
overlapping height. The controller records a per-validator delta for each
recovery window when the samples support it. In an isolated calibration,
one slow iteration spanned two committed blocks and counted once. A slow
idle iteration and a slow iteration that skipped two known blocks each
counted zero overlaps. Both report runtimes agreed on the HTTP samples.
The November 6 archive had zero over-one-second iterations in its 20
available D1–D4 host deltas. D5 lacked a closing sample. The evidence
packet is `node-loop-apply-overlap-20261121`.

The preliminary debug-suite failure from that check recurred during
nomination setup after 44 completed polls. In a comparison run, one
polling round spent 10.080 seconds processing incoming messages. It spent
10.059 seconds waiting for the shared proof-of-work verifier and 0.021
seconds hashing.
The proposer reached agreement after 12.732 seconds. The old test had
a ten-second wall-clock deadline. Local test revision `70c7f139` gives
setup up to 500 polling rounds. Both scheduled-pause controls passed and
an empty fixture still failed at the bound. All 1,771 enabled library
tests passed in both the macOS debug and Linux x86-64 checked CI runs.
The separate Linux mint-window check also passed. The packet is
`consensus-nomination-setup-20261121`.

On November 20 the ordinary campaign monitor recorded agreement at
height 769 with a missing validator response and with unanimous replies
from height 768. It also accepted a wrong-height genesis reply and missed
changes to finalized hashes while the minimum height stayed fixed. Local
harness commit `f5cacc40` held all five cases in a replay against the
archived chain. It checks the requested block height, validators' reported
tip hashes and the hosts that actually supplied each checkpoint.

The corrected monitor replayed 400 observations of the November 20 D5 run,
including 99 with n1 and n2 stopped. The final common block was 813.
In separate read-only RPC trials, five Linux node processes reopened the
archived ledgers. The monitor verified block 816, then block 767 when one
node reopened an earlier copy, then block 816 when it returned. ARM64 and
emulated x86-64 produced the same results on one workstation. All 922
harness tests passed on macOS and Ubuntu. The staged controller also held
the five inconsistent cases. The records are in `x2-fleet-checkpoint-20261120`.

On November 20, the ARM64 node at `c11d6333` failed the D5 quorum
recovery check on six isolated local VMs. The runner stopped n1 and n2
for ten minutes. When they returned, all five validators reported four
SCP peers and agreed at block 770 in 297 consecutive samples. They
produced no block in the 30-minute recovery window. Booting copies of
the complete stopped disks in a separate check produced blocks 771 and
772 within 96 seconds of observer startup. All five validators retained
531 historical transactions and 614 spent inputs. This build failed the
automatic recovery launch gate. The run did not capture which minting
transactions the returning validators had in memory.

Signed controller revision `362503d3` rejects missing, malformed and
inconsistent block evidence that the previous controller accepted. All
899 harness tests passed on both macOS ARM64 and Ubuntu x86-64. A
separate local run on node `c9212bac` reconciled all 360 payments with
zero accounting difference. All 340 rolling pacing windows passed at
both the controller and the receiving proxy. The packet is
`testnet-quorum-restore-20261120`.

The November 20 follow-up tested a producer that re-announces its proposed
minting transaction while the slot remains undecided. Upstream-based fix
`96c8ec17` and integrated release `6e525fc1` contain the same change.
During a ten-minute outage the three remaining validators held block 769.
The producer re-announced the same mint 17 times during the outage and once
after the two services restarted. All five agreed on block 770, containing
that mint, 26.63 seconds after both restart commands. Each validator reached
block 814 by the 30-minute deadline. Both Linux packages independently
reopened all five shutdown ledgers and verified the same 48 block hashes
and coinbases from height 767 through 814.

The local observer exited with an error in its final historical receipt
query after recording those block comparisons. A paced read on complete
disk copies recovered all 531 prior transaction receipts and 614 spent
inputs for every original validator identity. The archived observer error
and the successful replay are retained separately. On ARM64 and x86-64,
the release archives matched independent rebuilds and all 70 consensus
service tests passed. The fix still needs upstream review and a formal
cloud recovery run. Evidence is in `testnet-pinned-mint-recovery-20261120`.

The signed local candidate `52c3483c` subsequently completed D5 using
the Linux x86-64 release binary on all five validators. During the
scheduled ten-minute stop of n1 and n2, the three survivors agreed on
block 769 in all 99 outage samples. After both restart commands, every
validator reached block 770 within 28.13 seconds. The producer announced
the mint transaction later included in that block 17 times during the
outage and once after the pair returned.

At the 30-minute recovery deadline all five agreed on block 813. The live
observer verified 531 historical funding and payment receipts and 614 spent
inputs on each validator and exited successfully. All five disks closed
at block 816. ARM64 and x86-64 independently reopened the five databases
and restored all 64 rehearsal wallets through block 813. Each balance
matched the controller's accounting, totaling 51.116 test BTH with zero
difference. Two disks retain the verified ledgers and receipts in
`mainnet-x86-d5-20261120`. The six guests shared one Apple Silicon
workstation, with the x86-64 nodes running under translation. The formal
cloud D5 check remains open.

Two local payment rehearsals on the integrated x86-64 node each reconciled
360 payments with zero accounting difference. Each matched 1,800 validator
receipts. Both missed the payment generator's pacing gate. The first run
met 336 of 340 rolling windows and the repeat met 319 of 340, measured at
both the controller and the receiving proxy. The repeat began after builds
and unit tests finished. The delays were already present at submission.
There were no admission deferrals. Consistent pacing on this candidate and
the formal 72-hour cloud qualification remain open.

Three further local rehearsals used the same node, signer and funded
checkpoint. The control met 330 of 340 pacing windows at ingress.
Controller `0dc062c4`, which skips unchanged SQLite metadata writes,
met all 340 on its first run and 318 on its repeat. Its submission
markers met 340 and 320 windows respectively. The repeat's slowest
payment arrived 7.766 seconds after its offer, including 7.513 seconds
before the controller requested its wallet scan. Each run reconciled
360 payments with zero accounting difference. Independent readers
found all 1,800 payment inclusions per run in the five shutdown ledgers.
Those three runs did not produce consecutive pacing passes.
The packet is `testnet-payment-dispatch-20261120`.

The first local run to sample the controller's main thread used the same
`0dc062c4` controller and integrated `6e525fc1` node. All 340 pacing
windows passed at submission and at ingress. Its slowest payment arrived
0.707 seconds after the offer. The longest delay before a scan request was
0.132 seconds. Two stack samples during that delay placed the controller
in a SQLite commit, waiting on block I/O. The preceding run's 7.513-second
delay remains unattributed. All five proxies had finished its preceding
checkpoint queries before that offer was due.

A second profiled run with controller `b2fbf7ec` also passed all 340
windows at submission and ingress. Its slowest payment arrived in 0.696
seconds. Admission wake times were recorded for every payment. The longest
pre-scan interval was 0.128 seconds, including 0.126 seconds after admission
began. Two stack samples again observed a journal commit waiting on block
I/O. Across both local runs all 720 payments reconciled with zero balance
difference. Independent readers matched 3,600 payment inclusions in the
ten closing ledgers.

The stress controller previously accepted a signed payment when a validator
reported that its inputs were spent at a different block height. It also
accepted a saved receipt with the transaction hash omitted. The local review
branch at `c4b90282` checks each validator's transaction hash, signed fee,
output count and total, and the inclusion height of every spent input.
Integrated candidate `21bee084` has the same receipt checks. Replaying the
November 19 AWS records on both branches matched all 1,800 receipts and
2,215 spend heights for the 360 payments. On the November 6 campaign
records, the review branch accepted all 878 genuine returning-validator
receipts. Altering a spend height or omitting a transaction hash kept the
receipt outstanding. The original reply cleared it after journal restart.
The integrated candidate separately rechecked all 5,570 input spend heights
in the two local runs' closing ledgers. All 850 review-branch tests and all
906 integrated-candidate tests passed on macOS ARM64 and Ubuntu x86-64.
Upstream review and the full
72-hour cloud campaign remain open. The packet is
`testnet-dispatch-stacks-20261120`.

On November 20 the campaign harness at `21bee084` and validator recovery
fix at `96c8ec17` entered upstream review. Both draft PRs target
`c9212bac`. Their changed paths are disjoint, and both local squash-merge
orders produced the same tree. Six isolated Linux guests installed the
staged campaign packages. The installation check verified 110 files and
12 inactive systemd units. The November 18 memory evidence applies to the
older node executable. The campaign preflight rejected the new recovery
binary against that evidence. [Campaign harness PR #2038](https://github.com/botho-project/botho/pull/2038)
and [validator recovery PR #2039](https://github.com/botho-project/botho/pull/2039).

The exact x86-64 recovery build held block 769 during a ten-minute
local quorum outage. All five validators agreed on block 770 within
26.75 seconds of both restart commands and on block 814 at the end of
the thirty-minute recovery window. The live observer finished and
verified 531 historical transaction receipts and 614 input spend heights
on each validator. Independent reads of the five shutdown ledgers
matched all 48 common blocks from height 767 through 814. Two Linux
release builds reproduced identical node, wallet and scanner executables.
The evidence packet is `testnet-upstream-candidate-20261120`.

A third draft PR updates Gossipsub and both Quinn UDP dependency lines.
All 36 network and transport tests passed on macOS ARM64 and Linux
x86-64. GitHub's dependency check confirms that the remaining error on
that branch is the unmaintained Chrono dependency. The final release
executable still needs memory qualification and the 72-hour cloud run.
[Networking dependency PR #2040](https://github.com/botho-project/botho/pull/2040)
and [its security check](https://github.com/botho-project/botho/actions/runs/44785206908/job/136458112247).

Draft PR #2041, based on the networking PR, replaces the workspace's
active Chrono dependency at signed commit `8cb925e6`. On November 21 the
operator repeated the checks against RustSec database `55e1c3df`. The
networking branch still reported the Chrono advisory and the migration
passed advisories, bans, licenses and sources. GitHub completed all 46 checks on the draft.
The dependency check and 33 others passed, and 12 were skipped.
[UTC migration PR #2041](https://github.com/botho-project/botho/pull/2041) ·
[Dependency check](https://github.com/botho-project/botho/actions/runs/44944819759/job/136969702740)

The November 20 dependency check at RustSec snapshot `f291af9b` returned
the same results. The new reader and Chrono matched on 17,579 timestamp inputs. Both bridge service versions
reopened each other's SQLite databases and produced identical signed
federation orders. The separately locked Solana host SDK still uses Chrono.
Its on-chain SBF program dependency graph is clear of it. The standalone
scanner's highest declared dependency minimum rises from Rust 1.87 to
1.88. The campaign harness, validator recovery fix and migration produced
the same clean source tree in all six local merge orders (`338a5954`).
On both macOS ARM64 and Linux x86-64, 2,563 tests passed across 15
library and binary targets, with 32 ignored. The node binaries embedded
the pinned build time, the scanner displayed the timestamp in a legacy
state file and an offline wallet exported the expected UTC backup label.
The evidence packet is `mainnet-utc-migration-20261120`.

Signed local candidate `ce1914c1` combines the campaign harness, validator
recovery fix, networking dependencies and UTC migration. Two builds on each
Linux architecture reproduced the node, wallet, exchange scanner and stress
signer byte for byte. Ubuntu 22.04 and 24.04 on ARM64 and x86-64 reopened
the November 19 archive at block 767 with the same hash.

The combined candidate reconciled 360 local testnet payments with zero
accounting difference. All five closing ledgers confirmed every payment and
all 569 spent inputs. At ingress, 301 of 340 rolling windows met the pacing
target and four payments arrived over five seconds late. The rehearsal grade
was `accepted_generator_limited`.

Five separate local validator VMs then reopened their respective ledgers at
block 1220. They agreed at block 1232 after all five upgraded, at 1234 after
the producer rolled back, and at 1236 after it upgraded again. The final
ledgers retained all 360 payments and matched all eight observed checkpoints.
The November 18 memory evidence applies to an older executable. A reviewed
upstream candidate, memory qualification for its exact binary and the formal
72-hour cloud campaign remain open. The evidence packet is
`testnet-combined-release-20261120`.

Signed local harness commit `fc26587d` makes each payment state change
and its audit event durable together. It also commits the submission
marker and last-write timestamp together before an ordinary or faucet
request. Process-kill checks passed on macOS ARM64 and Linux x86-64,
as did all 909 harness tests on each platform. On the restored November
6 campaign journal, both versions verified 87,800 saved receipts and
refused another submission marker for all 17,560 finalized payments.

Using the same combined node and signer binaries, a fresh local rehearsal
reconciled all 360 payments with zero accounting difference. All five
closing ledgers verified the 562 spent inputs. The receiving proxies saw
every payment within five seconds and 310 of 340 windows on target. The
grade remained `accepted_generator_limited`. The slowest payment arrived
in 4.945 seconds. During its 2.962-second interval from wallet scan request
to eligibility, 47 of 60 controller samples showed a validator resource
observation being written while the main thread waited on disk. The packet
is `testnet-atomic-payment-journal-20261120`.

On November 21, local controller `098b920b` committed the five validators'
resource samples together. Using the same node, signer and opening ledger
as the preceding run, it reconciled all 360 payments with zero accounting
difference. All 340 timing windows passed at both the controller and
validator ingress, up from 310. The slowest payment arrived in 0.846 seconds.
The five closing ledgers agreed at block 1,204. Each controller revision
ran once on one physical host. Two verified copies of the results are in
`testnet-resource-poll-20261121`.

Signed local candidate `52c3483c` combines the protocol-10 harness and
validator fixes with the native wallet, seed recovery and release packaging.
Five local validators upgraded individually from `ce1914c1`, rolled the
producer back and upgraded it again. All five closed at block 1,229 and
retained all 360 payments and 562 spent inputs. Two builds per target
reproduced the Linux and macOS archives on ARM64 and x86-64. Intel macOS
runtime acceptance and the Windows MSVC build remain open.

On November 21 UTC, signed local fix `31c616bd` moved the Apple Silicon
release job to `macos-15` after GitHub retired its previous runner.
Local workflow `51cbb878` verifies each prepared archive on its target
platform before publication. The node, wallet and exchange scanner from
`52c3483c` started on macOS ARM64 and Ubuntu 22.04 ARM64 and x86-64.
The three packaged nodes restored a November 18 testnet snapshot at
block 8. Each re-export contained the same eight unspent outputs, tip
and state commitment. Linux x86-64 ran under translation. The Intel
macOS and Windows jobs still need native execution. The records are in
`release-archive-runtime-20261121`. [Runner retirement](https://github.com/actions/runner-images/issues/13518)

An x86-64 wallet retry sent 0.020 test BTH with a displayed and signed fee
of 0.030 test BTH at block 1,217. The ARM64 package reopened the saved
ledger and verified the signed transfer, three spent inputs and both closing
balances. Neither wallet received a lottery payout on that transfer. The
first x86-64 trial's sender balance remains unexplained because its ledger
was discarded. The November 18 memory receipt does not cover this release
binary. The packet is `mainnet-native-release-integration-20261120`.

On November 21 UTC, the Linux x86-64 node and signer from `52c3483c`
ran together under Rosetta in one private Linux VM. Controller `098b920b`
reconciled all 360 payments with zero accounting difference. The five shutdown
ledgers agreed at block 1,236. Each held all 360 payments and recorded all
543 distinct spent inputs at their expected heights. Every request reached
its proxy within 1.841 seconds.
Both the controller and proxy logs placed 328 of 340 rolling windows within
the target of 60 seconds ±1 second. Wallet-scan wait time accounted for the
largest difference in each of the 12 misses. The grade was
`accepted_generator_limited`. The run restored funded wallets. Both verified
copies are in `testnet-x86-release-rehearsal-20261121`.

At 09:26 UTC on November 21, the same packaged Linux x86-64 node and signer
finished funding 64 fresh wallets on five isolated local validators. Draft
harness `21bee084` delivered 40 grants per wallet in 57 minutes 22 seconds.
All five ledgers contained the same 171 signed batches, 2,731 outputs and
171 spent inputs at their recorded heights. All five closed at block 682.
The 51.2 test BTH in principal and 2.390473035027 in fees reconciled to the
picocredit. The p99 batch quote was 0.020616775574 test BTH against the
0.1 cap. All 64 wallets passed the four-input selection check. The earlier
360-payment run used different wallets and a different plan. The hosted
Part A handoff and rejoin, exact-build memory qualification and formal
72-hour campaign remain open.

The funding harness accepted incomplete confirmation evidence in two tests.
Signed local fix `df57c37d` requires each validator to identify the grant
transaction and report its exact input spend heights. When run on copies
of the five closed ledgers, it upgraded all 171 existing batch records by
reading the validators. The signed transactions, submission markers and
controller handoff files retained their original digests. The November 19
AWS rehearsal passed the same receipt checks against both retained copies.
The new run and the local fix are in `testnet-release-prefund-20261121`.

At 11:23 UTC on November 21, the packaged x86-64 release `52c3483c`
completed a fresh funding and payment rehearsal on five validators in
one local Linux VM. Harness `be779049` funded 64 wallets with 51.2 test
BTH in 171 batches. The controller recorded the exact funding-file digest
and reconciled all 360 payments. Replaying the signed transactions from
the 2,560 grants reproduced all 64 closing balances, totaling 51.116 test
BTH after payment fees. All five ledgers agreed at block 947. The grade
was `accepted_generator_limited`. Of 340 rolling submission windows,
324 met the 59–61 second target. The total submission span was
1.18 seconds shorter than scheduled, outside the one-second tolerance.

The 72-hour campaign staging command accepted the measured payment fee
bound of 0.0008 test BTH against a 0.001 cap and the batch bound of
0.020616775574 test BTH against a 0.1 cap. This local packaging check
used fixture identities. The exact-build memory qualification, hosted
rehearsal and validator rejoin, and formal 72-hour run remain open.
The evidence is in `testnet-linked-release-rehearsal-20261121`.

The current draft harness (`21bee084`) and its proposed receipt checks
(`1f01a7de`) both staged that release's 360 payment samples and 171 funding
samples through the normal campaign command. Each produced one inactive
controller package and five observer packages. All packaged modules matched
their selected Git revisions. Both refused those fee records for the
template's older node and signer before writing an archive. All 918 tests
passed on the proposed harness. Against the November 21 RustSec database
at `55e1c3df`, the harness, networking patch and UTC migration reported
three, one and zero dependency errors, respectively. Two disks retain
the signed receipt in `testnet-campaign-review-fees-20261121`.

The combined harness at `1126798a` accepted completed funding state after
a submission marker went missing, came from another batch, contained truncated JSON or
carried a boolean timestamp. Signed local fix `389f4892` checks each marker
before accepting the saved batch. On the November 21 rehearsal it rejected
all four changes and accepted the original 171 batches. It also reopened
the November 19 AWS backup and kept all 171 legacy batches queued for
validator receipt checks. On combined harness `60732f9d`, the November 6
replay verified 880 scheduled payments across the first four fault windows.
The fifth window's chain-progress check rejected the recording stalled at
block 770 and accepted the recording that advanced from 769 to 814.
All 929 harness cases passed on macOS ARM64 and on translated Linux
x86-64, including a separate Linux run of the skipped OpenSSH case with
its runtime directory present. Two disks retain the signed results in
`testnet-campaign-funding-recovery-20261121`.

The payment-rehearsal journal changes and five-validator recovery checks
now run together on local harness `c526a004`. Before the fix, the
post-rejoin check could clear a payment whose saved receipts omitted
a validator, included an unknown host or disagreed with the journal's
inclusion height. The fix requires receipts from all five validators at
the recorded height. All 878 post-rejoin payment records in the November
6 campaign journal met those conditions.

In two private Linux peer networks, the fifth release node started from
block 330 and downloaded the following 617 heights from its four peers.
All five reported block 947 and four connected peers after 30.2 seconds
on ARM64 and 40.3 seconds on translated x86-64. Minting was disabled.
The final harness held all three incomplete or inconsistent records and
verified the restored payment. Each architecture matched 2,655 transaction
receipts and 3,070 input spend heights across the five nodes. The hosted
rejoin check and 72-hour campaign remain open. All 935 harness tests
passed on macOS and Linux x86-64. Two disks retain the signed evidence in
`testnet-release-peer-rejoin-20261121`.

An independent replay of blocks 1,068–1,236 from the earlier x86-64
payment rehearsal found 8,450 test BTH in block rewards. Of the 0.084
test BTH in signed fees, 0.0168 was burned and 0.0672 went to 420 lottery
payouts. The lottery pool opened and closed at zero. Using the 543 real
inputs recorded by the test signer, the increase in unspent output value
matched net issuance to the picocredit. The Linux ARM64 and x86-64
release nodes reported the same opening and closing supply.

The same release returned a successful zero pool on a copy of the closing
ledger with an incomplete pool record. Local fix `b1154650` reads the
public chain and supply fields in one LMDB transaction. Both RPCs returned
an internal error for that copy and preserved the original results at
genesis and on both intact checkpoints. The signed evidence is in
`testnet-rehearsal-supply-20261121`.

At 05:33 UTC on November 21, the hosted campaign preflight found the
protocol-10 harness at draft PR #2038. On upstream main, the x-series
plan still specified protocol 6.0.0 while the node advertised 10.0.0.
The memory check accepted the November 18 qualified executable and
rejected both the PR #2039 executable and the x86-64 rehearsal executable
at `52c3483c`. Each has a different SHA-256 from the qualified build.

On the same genesis, opening and closing ledgers, the seed status page
displayed dashes for mined and circulating supply. It labeled the release
node’s zero-peer isolation as “Syncing 0.0%.” Signed local fix `56528850`
displayed both balances at all three heights and identified isolation.
At block 1,236 its exact values were 61,800 and 61,799.489430885377 test
BTH. Chrome recovered the chain display on the first successful refresh
after a ledger-read error. The preflight and browser results are in
`seed-status-supply-20261121`.

A second x86-64 signer rehearsal used the same validator executable,
controller, funded checkpoint and schedule. Signed local wallet fix
`76037cc9` reuses the empty-passphrase BIP-39 seed for classical account
derivation. On Linux ARM64 and x86-64 the old and revised signers recovered
the same 3,519 owned outputs and all 64 balances on the preceding ledger.

All 360 new payments settled with zero accounting difference. The five
shutdown ledgers agreed at block 1,225 and confirmed every payment and all
557 spent inputs. The slowest payment reached its proxy in 1.816 seconds.
Both rehearsals met 328 of 340 rolling timing windows at the controller
and the proxies. The revised signer was faster on 59 of 62 recorded wallet
scan ranges in a separate four-worker replay. The median fell from 1.180
to 1.173 seconds. The live grade remains `accepted_generator_limited`.
Both signed evidence copies are in `testnet-release-wallet-scan-20261121`.

Replaying the November 19 AWS journal with its five fixed endpoint limits
preserved all 10,564 request records and reduced SQLite write-ahead log
frames from 56,238 to 35,120. A replay of 10,074 local requests reduced
frames from 53,805 to 33,667. Both controllers recovered an outstanding
submission reservation and enforced a reduced endpoint limit after abrupt
process exits. All 900 candidate harness tests passed on both macOS ARM64
and Ubuntu x86-64.

A November 20 replay found every one of those 17,200 payments, with the
signed fee at its recorded inclusion height, in each of the five shutdown
ledgers. During D1 through D4, 878 payments reconciled before the controller
finished checking a returning validator. The campaign-wide 95th percentile
from submission to recipient reconciliation was 66.8 seconds. Including the
last required validator check raised it to 203.4 seconds. The controller
finished those checks within 102 seconds of the respective scheduled recovery
window ends. These are observation times. The November 6 cloud journal
has no passing D5 verdict.
The journals, five-ledger comparison and source bundle are identified in
`x2-campaign-phase-cost-20261120`.

Local controller change `83a350cc` tracks payment records whose validator
receipts may still need checking. On the November 6 journal, an empty poll
previously examined all 17,560 payments. Median time on a one-CPU Linux ARM64
test fell from 83.72 ms to 0.005 ms. With all 162 D2 receipts outstanding, it
fell from 84.81 ms to 1.13 ms. The initial upgrade of the large journal took
90 ms. On the smaller November 19 journal, the first poll after updating 256
payments took 2.10 ms with the change and 1.55 ms previously.

Five local validators served the archived November 6 ledgers at block 5,727
with minting disabled. Separate copies of the controller journal reconstructed
the 878 D1–D4 receipt checks. The original and revised controllers each
verified 97 payments, exited, then reopened their journals and verified the
remaining 781. The named validators returned the recorded receipts and spend
heights for all 1,732 inputs. Upgrading or rolling back the harness at that
same interruption reproduced all 878 checks. The local bundle is at
`5622d66d`. This measures controller lookup and recovery from
its persisted state. Fresh-offer cadence and live validator rejoin still need
the scheduled campaign. The packet is `x2-journal-admission-20261120`.

The November 6 journal also records five phase changes before D5. At the
start of the degradation phase, 16,318 earlier campaign payments had
reconciled and two were awaiting confirmation. The original controller
loaded the settled receipt records on every drain check. Local harness
`38284292` checks unfinished states directly and indexes due offers. On
one Linux ARM64 CPU, median controller time for the archived drain check
fell from 99.4 to 0.4 milliseconds. Temporary Python allocations fell from
77.8 MiB to 27 KiB. Replays at the five scheduled boundaries and their five
recorded release times agreed with the original controller on both platforms.
These timings cover the journal and phase decision. The historical full-chain
scan, wallet restore and accounting durations are separate.

Four boundaries had payments in flight. Five restored validators supplied
90 matching receipts for all 18 of those payments and confirmed the spend
heights of their 30 inputs. Restarting the controller on each side of a
local upgrade and rollback preserved the drain and recorded exactly one
release per boundary once the payments settled. The packet is
`x2-admission-cost-20261120`. A fresh run must measure cloud cadence and
qualify the full 72-hour campaign.

On November 20, two local five-validator fleets restarted from copies of the
November 6 shutdown ledgers at block 5,727. Both ran the merged protocol-9
fix `b56147e8` with the original peer identities, quorum and producer.
Each spent change from a November 6 campaign payment. All five validators
confirmed the new transfer and its fee, then reopened their databases and
agreed on the next block. The ARM64 run reached 5,731 and the emulated
x86-64 run reached 5,732. Both wallet balances reconciled exactly.
An independent ledger reader found all 17,560 historical payments and
verified the new input spend and both new outputs in each of the ten
restored databases. The runs shared one physical workstation. Evidence is
in `x2-held-ledger-recovery-20261120`. The cloud D5 check remains open.

On November 11, the protocol-10 rehearsal fleet funded 64 wallets with 40 grants each. The archived controller report reconciled all 2,560 grants across 171 batches with zero accounting difference. Funding completed at 04:00 UTC, ahead of the 06:27 UTC deadline. The operator laptop had restarted before staging, and the rehearsal window expired. A detached fleet controller ran the November 18 memory qualification.
[Fleet orchestration issue](https://github.com/botho-project/botho/issues/2034)

The settled node quotes recovered from those 171 confirmed funding batches
have a nearest-rank p99 of 34,008,380,170 picocredits against a
100,000,000,000 batch cap. The November 11 archive ends before ordinary
payments. The earlier November 6 rehearsal reconciled 360 payments on a
different build and did not record the protocol-10 settling quotes.

On November 18, the same Linux node and signer confirmed nine normal
payments on a single local test validator. The test exercised one, two and
four inputs at each fee tier, and the recipient recovered all nine transfers.
The settling quote was 100,000,000 picocredits throughout. Actual fees ran
from 100,000,000 to 400,000,000, within the 1,000,000,000 payment cap.

On November 19 UTC, five local validators running the same Linux candidate
formed a 4-of-5 quorum with n3 minting. Each validator accepted one ordinary
payment. All five reported the same inclusion block and fee for each payment
at heights 373 through 377. The recipient recovered 5,000,000,000 picocredits
across the five transfers. The payer's balance, recipient's balance and
1,000,000,000 picocredits in fees reconciled exactly. The run used one host,
loopback connections and two-second test slots. The operator archive
`x2-payment-propagation-20261119` contains the wallet results and the 30
validator records for funding and payment confirmations.

In a separate local run on November 19, the prefunder submitted 17 funding
batches. Sixteen confirmed on all five validators. At height 332 the
producer dropped one previously accepted batch because its signed fee of
1,031,531,265 picocredits fell below the updated floor of 19,999,862,131.
Its input remained unspent on all five validators. A separate rate-limit
deferral left a signed draft without a batch record and stopped funding.
The original submissions, replies and producer log are retained in the
`q20261119-x2-local-prefund` operator archive. Local harness `c85925f7`
waits for the previous batch to confirm before pricing the next and retains
drafts whose fee quotes are deferred. The rehearsal installer now reads
its funding software from the recorded Git commit. With the operator on
the older checkout, all 28 packaged Python modules matched `4f850db5`.
The Linux service account validated the 2,560-grant manifest and passed
the three funding regression tests against that package. The funded
rehearsal on the release candidate remains open.

At 04:33 UTC on November 19, the corrected prefunder completed all 2,560
grants on five validators sharing one isolated host. Each of 64 fresh
wallets held 0.8 test BTH and passed the readiness check. The signer
decoded 171 transactions, all 855 validator receipts matched, and
51.2 test BTH in principal plus 2,390,474,572,051 picocredits in fees
reconciled with zero difference. The staged controller accepted those
funding records in its opening-balance check. Both evidence disks retain
the signed transactions and receipts under `q20261119-x2-local-prefund-b`.
At its fixed 08:59 UTC setup time, that prefunder published the controller
launch file 0.191 seconds after the scheduled start. A read 12 seconds
before the start found the file absent. The published file contained all
64 opening balances and matched the previously verified funding health,
manifest, balances and plan hashes. This drill ended with the handoff.

At 05:47 UTC on November 19, a separate five-validator Linux VM finished
funding the 64 wallets for the 360-payment service rehearsal. The signer
decoded all 171 funding transactions. Each had one submission and five
matching validator receipts. The 2,560 grants totaled 51.2 test BTH, and
fees of 2,468,845,572,737 picocredits reconciled with zero difference.
Funding finished 55 minutes before the 06:43 UTC setup window, and the
installed handoff accepted the records. At 06:43 UTC the controller opened
its journal with all 64 balances. The five observers wrote their first
valid samples 2.16 to 2.25 seconds after the scheduled start. Each first
SSH export arrived before a sample was available. All five succeeded on
retry, and their records matched the controller journal. At 06:50:59 UTC
the first ordinary payment reconciled at height 1,068. The Linux signer
decoded its 1,000,000,000-picocredit payment, and all five receipts matched
the 100,000,000-picocredit fee and the signed outputs. The funding
receipts and startup checks are in
`q20261119-x2-payment-guest/guest-output/services-d`.

At 07:14 UTC that VM completed all 360 ordinary payments across the five
submission endpoints. An offline replay matched the signed bytes to all
1,800 validator receipts. The wallets transferred 1.68 test BTH, paid
0.084 in fees and reconciled with zero difference. All 1,905 resource
samples recorded zero swap and zero validator restarts. The controller
classified the result as `accepted_generator_limited`. Submissions averaged
20.01 per minute, but 21 offers exceeded the five-second submission limit
and 80 of 340 rolling windows exceeded the allowed timing deviation.
The longest submission lag was 6.43 seconds. Both evidence disks retain
the signed payments, journal and independent replay.

The controller marked 15 of the 21 late offers eligible more than five
seconds after their scheduled submission time. Across all 21, the
median wait from scheduled offer to eligibility was 5.12 seconds, followed
by a median 0.15 seconds to prepare the signed payment. All 360 submission
RPCs succeeded. The journal records eligibility after the wallet scan and
input selection. It cannot distinguish time spent in those operations from
time waiting for the controller to start them. On the November 6 fleet,
all 360 submissions met the five-second limit and 19 of 340 rolling windows
missed cadence. The two rehearsals used different builds and host layouts.
Both timing replays are in `x2-rehearsal-postflight-20261119/postflight.json`.

For 60 of the 360 November 19 payments, the signed preparation recorded a
higher scan height than the preceding payment. All 21 late submissions
were in that group. Its median submission lag was 4.69 seconds, compared
with 1.00 second for the 299 payments at the preceding height. The first
payment had no predecessor. In each of the 21 cases, the node had already
accepted the preceding payment before the next scheduled offer. Late
submissions reached all five ingress nodes. In the November 6 journal,
all 39 offers at a higher scan height met their deadline. Timing the scan
and input selection separately requires additional measurements.
Both comparisons are in
`x2-rehearsal-timing-20261119/historical-comparison.json`.

Local harness commit `e8f5333c` records when a rehearsal payment requests
its wallet scan, how long it waits for the scan, and how long input
selection takes. A private check on the original Linux release binaries
confirmed three ordinary payments on all five validators. The payment
that first saw block 1,084 waited 1.380 seconds for its scan. The two
payments at an unchanged scan height waited 0.008 and 0.027 seconds.
Each input selection took about 0.008 seconds. This check used one host
and two-second test slots. The three readings and 15 validator receipts
are in `x2-rehearsal-timing-20261119/local-payments.json`.

At 08:55 UTC on November 19, the instrumented controller finished a second
360-payment rehearsal on one isolated VM. It used the original release
binaries, 64 funded wallets and three-second offer schedule. The offline
signer matched every payment to all five validator receipts. The wallets
transferred 1.68 test BTH and paid 0.084 in fees. All 1,935 observer samples
recorded zero swap and zero validator restarts.

The controller graded the run `accepted_generator_limited`. It averaged
20.06 submissions per minute. Of 360 submissions, 33 arrived more than five
seconds after their offer and 71 of 340 rolling windows missed cadence.
All 33 late payments were among the 61 that saw a higher wallet scan height
than their predecessor. Waiting for the scan was the longest measured step
in each late payment, with a median of 4.52 seconds. Median input selection
took 0.006 seconds. The deadline passed during the scan wait 22 times,
during signed preparation eight times and between preparation and submission
three times. The scan measurement includes time waiting for a shared scan.
The terminal journal, signed receipts and independent replay are in
`x2-timed-service-rehearsal-20261119`.

A fresh ARM64 relay reopened the timed rehearsal's stopped ledger at height
1,265 and recovered all 64 closing balances from the original test wallets.
They totaled 51.15570 test BTH after 0.03970 in lottery awards. The cold
ledger matched all 559 spent inputs to their recorded heights and reproduced
the 1,800 new payment receipts and 855 historical funding receipts.

For the 33 late submissions, the median time that overlapped recorded
output-history or spent-key-image RPCs was 0.013 seconds. In 32 cases the
journal captured both the output-history response and the next spent-image
request within the scan wait. The median gap between them was 4.518 seconds.
The controller checks wallet ownership in this interval. The gap also
includes local scheduling and any wait for the controller's RPC quota.
The request-by-request replay is in
`x2-wallet-scan-cost-20261119/rpc-overlap.json`.

The standalone wallet now has a local candidate that reuses its unlocked
ML-KEM receiving key during ownership checks. On both Linux architectures,
its final executable recovered the same 3,528 outputs and spend images
across all 64 wallets. The ARM64 CLI also reopened all 64 encrypted wallets
created by the preceding version. When it moved from the height-1,209
ledger to the divergent height-1,265 ledger, it rebuilt the checkpoints
and displayed all 64 independently verified balances. Sixty-two balances
differed between the two histories. A subsequent reopen needed zero
output-history pages for every wallet.

Across all 61 block ranges where the earlier rehearsal's scan height
advanced, the candidate checked the 64 wallets faster on every range.
Median offline scan time fell from 4.59 to 4.43 seconds on emulated
x86-64 and from 1.60 to 1.53 seconds on native ARM64. For the 33 ranges
associated with late submissions, the x86-64 median remained 4.47 seconds
before controller scheduling, signing and submission. These measurements
used one CPU per architecture on the same host. The local branch head is
`0ce3eab5`. Both evidence disks retain the signed-journal comparison,
CLI checks and release binary hashes under `x2-wallet-scan-cost-20261119`.

At 10:05 UTC on November 19, the five-validator local VM completed the
same 360-payment schedule with candidate signer `0ce3eab5`. The node,
controller, funded ledger and scheduled offers matched the preceding timed
rehearsal. Both the original release signer and candidate signer decoded
all 360 payments and matched all 1,800 validator receipts. The wallets
transferred 1.68 test BTH and paid 0.084 in fees with zero accounting
difference. All 1,935 validator samples showed zero swap and zero restarts.

The candidate averaged 20.03 submissions per minute. Twenty-one payments
missed the five-second submission deadline, down from 33. The worst lag
rose from 6.30 to 10.45 seconds, and 83 of 340 rolling windows missed
cadence, up from 71. Both runs received `accepted_generator_limited`.
All 21 late offers had met their deadlines in the preceding run. These
single-host results leave multi-host delivery timing open. The paired
journal comparison is in `x2-candidate-service-rehearsal-20261119`.

The original ARM64 release reopened the candidate rehearsal's ledger at
height 1,263 and matched the five closing tips at height 1,261. All 64
recovered balances matched the controller, totaling 51.15644 test BTH
after 0.04044 in lottery awards. The ledger confirmed the 558 spent
inputs and reproduced all 1,800 payment receipts and 855 funding receipts.

The Linux ARM64 standalone wallet at `0ce3eab5` failed its address
round trip. With a fresh, empty wallet, `init --recover` and `address`
printed the same shortened receiving address. The CLI's `send` command rejected
that address and the full testnet v2 address for the same keys before
contacting a node. The rehearsal uses the separate offline signer.
The offline check is in
`x2-candidate-service-rehearsal-20261119/wallet-address-check.json`.

The local release-based wallet at `d8f2a068` and rehearsal candidate at
`95ea9b48` now use the same v2 address codec as the node. Both Linux
x86-64 executables printed and exported the independently derived public
keys under each network prefix. Each refused a recipient on the other
network. Linux ARM64 passed 382 wallet tests on the release-based branch and
388 on the rehearsal branch, including their loopback payment tests.
The release-based branch includes wallet spend-state recovery for the
qualified node. Testnet imports use `init --recover --testnet`.

Each ARM64 CLI sent 0.02 test BTH to a fresh wallet on its own local copy
of the funded ledger. Both transfers confirmed at height 1,068 with a fee
of 0.0001 test BTH. A fresh import recovered each recipient's full balance.
On each run, cancelling the signed preview submitted zero transactions.
Both executables refused a node reporting the wrong network. The ledger
receipts and binary hashes are in `x2-wallet-receive-address-20261119`.

On each chain the restored recipient spent 0.005 test BTH at height 1,309.
The second recipient received the full amount. Another restore of the first
recipient showed 0.0149 in change after the 0.0001 fee. A separate node
reopened each saved ledger with minting disabled and zero peers. It matched
both inclusion blocks, both fees, the spent input and the unspent change.

Local wallet candidate `e5462b8c` derives the classical and post-quantum
keys from one BIP39 seed each time it opens a wallet. The qualified node
and the rebuilt candidate each ran `botho address` and `botho balance`
for all 64 rehearsal accounts on the saved ledger at height 1,263. Every
address, balance and unspent output count matched an independent restore.
The accounts held 51.15644 test BTH in 2,976 unspent outputs, including
134 lottery payouts. The final two blocks added no funds to those accounts.
The per-wallet results are in
`x2-wallet-seed-derivation-20261119/results/node-wallet.json`.

Both Linux architectures also recovered the 12-word browser wallet's
two confirmed outputs and its 0.7499 test BTH balance. On ARM64 the
candidate passed 388 standalone wallet tests, 24 core tests and 30
node-wallet tests. Two longer node-wallet tests passed when run explicitly,
including the spend of a lottery payout after its 720-block maturity.

On the 63 block ranges that advanced the rehearsal wallet scan, the
median time for all 64 wallets fell from 1.469 to 1.448 seconds on native
ARM64 and from 4.368 to 4.329 seconds on emulated x86-64. The x86-64
95th percentile fell from 5.500 to 5.372 seconds. Ten scans exceeded five
seconds with each x86-64 build. The offline replay measured wallet scans
across 107 blocks. The multi-host rehearsal still has to measure payment
submission deadlines.

Two isolated relays reopened n1's saved ledger at height 1,209. Both found
the five validators' recorded closing hash at height 1,207. The ARM64 relay
read a copy of the guest disk. The x86-64 relay restored the compressed
ledger from the second evidence disk. Using the original protected test
phrases, both signers recovered 3,472 outputs across the 64 wallets.
The ledger matched all 526 spent inputs to their inclusion heights and
all 2,655 funding and payment receipts to 267 blocks. Fresh scans found
192 wallet-owned lottery awards, of which 84 had been spent. All 64 closing
balances matched the controller, totaling 51.15042 test BTH. The two
replays are in `x2-postpayment-recovery-20261119`.

On November 19, a second host rebuilt the two Linux x86-64 executables from
the original `c9212bac` Git bundle. The build used the pinned Rust compiler,
an empty Cargo target directory and cached dependencies with networking
disabled. The node and stress signer both matched the binaries from the
five-validator memory test byte for byte. Both evidence disks retain the
source bundle, build log and comparisons in `x2-independent-build-20261119`.

The seed backup tool at `985c92ff` copied the funded ledger from n1 while
n3 continued minting. The backup script at `f029e751` uploaded the archive
to a local S3 emulator and verified the downloaded copy. A fresh, non-minting
node running the qualified binary
reopened it at height 855. All five validators agreed on that block hash.
The restored node returned all 171 funding transactions in their original
blocks. Their fees and outputs matched the signed bytes and all 855 archived
validator receipts, covering the 2,560 grants and 51.2 test BTH in principal.
Each of the 64 original wallets scanned all 856 restored blocks and recovered
its 40 grants. The restored ledger reported every grant unspent. A cold
replay using only the secondary evidence disk reproduced the same transaction
receipts and block hashes. Both disks retain the archive, wallet checks and
replay in `x2-funded-restore-20261119`.

A native Linux ARM64 node and signer built from `c9212bac` reproduced the
x86-64 receipt file and aggregate supply from the archive. A fresh ARM64
relay then started at height 330, before any funding transfers, and synced
over loopback from a non-minting x86-64 relay. All 525 downloaded blocks
and the 171 funding transactions matched the source at height 855.
Both disks retain the native build in `x2-arm64-funded-recovery-20261119`
and the peer comparison in `x2-funded-peer-sync-20261119`.

Rehearsal harness `9536bd75` checks each confirmed payment's fee, output
count and total output value against the signed transaction. On November 19
the original Linux signer verified all 17,920 signed transactions retained
from the two November 6 fleets. All 89,600 validator receipts matched.
Those transactions comprise 17,200 campaign payments and two sets of 360
rehearsal payments. The replay and packaged controller checks are in the
operator archive `x2-signed-receipts-20261119`.

The first version of the Part A fee check at `063148a0` scaled the full wallet
quote with input value. Both the nine-transfer control and the 360-offer
rehearsal replay projected 3,200,000,000 picocredits. Smaller uniform
grants produced the same result because the fixed relay minimum dominated
the quote.

Harness `cbbd6a74` measures the node's fixed-base consensus floor per unit
of actual output value, adds the largest planned size fee at peak relay
congestion, and applies the wallet minimum once. The tier-4 projection
with the factor-2 margin was 800,000,000 picocredits. In a separate local
control all twelve payments moved the full 80 billion picocredits of inputs.
The node confirmed each combination of one through four inputs and fee tiers
1, 2 and 4. Actual fees ranged from 100 million to 400 million. An ordinary
50 BTH input draft quoted above the 1 billion cap and stayed unsubmitted.

The projection and direct Rust pricing gave the same cap decision in all
728 modeled payment cases, including 208 above the cap. On November 19,
the offline fee check replayed all 360 signed payment quotes and 171 confirmed
funding batches from the single-VM rehearsal. It matched the node and signer
hashes and replayed 22,240 planned payments from the protocol-10 campaign
template at harness `4f850db5`. The projected payment fee including margin
was 800,000,000 picocredits against the 1,000,000,000 limit. The p99 funding
batch quote was 20,616,775,574 against the 100,000,000,000 limit. The result
is in `x2-rehearsal-postflight-20261119/postflight.json`. The multi-host
rehearsal and the fee check against the exact fleet plan remain outstanding.

At harness `6b257adf`, campaign staging rereads the original Part A files
and checks the decision against the exact plan and signer it will ship.
The archived November 11 plan declares protocol `6.0.0`, while its node
binary uses `10.0.0`. The operator replay rejected the old label, a partial
payment sample on a matching plan, and a report changed after assembly.
In an isolated Linux guest the installer staged the controller with a
synthetic passing report. The service account could read the fee receipt,
the installed plan matched its digest, and the unit remained inactive.

A local Linux startup drill at harness commit `f2a92165` exercised the handoff that the November 11 rehearsal missed. Six systemd timers started the controller and observers on a fixed clock. The controller waited for the archived funding outputs, verified 64 wallet balances and opened its journal. All five observers recorded samples. In a second boot, a one-picocredit accounting discrepancy held the controller before journal creation. A fresh fleet still has to complete the payment rehearsal.

Harness `978aa76a` extends this handoff to the 72-hour campaign. On Linux,
a calendar timer first enabled after its scheduled time had no pending
trigger. The revised timer checks when armed and at the scheduled time.
The controller opened setup when reconciled funding arrived three hours
later in the guest clock. A missing completion record at the deadline
and a one-picocredit discrepancy each held it before journal creation.
Separately, a replay of the November 6 campaign's 2,048 grants matched
all 64 archived inventories. At height 265 four wallets had 15 eligible
inputs each. At height 266 all 64 met the requirement of 16, and the
controller scheduled its internal rehearsal.

In five hardware-virtualized Linux guests, each staged observer took its
first valid sample 1.25 to 1.65 seconds after setup opened, under its 5%
CPU limit. The guests measured an idle fixture process. In software
emulation, the node-status read hit its three-second timeout on all 12
observed samples for n1 and on the first of two for n5. The November 6
fleet archive recorded 13 valid samples per node in its first minute.
The next payment rehearsal will exercise the current observer on live nodes.

On November 18, all five validators of `q20261118-x2-memqual` passed
the startup check on `c9212bac5f11ef32ffaab251b96c08887e8682dc`.
They agreed on genesis, reported 4-of-5 quorum, and ran the same executable
(SHA256 `916bf1e978a394adba10c708dbb11e9296ce719e9dede006c4d907b6d29fece9`).
Across the 30-minute cadence check, all five validators advanced seven or
eight blocks per five-minute window. All 1,805 status reads succeeded.
The fleet armed all five collectors at 19:51:29 UTC. Measurement began
at 21:44:25 UTC on November 18. All five first samples reported height 211
within 41 milliseconds of the scheduled start and matched manifest SHA-256
`ea7f4eaf53ba9c6296650cfc4adb52d4217702406d2ca600686a5d65e02acf03`.
The 30-minute warmup passed at 22:14 UTC. The five validators advanced from
height 211 to 255 and agreed on all 45 observed block hashes. Each collector
recorded all 360 scheduled samples, with zero sample errors or swap. Each
validator advanced seven or eight blocks in every five-minute window.
During the first 40 minutes of the four-hour minting phase, all five validators
advanced from height 255 to 314 and agreed on all 60 observed block hashes.
The 2,400 scheduled samples recorded zero errors and zero swap. All five
collectors remained active at the 22:54 UTC checkpoint.
At 23:14 UTC all five collectors and the fleet driver were active. In the
first full hour of sustained minting, the validators advanced from height
255 to 345 and agreed on all 91 observed block hashes. All 3,600 scheduled
samples arrived with zero collector errors and zero swap.
By 23:29 UTC the five validators had reached height 367 and agreed on
113 observed block hashes across 75 minutes. All 4,500 scheduled samples
arrived, with zero collector errors and zero swap. Each validator advanced
six to eight blocks in every five-minute window.
At 23:44 UTC the fleet had reached height 389. All 5,400 samples from the
first 90 minutes of sustained minting arrived, with matching hashes at 135
heights, zero swap and zero out-of-memory events. The fitted resident-memory
growth rate stayed below 0.25 MiB/hour on each node. The same 90-minute
window on the November 7 cohort measured 0.59–0.61 MiB/hour. Both windows
spanned 134 new blocks.
At 100 minutes all five validators had reached height 404, with matching
hashes at 150 heights and 6,000 samples free of errors, swap and restarts.
At the two-hour sustained checkpoint (00:14 UTC), the five validators agreed
on all 180 heights from 255 through 434. Each collector recorded every one
of its 1,440 scheduled samples. No sample errors, swap, restarts or
out-of-memory events were observed.

The November 18 candidate passed `limited_minting` at the end of the profile
at 02:46:25 UTC on November 19. Each collector returned 3,625 samples and
exited successfully. During four hours of sustained minting, the validators
agreed on 358 consecutive block hashes. The highest resident-memory-plus-swap
growth rate was 0.30 MiB/hour against a 10 MiB/hour limit. All five stayed at
height 613 throughout the 30-minute idle period with zero swap, restarts or
out-of-memory events across the run. Independent replays of both archived
copies passed. The operator evidence is in
`q20261118-x2-memqual/independent-replay.json`. The multi-host 360-payment rehearsal
and 72-hour workload each require a subsequent run.
[Memory qualification](sustained-memory-qualification.md) ·
[Endurance tracking issue](https://github.com/botho-project/botho/issues/1576)

On November 21 UTC, a kernel out-of-memory kill in a 96 MiB Linux cgroup
left the upstream memory collector with an incomplete result. Signed local
fix `01b37910` retained the original cgroup counters after the process exited.
The analyzer reported the observed kill as a failure. A normal process exit
still produced an incomplete result. The November 7 and 18 archives each
replayed 18,125 samples successfully. Both copies of the November 18 evidence
qualified the original executable. The verifier rejected the integrated
release `52c3483c` because its executable has a different digest. The local
fixture and signed receipts are in `testnet-collector-oom-20261121`.

The laptop exporter can recover the final memory archive after fleet
shutdown. A local drill used the November 7 fleet's 18,125 original
samples and a simulated final receipt. Both recovered copies passed the
minting analyzer for that earlier binary. A damaged archive failed
verification and a held run kept its incomplete status. On November 18,
the operator matched all six live hosts to their encrypted, retained
root volumes and verified a transfer over the controller's SSH connection.

On November 20, the campaign preflight accepted copies of the November 18
archive with a missing warmup record, altered cadence data or a changed
producer address in the fleet inventory. Local harness commit `57e1f02a`
checked all 42 files in the controller's checksum index and matched the
inventory addresses to its recorded configuration. Each damaged case then
stopped before the operator saved a qualification receipt.

An offline recovery drill reconstructed the controller directory from the
original sealed export. After one destination was unavailable, a retry
produced 46 matching files on two disks, including the original node and
fleet inventory. With the source paths disconnected, the campaign preflight
replayed all 18,125 samples independently from each disk. The qualification
covers the November 18 binary at `c9212bac`. All 915 harness tests passed
on macOS ARM64 and Ubuntu x86-64 on the same workstation. The before-and-after
results and recovery receipts are in `x2-memory-archive-recovery-20261120`.

By 03:18:05 UTC on November 19, EC2 reported instance-initiated shutdown
for the controller and all five validators. Their six encrypted root disks
remained attached, totalling 280 GiB. Each operator evidence disk now also
holds the qualified Linux node and both stress signers. In a recovery drill,
each disk supplied the binaries and evidence for rehearsal pinning, and the
Linux signer restored a disposable wallet generated by the Mac signer.
The run's `fleet-shutdown.json` and `qualified-build-verification.json`
record the checks.

On November 19, the nine-hour, six-host rehearsal preflight replayed the
November 18 memory qualification from both disks. The operator's node and
both stress signers matched the archived release. Local retention revision
`9d7103c6` verified the five November memory archives and recovered terminal
reports for the October 26 and 27 fleets from the controller archives.
The November 11 rehearsal remains on hold because its controller was never
staged. The replay used saved fleet records. The preflight and retention
results are in `x2-terminal-retention-20261119`.

At 12:30 UTC on November 21, the Oregon inventory showed 24 stopped
qualification hosts across four fleets. Their 24 attached gp3 disks held
1,120 GiB at a combined list price of $89.60 per month. The November 19
rehearsal had released all six disks. Its security group had zero attached
network interfaces. The November 11 exports on both backup disks omitted
the five validator ledger databases. The November 18 memory analyzer
replayed all 18,125 samples from each disk and reproduced the original
limited-minting pass. Local retention revision `e4d5c98b` reports both
allocated storage and the disks selected for retirement. Its live plan
retained all four fleets. The signed results and regional price record
are in `testnet-fleet-retention-audit-20261121`.

Local retention revision `9c27e28e` also checks the controller's terminal
report before a fleet's disks can be selected. On a copy of the November
19 rehearsal, an early setup report held the fleet until the authentic
final report arrived. Both reports and the collection checkpoint survived
a backup and restore. Across 62 archived directories, the check found
two copies of an October 2 record whose infrastructure plan named fleet
`q20261002-e` and whose controller named `q20261002-f-rehearsal`.
Both copies were held for review. All 76 retention and provisioning tests
passed on macOS and Linux. The signed replay and its inputs are described
in `testnet-terminal-report-retention-20261121`.

At 23:26 UTC on November 21, a one-shot macOS LaunchAgent at signed local
revision `19963d3e` ran the retention planner under the project AWS profile
across eight evidence directories. It found 99 candidate directories and
reported 31 invalid archive entries. Independent EC2 queries matched the
24 stopped instances and 24 attached disks totaling 1,120 GiB. The October
1 and 17 fleets lacked complete verified archives. The November 11 fleet
lacked a terminal report or disposition, and November 18 was the newest
fleet. All four were retained. The hourly job is staged and inactive. Both
disks hold `qualification-retention-agent-20261121`.

In a two-disk recovery drill, the rehearsal operator lost access to the
original evidence path after it had verified the November 7 cohort. Harness
`771601fe` replayed all 18,125 samples from the backup and retained the
verified path for the next provisioning retry and node installation.

The runbook sets a nine-hour host limit for the next 360-payment rehearsal.
On the November 11 timetable, that leaves 61 minutes and eight seconds between
the rehearsal window closing and the validators stopping. Eight hours
leaves 68 seconds. EC2 accepted dry-run requests for the controller,
five validators and their network configuration. In an offline replay of
the November 6 rehearsal archives, a transfer interrupted on n3 resumed
with n3, n4 and n5. All six final files matched the original checksums.

On November 19 at 12:08 UTC the deployment credential passed the two
network and six instance permission dry runs. The operator's SSH key
matched the EC2 key pair. All three instance types were offered in the
selected zone. The request needs 18 vCPUs. The deployment profile could
not inspect the regional quota. The rehearsal fleet had no allocated hosts.
In three local disconnection drills, the updated provisioner recovered lost
group, ingress and instance replies and preserved six distinct role instances.
Both historical November fleets also passed the network check against their
saved requests. The results are in `x2-rehearsal-launch-preflight-20261119`.

At 12:14 UTC on November 19, EC2 accepted all eight permission checks for
each of the two planned fleets. The old campaign runbook referenced a deleted
security group. Both dry-run commands now select an existing qualification
group in the planned VPC. The rehearsal has a nine-hour host window. The
72-hour campaign has an 82-hour host window that includes setup and shutdown.
At Oregon list prices the windows cost an estimated $7.93 and $72.25,
respectively, before data transfer, tax and storage retained after shutdown.
The commands, fleet state and price breakdown are in
`x2-campaign-launch-estimate-20261119`.

The six-host rehearsal `q20261119-x2-rehearsal` started on November 19.
At 15:50 UTC all five validators reported height 144, shared one genesis
hash and passed the 4-of-5 quorum check. At 17:40 UTC, all five agreed on
height 308. The funding journal confirmed 1,290 of 2,560 grants, with 20
or 21 per wallet across all 64 wallets and no funding holds. The controller
was scheduled to check funding at 19:39 UTC before offering 360 payments.
The operator subsequently approved a second single-IP SSH source for the
same six hosts. At 18:08 UTC, the controller had confirmed 1,905 grants
and its private HTTPS checks found all five validators on block 350 with
one block hash. Direct host checks reported zero service restarts and
out-of-memory events. The full 72-hour qualification remains open. The
run archive holds `approved-operator-ssh.json`, the 18:08 funding,
health and quorum samples, and timer receipts.

The last funding batch confirmed at 18:38 UTC on block 394. The controller
reconciled 2,560 grants in 171 batches and recorded 0.8 test BTH per wallet,
51.2 in total. The p99 settled funding quote was 20,616,775,574 picocredits
against the 100,000,000,000 batch limit. All 64 wallets passed the four-input
payment check with 35 or 36 eligible inputs each. The funding report and
opening balances are in
`q20261119-x2-rehearsal/prefund-output` under the fleet directory and in
the run evidence archive. Before the scheduled 19:39 UTC setup, the
controller service account ran the installed funding checks against the
staged plan and the same opening records. The resulting hashes matched the
local copies and the accounting difference was zero. All six timers were
active. The preflight is recorded in the run archive.

An offline replay decoded all 171 signed transactions from the fleet
controller and matched their fees, outputs and input key images to its
funding records. The 855 stored validator receipts agreed with those
transactions. All 170 transitions waited for the preceding batch to
confirm. The 51.2 test BTH in grants and 2.547224258545 in fees reconciled
exactly. Each of the five validators independently returned the same chain
from block 221 through 394. On every validator, all 171 transactions matched
the signed fees, inclusion heights and 2,731 outputs. All 171 input key
images were spent at the expected heights. Two verified copies retain the
signed funding records and validator responses under
`q20261119-x2-rehearsal/funding-replay` and
`q20261119-x2-rehearsal/funding-validator-history`.

The controller started at 19:39 UTC, verified the opening balances and
recorded observer baselines that matched the logs on all five hosts. It
submitted the first ordinary payment at 19:42 UTC and reconciled it at
19:43 UTC. Direct reads from all five validators matched its signed fee,
two outputs and spent input at block 490. The run archive contains the
handoff and first payment under `rehearsal-handoff-readback`,
`first-payment-replay` and `first-payment-validator-history`.

The controller issued its terminal report at 20:03:44 UTC. All 360 scheduled
payments settled, with 1.68 test BTH transferred, 0.084 in signed fees
and zero accounting difference. Offline decoding matched all 1,800
validator receipts.
Each validator confirmed all 360 transactions, 720 outputs and 443 spent
inputs across blocks 490–531. All payments submitted within the
five-second limit. Of 340 rolling windows
of 20 submission intervals, 29 fell outside the permitted 59–61 seconds.
Rolling cadence was the only failed check, so the controller recorded
`accepted_generator_limited`. The campaign fee projection passed for
the pinned 72-hour plan. The run archive holds the journal and signed
payments in `payment-replay`, the five chain histories in
`payments-validator-history` and the timing replay in `rehearsal-verdict`.

The 29 missed windows shared 23 slower payments. Every one was the
first payment after its wallet scan height advanced. Across all 39 such
payments, median time from scheduled offer to submission was 2.005
seconds, compared with 0.394 seconds for the 320 at the same height as
their predecessor. In 28 of the 29 missed windows, the difference in
time to eligibility alone exceeded one second. Eligibility follows
scanning and input selection. The journal at this pin records their
combined effect with controller scheduling. All 1,485 validator samples
from setup through completion passed the controller's resource checks
and recorded zero process swap or restarts. The run archive contains the
five observer logs in `workload-observers` and the individual timing
windows in `cadence-windows`.

The archived cloud journal also identifies the interval between requesting
new block outputs and requesting spent status for 256 key images. The
controller scans the 64 wallets between those requests. All 23 payments
responsible for the missed windows spent 1.455–1.857 seconds in that
interval. The block-output RPC recorded 4.0–7.5 ms of latency. The
interval includes controller scheduling and other work during the scan.
The request IDs and timings are in
`testnet-payment-dispatch-20261120/aws-nov19-scan.json`.

The cloud controller had eight vCPUs and a service quota of one CPU. An
offline replay used its original signer and the same 64 wallets to scan
the 39 block ranges associated with advancing scan heights. Median scan
time was 4.26 seconds with one CPU, 2.99 with two and 1.47 with four.
Four CPUs finished faster on all 39 ranges. Each setting identified the
same 706 participant outputs, amounts and spend key images. The replay
used emulated Linux x86-64 on an Apple Silicon host. The measurements
and inputs are in `x2-controller-scan-cpu-20261119/offline`.

At 21:54 UTC, a five-validator Linux VM completed the 360-payment
schedule with a four-CPU controller quota. It used the earlier one-CPU
VM trial's funded starting ledger, release node and signer. Median scan
wait for payments at a higher block fell from 4.25 to 1.35 seconds.
Submissions over five seconds fell from 33 to zero, and the longest
delay fell from 6.30 to 4.09 seconds. Missed rolling windows fell from
71 to 21 of 340. In 16 of those 21 windows, scan wait differed by more
than one second between the two endpoint payments. Rolling cadence was
the only failed check. The terminal grade was `accepted_generator_limited`.
Independent decoding matched all 1,800 receipts and the accounting
difference was zero. The journal and comparison are in
`x2-controller-scan-cpu-20261119/guest`.

On November 20 UTC, two local trials repeated the same 360 payments with
the four-CPU controller and an ARM64 signer built from the same node
revision. With the original controller, median scan wait at an advancing
block height fell from 1.35 to 0.42 seconds. The run still missed 26 of
340 rolling windows, and two submissions took over five seconds.

Local controller commit `a002b1e9` shortened the polling sleep when the
next offer time was known. Median delay from offer to wallet scan request
was 0.009 seconds, compared with 0.490 seconds in the preceding trial.
The ingress proxy recorded all 360 submissions, with a maximum delay of
3.511 seconds from offer to arrival. The controller and proxy agreed on
the same 13 missed windows. Those windows shared seven slower payments.
The slowest payment spent 3.328 seconds waiting for the controller to
request its wallet scan. Each trial reconciled 360 payments,
matched all 1,800 receipts and closed with zero accounting difference.
Rolling cadence was the second trial's only failed check. Both evidence
disks retain the journals, signed payments and comparison in
`x2-native-controller-cadence-20261119`.

A subsequent local trial at `a8ff31cc` committed concurrent read
reservations together. Across 72 five-validator status polls during
payment delivery, the longest interval between the first and last
reservation fell from 2.472 seconds to 0.61 milliseconds. Payment timing
still missed 14 of 340 rolling windows, compared with 13 previously.
Two consecutive payments reached the proxy after their five-second
limit, at 6.640 and 5.857 seconds. All 360 payments reconciled,
all 1,800 receipts matched, and the accounting difference was zero.
The November 19 AWS journal showed an 11.2-millisecond maximum across its
72 status polls. The batching change remains a local experiment. Both
disks retain the proxy matches, controller journals and process-restart
checks in `x2-read-reservations-20261119`.

The discovery controller published a base status report before validating
fees and adding the workload verdict. On a disposable copy of the November
19 journal, a one-picocredit discrepancy triggered that validation after
the previous report had already been replaced. Local change `e032ea54`
rejected the discrepancy and preserved the previous report byte for byte.
The installed archive reader accepted the regenerated, validated cloud
report. Its fee projection reproduced the original result for all 22,240
payments across the planned rehearsal and 72-hour campaign.

An offline audit of the November 6 archive used that fleet's original signer
to decode 17,200 campaign payments and 360 rehearsal payments. All 87,800
stored validator receipts matched the signed transactions. The 30,464 spent
input key images were unique. The 4,680 planned payments remaining when
that campaign stopped during D5 still lack execution evidence.
On that journal's 62,028 fee quotes, the corrected reporter preserved the
previous implementation's verdict and fee totals. In three fresh Linux
ARM64 processes per version with a one-CPU limit, median peak memory fell
from 457 to 141 MiB and report time fell from 1.15 to 0.74 seconds.

In a fresh private five-validator rehearsal at `75fac921`, all 24 observed
report replacements included the discovery verdict and fee fields. ARM64
and x86-64 inspectors each decoded the 360 payments and matched all 1,800
receipts, with zero accounting difference. The controller missed 16 of
340 rolling windows. The ingress proxy saw the same 16 plus two windows
sharing payment 293. That request reached the proxy 1.380 seconds after
the controller's durable submission marker. All payments reached ingress
within 3.65 seconds of their offers. The grade was
`accepted_generator_limited`. Both disks retain the measurements and
candidate in `x2-controller-report-publication-20261120`.

A November 20 replay bounded arrival at each cloud ingress between the
controller's RPC reservation and its successful acknowledgment. On November
19 all 360 acknowledgments arrived within 2.820 seconds of the scheduled
offer. Of 340 rolling windows, 310 had to meet the 59–61 second target
and 28 had to miss. Both remaining windows could fall on either side of
61 seconds. All 28 definite misses were already outside tolerance when the
controller marked their endpoint payments eligible for signing. The official
grade remains `accepted_generator_limited`. The same calculation covered
1,080 payments in three private runs with proxy timestamps. Every observed
arrival fell within its calculated interval. The read-only analyzer and
ten replay journals are in `x2-rehearsal-arrival-bounds-20261120`. The
local campaign branch `qualification/rehearsal-arrival-bounds` is at
`2c975c59`.

Local controller change `3e925a48` reuses the confirmed output history
between wallet input selections. The previous and revised selectors returned
identical ordered inputs and eligibility diagnostics for 17,920 archived
payments. On the November 6 snapshots, median CPU time per selection fell
from 57.91 to 21.56 ms and the 95th percentile fell from 249.24 to 53.40 ms.
At block 5,722 the index retained 11.97 MiB of additional Python allocations.
Both versions reproduced all 360 signed input lists from November 19 and
136 of the 17,560 from November 6. The November 6 fleet used an earlier
input-selection policy.

A fresh private five-validator rehearsal with that change reconciled all
360 payments. Independent ARM64 and x86-64 decoders each matched all 1,800
receipts, with zero accounting difference. The receiving nodes recorded every
payment within 3.30 seconds of its offer. They and the controller agreed on
the same six missed 59–61 second windows out of 340. Three delayed payments
accounted for all six misses. The previous private run missed 18 windows at
ingress. The new run's only failed check was rolling cadence and its grade
was `accepted_generator_limited`. The journals and replay measurements are
in `x2-controller-selection-index-20261120`. The 72-hour campaign remains open.

At the November 19 cloud controller's closing checkpoint, all five validators returned
identical output histories through block 538. The x86-64 and ARM64 Linux
release wallets independently restored the same 3,280 outputs for all 64
participants. All five validators agreed on the heights of the 443 spent
inputs and on the remaining 2,837 unspent outputs. Every recovered wallet
matched its closing balance, totaling 51.116 test BTH. Both evidence disks
retain `closing-checkpoint` and `closing-wallet-restore`. The operator
chose to leave the five validators running until their scheduled shutdown.
The manual n1 stop-and-rejoin check remains open.

The five validators returned the same block and output history from genesis
through height 731. The release signer decoded all 171 funding and 360
payment transactions. Their 3,451 transfer outputs and 2.631224258545 test
BTH in fees matched the chain. Applying the fee split block by block
accounted for 0.526244851785 test BTH burned and 2.104979406760 paid out.
The first lottery payout at block 721 used the coinbase from block 1 as its
winning output. By block 724 the ten payouts had emptied the pool. An
independent implementation derived all ten public payout keys from their
winning outputs. At height 731, all five nodes reported the same circulating
supply of 36,549.473755148215 test BTH, matching issuance less burn to
the picocredit. The signed fee replay, supply observations and payout
derivations are in `q20261119-x2-rehearsal/supply-replay`.

All five validators stopped at 22:38 UTC with the same final block, 767.
Each archived ledger matched the checksum recorded on its stopped host.
The x86-64 release node reopened all five ledgers from the internal backup
disk, and the ARM64 release node reopened all five from the external disk.
All ten restores confirmed the same 531 transactions, 614 spent inputs
and circulating supply of 38,349.473755148215 test BTH. Both controller
backups retained the 360 reconciled payments and all 531 signed funding
and payment files. At 23:13 UTC, EC2 showed all six original hosts
terminated and all six volumes deleted, releasing 280 GiB. The estimated
compute, IPv4 and storage cost was $7.95 against the $10 rehearsal cap.
Both evidence disks retain the restore results and the AWS readback in
`q20261119-x2-rehearsal/shutdown-recovery`.

Five local validators then opened copies of the cloud ledgers with fresh
peer identities and the release's default slot timing. After n1 stopped at
height 769, the four survivors agreed on three new blocks. All 70 samples
during the outage retained the installed 4-of-5 quorum. After 136.329
seconds offline, n1 restarted from its own ledger. It reached the peer tip
in 5.032 seconds and first showed renewed ballot activity at 33.181 seconds.
All five agreed at block 774 and returned the original spend heights for
all 614 inputs. The single-host trial is recorded in
`q20261119-x2-rehearsal/local-rejoin`.

On November 20 UTC, five Linux validator VMs each restored their own
November 19 ledger. A sixth VM ran the tracked D1 recovery check over SSH.
All six shared one physical machine and communicated over a private virtual
network. The runner stopped n1 at 01:59:20 UTC and restarted it at
02:29:20 UTC. The other four kept the same service processes. They returned
matching block hashes at 16 checkpoints from height 769 through 814.
After restart, n1 answered RPC in 1.629 seconds, reported itself synced at
the peer tip in 5.760 seconds and first showed ballot or externalization
activity above height 814 in 57.477 seconds. These times are measured to
the end of the first observation round that saw each milestone.

All five subsequently agreed on block 816 and passed the explicit 4-of-5
quorum check. Each confirmed the original inclusion height, fee, output
count and total output value for all 531 transactions, and the original
spend heights for all 614 inputs. All six VMs powered off. Two disks hold
independently verified copies of the journal, status samples, block hashes
and receipt comparisons in `x2-independent-guest-rejoin-20261120`.

The campaign collector previously accepted a valid archive with no validator
ledger inside. It now checks the ledger member against its size and SHA-256
receipt before publishing the manifest. In a local Linux VM with two-second
slots, the collector copied the running release node at block 768. The same
process minted through block 770 before shutdown. The stopped copy matched
the source ledger byte for byte. The x86-64 and ARM64 release builds reopened
both archives and verified all 531 transactions and 614 spent inputs. Both
evidence disks retain `x2-campaign-ledger-capture-20261119`.

The controller process recorded 35.325 seconds of user CPU time and a
123.42 MiB peak resident set. At 20:04:19 UTC the previous operator
report command regenerated the file in a new process and recorded that
process's usage. The accounting, receipts and timing verdict matched
the native report. The operator now copies the stored terminal report
after checking its identity, counts and accounting against the journal.
Three live reads preserved the file's bytes and modification time.
The same capture path preserved five older held, incomplete and completed
reports. All 69 operator tests passed with both harness configurations.
The run archive contains both report versions in `controller-report-source`
and the earlier fleet checks in `historical-report-source`.

The detached campaign installer produced its five observer bundles and
controller bundle locally using the November 19 fleet's original Part A
plan, final report and funding records. A separate test genesis and
disposable identities exercised the cross-fleet handoff. The packaged
controller reproduced the fee decision for all 22,240 planned payments,
including its own 360-payment rehearsal. Staging refused a copy of the
report changed after profile assembly. Two verified copies retain the
three original inputs under `campaign-fee-inputs` in the run archive.

On November 19, upstream `main` matched the qualified node at `c9212bac`.
Its campaign template still specified protocol `6.0.0`, while the node
requires `10.0.0`. The tested rehearsal harness at `4f850db5` contains
19 local commits, including the corrected template and prefunding changes.
All 19 applied to a clean copy of upstream by fast-forward. The resulting
checkout passed 881 controller tests on macOS. On Linux, 880 passed in the
base test image and the remaining SSH configuration test passed on Ubuntu
24.04. All four fee tests passed on both platforms. The rehearsal can use
that candidate. The formal 72-hour qualification requires its
harness on upstream `main`. The source bundle and integration checks are
in `x2-harness-integration-20261119`.
[X-series acceptance criteria](https://github.com/botho-project/botho/issues/1576)

On November 20, the original provisioner requested all six hosts from a
simulated provider using the unpublished rehearsal harness. The revised
provisioner rejected that checkout and the upstream protocol-6 template
before either reached the provider. A local squash merge of the rehearsed
tree passed using the original Linux binary and 18,125 memory samples.
The subsequent pin matched the node digest and the merged harness
revision. After a simulated lost launch reply, a retry reused the recorded
upstream revision and completed the six-host request with one instance
per role. The commands and results are in `x2-campaign-source-20261120`.

On November 20 the original controller installer completed over SSH in a
private Linux VM. After its acknowledgement was discarded, repeating the
command stopped at the saved local bundle. The revised operator verified
that installation and its original 65 wallet files. A separate campaign
install recovered from a partial transfer and an interruption between
publishing the package and publishing the wallets. After a lost reply,
two concurrent retries preserved the funding checkpoint and all 65 keys.
The rehearsed signer restored all 65 addresses under the service account.
The prefunder validated the 2,560-grant manifest with zero signatures
and zero network calls. The checkpoint was a local SQLite fixture.
The run is retained in `x2-controller-install-retry-20261120`.

The local fix for issue #1947 makes ordinary payments and prefunding
grants use the same wallet signing code. The patch is `0d446f45` on
upstream and `0cbf4a94` on the integrated wallet branch. On Linux ARM64
and x86-64, the corresponding signers verified the signatures, fees and
ordered outputs of all 171 grant batches and 360 ordinary payments from
the November 19 rehearsal. Both produced the same inspection results.
In a fresh five-validator network on each architecture, three wallets
recovered all 15 grants and the funding wallet recovered its change.
Each validator accepted one ordinary payment. All five validators
confirmed the batch and all five payments on each network, and both
networks finished with zero accounting difference. These tests ran on
one physical host with the original protocol-10 node at `c9212bac`.
The release binaries and checks are in `x2-shared-grant-signing-20261120`.

An interrupted identity setup previously left nine files visible and
prevented a retry. In a local November 19 drill, the operator stopped
the updated command while it was preparing the second validator. Two
concurrent retries produced one set of identities for all five validators.
A separate interruption immediately after publication preserved all 21
files on retry. The same command verified the November 18 memory fleet's
original identities. The results are in `x2-identity-publication-20261119`.

The operator can now resume a disconnected funding fetch and recover the
last saved controller report from an archive or a read-only controller
filesystem. Recovery revision `b0789ce3` reproduced ten older funding sets
and the November 6 rehearsal's 360-payment report. Both copies of the
November 11 controller archive supplied its previously unexported opening
receipt. That run has funding evidence for 2,560 grants and no staged
rehearsal. A read-only local disk-image drill also reproduced the November
19 VM's controller report and its original generator-limited grade.
The evidence is in `x2-rehearsal-evidence-recovery-20261119`.

The October 25 rehearsal's `result.json` names attempt D. Its controller
archive also contains separate held reports for A and B. The campaign fee
handoff now uses the report named for the chosen fleet and attempt. A replay
recovered five historical reports with their original grades and verified
the fee check on the November 19 single-VM rehearsal's selected report.
The results are in `x2-rehearsal-report-selection-20261119`.

The campaign finish job now verifies the six destination archives before
requesting early shutdown. A local drill copied all six November 6 archives
(1,632,842,603 bytes) and repaired a damaged copy. In simulated closeouts,
persistent transfer and backup failures each withheld the early stop.

In a local setup drill, the operator stopped wallet creation after 18 keys.
Two concurrent retries preserved every completed key. The pinned Linux signer
restored all 65 base wallets and four additional variant wallets. Rechecking
a complete wallet set from the previous operator command left its files intact.

The local x2 provisioning and node installation commands now verify the selected Linux binary against the completed memory cohort. In an offline replay at harness commit `929ab050`, the November 7 evidence qualified its original binary. Substituting the November 18 candidate, removing a collector's terminal record, or changing the producer instance type each stopped provisioning before the first provider call. Five local install bundles matched the approved binary. On November 19, the rehearsal provisioning check accepted both copies of the November 18 cohort's evidence for its own binary and all five planned validator instance types.

At height 383 the five live validators each reported protocol `10.0.0`,
lottery rules V2 and software version `0.6.0`. Their genesis and tip
hashes matched. The versioned-release issue remains open. The
stress-controller and fee-shape CI jobs passed on this commit.
[Protocol constant](../../botho/src/network/discovery.rs) ·
[Release tracking](https://github.com/botho-project/botho/issues/1919) ·
[Stress CI](https://github.com/botho-project/botho/actions/runs/42931584777)

On the November 19 AWS rehearsal, the prefunder selected its first input at
block 220. All five validators confirmed the same transaction in block 221.
It credited 15 distinct wallets with 0.02 test BTH each and paid a fee of
1,031,531,265 picocredits. Each validator returned the same inclusion block
hash and the same ordered output keys. The operator receipt is
`q20261119-x2-rehearsal/first-funding-receipt.json`.

At block 225, all five AWS validators returned identical public output
histories and the same five confirmed transactions. Offline Linux ARM64
and x86-64 signers restored all 64 participant wallets and the funding
wallet. Eleven participants held two grants and 53 held one, totaling
1.5 test BTH. The five transactions paid 83,532,115,317 picocredits in
fees. The recovered balances plus fees matched issuance exactly. The
operator archive `x2-live-wallet-checkpoint-20261119` contains both scans
and the five signed transactions.

The November 18 scheduled E2E run passed the consensus regression and
integration jobs. It skipped the opt-in load and chaos jobs. Four tests
failed when those jobs were run separately. On November 19, the pinned
release's 10,000-entry load test counted 16,113 processed entries per node
and left its first validator at genesis. Adding observations to the ordinary
load and chaos baselines showed that both passed with all five ledgers at
height zero. Both discarded the ledger's rejection of an invalid parent hash.
[E2E job results](https://github.com/botho-project/botho/actions/runs/44339133985) ·
[Load and chaos test tracking](https://github.com/botho-project/botho/issues/2020)

Local load-test revision `d8ca0c89` builds each coinbase on the committed
tip, checks every validator's block hash and counts a batch only after its
block commits. On macOS ARM64, Linux ARM64 and Linux x86-64, five
independent ledgers in each run agreed through block 102. Each node's
simulated queue went from 10,000 entries to zero, with exactly 10,000
processed. All five load cases passed on each platform. The one-minute
case drained every offer at 42.47, 42.60 and 42.69 simulated entries per
second respectively. The ordinary values in this suite are synthetic hashes.
Signed payment evidence comes from the separate six-host rehearsal.
The load-test logs and both baseline observations are in
`x2-load-ledger-progress-20261119`.

**Consensus timeout on the launch candidate.** During a local five-validator
Linux x86-64 trial, a worker in the release build stopped when its ballot
timeout overflowed a counter. The test used the production consensus service
and separate ledgers. The local correction at `71ba8e89` preserves the ballot
when its counter has reached the maximum and continues evaluating quorum
statements. The November 19 cloud rehearsal used the earlier node.

At local revision `d4fe0ce2`, all 105 active consensus-library tests passed
on macOS ARM64 and Linux ARM64 and x86-64. All five load cases passed in
four configurations, including the Linux x86-64 CI test profile. The
one-minute test drained 49.77–49.97 synthetic entries per second. Before
the sender timing correction, one macOS trial drained 39.07 per second.

The Linux x86-64 release build passed four of five chaos cases. Under
50% simulated loss, three validators committed the first block by 58.515
seconds. Only those three had committed when the 60-second deadline
expired. A preceding x86-64 release trial passed the same case. All five
chaos cases passed on the other three configurations. The loss test uses
a three-validator quorum and checks for agreement across five local
ledgers. The x86-64 deadline miss remains open. Two evidence disks hold
the logs and source bundle in `x2-consensus-ledger-checks-20261119`.

Local integration `c11d6333` joins the consensus correction to the
packaged node, wallet and exchange scanner at `17e99e37`. Two clean
builds on each Linux architecture produced byte-identical executables
and compressed archives. Linux x86-64 ran under translation on the
same Apple Silicon workstation as the native ARM64 VM.

In a local ARM64 rolling upgrade, five validators opened copies of the
cloud ledgers at block 767. All five agreed on a subsequent block after
each change, including an n1 rollback and re-upgrade. At block 773, the
new producer and two updated validators agreed with two old validators.
At block 775, all five ran the new release. They retained their peer
identities and their explicit four-of-five quorum at every checkpoint.

The packaged Linux nodes reopened all five cloud archives on each
architecture. All ten cold restores matched the original
release through block 767, including 531 confirmed transactions,
614 spent inputs and 38,349.473755148215 test BTH in circulating supply.
On both targets the packaged wallet and scanner recovered 52 current
credits and one historical customer deposit on an earlier payment ledger.
The packages, rolling-upgrade observations and restore results are in
`x2-consensus-package-recovery-20261119`.

Confidential amounts and the external security audit are still launch gates.
The candidate transaction format exposes output amounts and pseudo-output
amounts. ADR 0009 remains proposed, and the audit engagement is deferred
pending engineering readiness.
[Transaction types](../../transaction/clsag/src/lib.rs) ·
[ADR 0009](../decisions/0009-confidential-amounts-economics.md) ·
[External audit](https://github.com/botho-project/botho/issues/616)

## Core protocol release

The mixed-input fee comparison for #2052 holds output value and age constant
across the public protocol 10 rule and three possible confidential rules.
Maintainers still need to select the aggregation and disclosure rules and
validate the proof cost. [Integer examples and reproduction command](../research/ct-mixed-input-fees.md)

| Gate and requirement | Current evidence/status | Evidence needed to close; owner/action |
|---|---|---|
| CT economics specification ([#902](https://github.com/botho-project/botho/issues/902)) | **Incomplete.** Merged [#1311](https://github.com/botho-project/botho/pull/1311) closes the specification checkpoint [#1301](https://github.com/botho-project/botho/issues/1301), publishing the [proposed, inactive CT1 contract](../design/ct-transaction-contract.md). D2/EpochOrigin is ratified; [ADR 0009](../decisions/0009-confidential-amounts-economics.md) remains Proposed. D1 fee buckets, D3 circulation policy and base-fee decisions are not complete acceptance. | Maintainer/protocol owners: resolve the remaining policy choices and independent construction review. [#1306](https://github.com/botho-project/botho/issues/1306) measures origin/decoy economics; [#1307](https://github.com/botho-project/botho/issues/1307) covers combined proofs. A merged candidate document does not activate CT or close #902/#904. |
| Confidential transaction implementation ([#904](https://github.com/botho-project/botho/issues/904)) | **Incomplete.** [Active CLSAG types](../../transaction/clsag/src/lib.rs) publish `TxOutput.amount` and `ClsagRingInput.pseudo_output_amount`, with zero-blinded amount commitments. The [#902](https://github.com/botho-project/botho/issues/902) escalation documents amount-matching elimination of decoys; sender anonymity cannot be inferred from ring size alone. RingCT helpers existing elsewhere are not integration evidence. | Protocol/wallet engineers: after the governing specification, implement hidden amounts, balance/range/demurrage proofs and value-free economics across validation, ledger, RPC and wallet stacks; test conservation, invalid proofs, overflow, double spending, fee leakage and cross-wallet compatibility. Record the coordinated testnet reset and confirmed private spends; submit the resulting implementation for security review. |
| Universal ML-KEM recipient outputs ([#904](https://github.com/botho-project/botho/issues/904)) | **Implemented.** The default PQ build validates the hybrid ciphertext on transfer outputs. The November testnet candidate reports protocol `10.0.0`. [Validation](../../botho/src/consensus/validation.rs) · [Protocol version](../../botho/src/network/discovery.rs) | Pin launch build features and verify send, scan and spend on each supported wallet. Carry the documented encrypted-memo confidentiality caveat through review. |
| Lottery payout spendability ([#1286](https://github.com/botho-project/botho/issues/1286)) | **Implemented on fresh chains.** The October 29 resolution activated independently keyed V2 payouts from genesis at protocol 7 and selected a fresh-chain reset for legacy stores. Production RPC serves payout derivation context. The node wallet, stress signer and WASM/mobile clients consume it. Both packaged Linux builds at `52c3483c` confirmed separate spends of four awards and their winning outputs in both orders. [Candidate receipts](#november-20-lottery-payout-spending) · [Decision record](https://github.com/botho-project/botho/issues/1286#issuecomment-6484108801) · [RPC](https://github.com/botho-project/botho/pull/1655) · [Native wallet](https://github.com/botho-project/botho/pull/1661) · [WASM and mobile](https://github.com/botho-project/botho/pull/1658) | Retain client and ledger receipts for the frozen launch build, complete device acceptance, and submit the payout construction for independent review under [#616](https://github.com/botho-project/botho/issues/616). |
| External security assessment ([#616](https://github.com/botho-project/botho/issues/616)) | **Deferred engagement; assessment incomplete.** [Scope draft](../security/external-audit-scope.md), [threat model](../security/threat-model.md) and [internal reports](../../audits/README.md) exist. Earlier scope conditions clearing is not external completion. | Finish engineering and reproducible internal evidence first. Owner instruction defers firm selection, commissioning and spending; no provider/budget request is pending from this checklist. Before launch, independent assessment of the frozen final scope, findings/dispositions and required remediation/retest remain mandatory. |
| Release and operational acceptance | **Historical delivery exists; launch candidate unproven.** [#613](https://github.com/botho-project/botho/issues/613) (regional seeds), [#605](https://github.com/botho-project/botho/issues/605) (economic disposition), [#614](https://github.com/botho-project/botho/issues/614) (CLI port), [#615](https://github.com/botho-project/botho/issues/615)/[#640](https://github.com/botho-project/botho/issues/640) (release/reproducibility) are closed. [Release verification](reproducible-builds.md), [disaster recovery](disaster-recovery.md) and [reset runbook](../../infra/seed/TESTNET_RESET.md) exist. | Release/operator owners: identify the actual genesis/configuration and frozen artifact, attach independent reproducibility results and wallet/consensus/sync validation; verify seed diversity/discovery, monitoring, recovery and rollback against that deployment. Carry forward documented residual decisions rather than silently reopening or waiving historical work. |

**Protocol 10 and CT1, November 20.** At `c9212bac`, the ledger uses
`ring_elapsed_quantile` for age. For each input it finds the greatest cluster
wealth among members matching its public pseudo-output amount. It weights
those results by the input amounts before applying the factor curve. The CT
successor still needs a rule for combining inputs with hidden amounts and a
definition of cluster wealth under CT. [Ledger fee calculation](../../botho/src/ledger/store/validation.rs) · [ADR 0015](../decisions/0015-ct-era-ring-floor.md)

**Observed protocol-10 fees, November 21.** Local research revisions
`5fcc7b57` and `7d21c328` reran the honest-payment study with the
ledger's amount-matched floor. On the November 19 fleet, 305 of 360
payments had at least one input with another equal-amount ring member.
One payment's class-exit charge rose by 58,000 picocredits compared
with the controller's disclosed selected inputs. The flat relay minimum
absorbed that difference. Both validator captures reproduced the
result and the closing state at height 767. Separately, 3,017 of 17,200
November 6 campaign payments had an equal-amount alternative. That
earlier chain uses different fee rules. These controlled-wallet
measurements inform the public-amount baseline for the pending CT
economics decision. The evidence packet is
`protocol10-honest-payment-floor-20261121`.

The September CT1 draft uses staged rounding. The November research proof
uses the exact protocol-9 arithmetic and links each input signature to its
pseudo-output commitment on synthetic rings. Both use one rate for accrued
and exit charges. During the first epoch, protocol 10 sets the holding rate
to zero and the exit rate to 200 basis points. Before CT1 can ship, its
contract and proof must account for that schedule, bind the public inputs to
authenticated ledger state and pass independent cryptographic review.
[CT1 draft](../design/ct-transaction-contract.md) · [Exact proof and measurements](../../scripts/research/ct-demurrage/EXACT-RESOURCES.md) · [Production rate schedule](../../cluster-tax/src/monetary.rs)

At local research commit `8f27f80c`, the split-rate proof derives both
rates from the mainnet schedule at the verifier's inclusion height. A
one-BTH input leaving factor 6000 for factor 1000 at block 1 incurred a
0.1 BTH charge. Holding the same amount in the highest class incurred zero
at height 6,307,199 and 0.02 BTH after one reference year at height
6,307,200. A separate build of the node's policy and charge functions
agreed in all three cases. Linux and macOS ARM64 verified each other's
one- and 16-input proofs and a four-input proof from the original uniform-rate
implementation. The 16-input arithmetic proof occupied 1,377 bytes.
Ring ages and wealth factors came from fixtures. Their ledger authentication,
the hidden-amount aggregation rule and independent review remain open.
Both evidence disks hold `ct1-split-rate-proof-20261120`.

Local research commit `aa730cc9` replayed the November 19 protocol-10
ledger through block 767 from two validator archives. Linux and macOS ARM64
produced identical observations for 531 signed transactions and 614 rings.
Across the 360 payments, the median ring-member age was 24 blocks and the
90th percentile was 230. All 360 confirmed under protocol 10 and paid a
total of 0.084 BTH to transfer 1.68 BTH. Mapping the original domestic
tags into a single epoch origin and retaining their weights gives 186 BTH
in candidate CT1 base fees and 0.022598909952 BTH in rounded exit charges.
None of the recorded payment inputs could cover its original principal
and the projected fee. All 171 funding transactions could. This early
workload leaves longer-lived and independently operated wallets unmeasured.
Both disks hold the replay and verification in `ct1-parent-ledger-20261120`.

Choosing different inputs would still leave all 17,920 payments from the
November 6 and 19 runs unable to fund the proposed CT1 base. The November
6 wallets' largest individual output was 0.1969 BTH, including a history
of 13,626 lottery awards. The November 19 maximum was 0.0699 BTH. Since
every output was smaller than 0.25 BTH, any combination fell short of
the per-input base before paying the recipient. The two checks covered
54,074 participant outputs, including those later spent. The n1 and n5
validator databases in each fleet confirmed their amounts and spend heights.
The November 6 checkpoint used protocol 9 and closed with 100.62794 test
BTH across 64 wallets. The November 19 checkpoint used protocol 10 and
closed with 51.116. These funding denominations constrain what the runs
can establish about mainnet fee policy. Both disks retain the reports
and source at local commit `1ea8e9b6` in `ct1-wallet-input-budget-20261120`.

The November 6 controller spent 12,873 lottery awards alongside ordinary
funds. With the two recorded outputs held fixed, adding an award left the
proposed CT1 base unchanged on 12,866 payments. The other seven awards
totaled 0.00098 test BTH and would have added 1.75 BTH in base fees.
All 64 wallets paid more in fees than they received in awards. Their
balances started equal and closed with a Gini coefficient of 0.048471 at
block 5,722. The November 19 rehearsal closed at 0.004612 at its wallet
checkpoint and had received no awards. These are controller-managed
wallets. Local research revision `07a735e1` and the four validator
database checks are in `observed-wallet-distribution-20261121`.

Local research commit `e32c7c49` compared two funded model histories with
the November 6 wallet controller. Each age setting covered the same 226
scheduled payments. At a 10-block spending age, adding one award to an
ordinary payment returned 13.9 BTH in change across 139 payments with no
increase in fees. On the same inventories, the November controller found
funding for 208 payments and selected zero awards. At a 720-block spending
age it accepted one of the model's 127 mixed input pairs. The controller
requires 19 ordinary decoys in every permitted age window for each input.
The sparse model cannot calibrate award spending on the denser testnet
ledger. The histories and controller replay are in
`mixed-award-payments-20261121`.

Local research commit `5a0fc5c1` measured the cost of using the highest
origin factor in the full ring. Both test controllers recorded their wallets'
actual input selections. Repricing the same 17,920 payments using only those
selected inputs gave 1.411790143488 BTH in rounded exit charges. The proposed
full-ring rule gave 9.509762236416 BTH, with a higher charge on 17,037
payments. The proposed base added 8,970.75 BTH under either calculation.
The wallets actually transferred 83.512 test BTH and paid 4.1812 test BTH
in fees. The comparisons cover controlled wallets in the first issuance
epoch. Mainnet ownership patterns and an acceptable fee target remain open
on #1306. Evidence packet `ct1-observed-ring-cost-20261121` includes the
matching Linux and macOS results and the reconciliation to 89,600 receipts.

Local research commit `702f6c2a` tested how far a lower CT1 base fee could
bring those payments within the controllers' 0.001 test BTH signing cap.
At a zero base, 448 of the 17,200 November 6 campaign payments still exceed
the cap with the proposed two-bit rounding. Of those, 272 already exceed it
before rounding. All 360 November 19 rehearsal selections fit up to a base
unit of 0.000182891136 test BTH. One more picocredit puts two payments over
the cap. These are quotes for fixed historical inputs. A mainnet affordability
target remains open on #1306. Evidence packet `ct1-signing-limits-20261121`
contains the per-payment bounds and matching macOS and Linux results.

On November 20, local research commit `09704ffe` implemented the ordinary CT1
amount and memo record. Five runtimes each created a fresh output and recovered
all five outputs. The runs used macOS ARM64, WebAssembly in Chromium and Node,
an iOS simulator and an Android emulator on one workstation. An independent
JavaScript implementation using OpenSSL and Noble recovered the same five
amounts, blindings and binary memos. The native bridge test recovered a newly
generated order UUID using the bridge's existing memo reader. The evidence
packet is `ct1-output-opening-20261120`.

The prototype feeds the compressed ECDH point followed by the full ML-KEM
secret into HKDF. This choice and the wire format require independent review.
The deployed protocol still publishes amounts. Consumer integration, ledger
migration, production proof linkage and activation remain open.
[Opening codec](https://github.com/botho-project/botho/issues/1308) ·
[Consumers and migration](https://github.com/botho-project/botho/issues/1309) ·
[Activation rehearsal](https://github.com/botho-project/botho/issues/1310)

Local research commit `fb2801a6` spent ordinary encrypted outputs through the
protocol-10 split-rate proof. Each of four runtimes generated nine transfers
against a synthetic parent. The sender recovered the original signing key and
blinding. All 144 cross-runtime checks accepted the transfers at their expected
height and rejected them at the next height. The recipient opened every new
amount and memo. An independent calculation from the funding records matched
every fee and balance.

Median seconds for wallet generation plus local public verification are below.
Each cell covers three fresh sends with equal numbers of inputs and outputs.

| Runtime on one M3 Ultra | 1 input | 4 inputs | 16 inputs |
| --- | ---: | ---: | ---: |
| macOS ARM64 | 0.252 | 0.934 | 3.667 |
| iOS simulator | 0.261 | 0.966 | 3.773 |
| Chromium WebAssembly | 0.671 | 2.464 | 9.535 |
| Android ARM64 emulator | 1.378 | 5.958 | 19.256 |

Generation alone exceeded the five-second interval in every 16-input browser
trial and every 4- and 16-input Android emulator trial. This build therefore
misses the proposed exact-height deadline on those workloads. Each timing
excludes propagation, node admission and generator initialization. The funded
snapshot, repeated decoys and research transcript limit the result to the
prototype. Physical phones, accepted ledger state and network inclusion still
need qualification. The evidence packet is `ct1-wallet-proof-20261120`.
[Exact-height requirement](../design/ct-transaction-contract.md)

### Wallet proof timing with rehearsal output weights, November 20

On the same encrypted funding snapshot, local research commit `5249f855`
reduced the 16-input background-payment proof from 26,152 to 3,336
multipliers. Median warm generation plus local verification fell from
18.273 to 2.573 seconds on the Android emulator and from 9.675 to 1.625
seconds in Chromium. The two profiles produced identical fees and recipient
balances on every matched transfer.

All 614 inputs in the November 19 parent-state projection had positive
output capital below input capital. Commit `75afec0d` preserves the separate
integer floors for that case. macOS proved each projected charge against a
fresh research commitment to the recorded amount. The iOS simulator verified
all 614 saved proofs. A funded wallet fixture using the issuance and 95%
output weight observed at block 221 then generated 36 signed payments on
four runtimes. Each runtime verified every payment. Median warm generation
plus verification for 16 inputs was 1.345 seconds on macOS, 0.991 on the iOS
simulator, 2.520 in Chromium, and 4.183 on the Android emulator. The slowest
took 4.928 seconds. Ten further 16-input Android trials ranged from 1.035
to 1.279 seconds. Generator setup, network admission, block inclusion and
physical devices remain separate measurements. The historical rehearsal's
fee affordability and the protocol-10 campaign gates remain open.
The evidence packet is `ct1-public-ratio-20261120`.

### Spending received confidential payments, November 21 UTC

Signed local research commit `23aa78d4` replayed four consecutive 16-input
payments over 34 fixture blocks. The three recipients who spent their
payment each used all 16 output indices. Linux and macOS agreed on 99
output records, 64 spent inputs and all five balances. Each reopened the
other's LMDB copy. Interrupting a write before commit preserved the old
head. After a committed write lost its acknowledgment, resubmission left
the payment recorded exactly once. Disconnecting the second payment restored
the funds that its sender then spent on an alternate branch.

Chromium replayed 33 blocks and signed the fourth payment. Its 320 ring
entries all came from the three preceding payments. Their equal input
and output factors yielded the 4 BTH base fee. An independent reader
matched the signed fees and balances on both branches. This first-epoch
fixture uses one domestic origin and fixed issuance. Production consensus,
wallet synchronization and network inclusion remain open. The evidence
packet is `ct1-chained-payments-20261121`.

### Five-second confidential-payment inclusion, November 21 UTC

Thirty of 36 Chromium payments reached a separate native verifier and were
staged before the first five-second slot closed. The six that missed were
16-input transfers started 2.5 or 4.25 seconds after the slot announcement.
In each case the verifier committed an empty first block. The wallet checked
the new parent, signed again and reached the second slot. Four-input payments
started at 4.25 seconds made the first slot three times, with only 14–19 ms
to spare. When started immediately, the 16-input payments reached staging in
2.68–2.69 seconds with warmed browser generators and 3.41–3.45 seconds from
a fresh module load.

A separately built Linux reader reopened all 36 macOS databases and verified
the committed proofs. The final heads, spent inputs, fees and five wallet
balances matched independent checks. These one-payment trials ran on one
Apple M3 Ultra over loopback, using the inactive first-epoch fixture at
signed commit `e9c11744`. Production peer propagation, proposer load and
physical mobile signing remain unmeasured by this trial. The evidence packet
is `ct1-slot-inclusion-20261121`.

### Release compiler verification, November 21 UTC

The upstream workspace declared Rust 1.83, but 215 locked dependencies
require a newer compiler. The locked `serial_test` packages require
1.93.1. Signed local fix `6d0b70cc` declares that minimum, applies it
to the mobile crate and removes an unused nightly feature in the logger
macros. All 48 workspace packages passed `cargo check --all-targets` on
macOS ARM64 with 1.93.1 and with the release nightly.
On each compiler, 152 common and consensus tests passed and two were
ignored. All 49 workspace packages in the combined release tree at
`b3592f14` passed the same check on 1.93.1. The locked graphs matched their respective
parents.

The Linux ARM64 development build on 1.93.1 exported the November 19
testnet ledger at block 767. Restoring and re-exporting matched the archived
snapshot byte for byte, with 4,228 unspent outputs and 614 key images.
The browser signer and iOS simulator wallet passed cross-compilation checks.
The release workflow still uses `nightly-2026-06-09`. The commands, logs,
four Linux executables and receipts are in `mainnet-release-toolchain-20261121`.
[Compiler requirement issue](https://github.com/botho-project/botho/issues/1992)

### Linux release installation, November 20

The published v0.6.0 ARM64 node required `GLIBC_2.38` and failed to
start on the documented Ubuntu 22.04 faucet platform, which has glibc
2.35. The wallet and exchange scanner started there. All three started
on Ubuntu 24.04. Local release change `ed401f75` builds on Ubuntu 22.04
and starts each shipped Linux executable on that distribution before
upload. The ARM64 release builds at `ed401f75` and integrated candidate
`88f83bf8` each reopened the November 19 ledger and served its original
block 767 on clean Ubuntu 22.04 and 24.04 containers.
[Faucet platform](../../infra/faucet/README.md) · [Published release](https://github.com/botho-project/botho/releases/tag/v0.6.0)

Local change `29e9628f` verifies the three release checksums and runs
the node's version command on the destination before replacing the
executable. In a private systemd drill the seed kept its process, peer
identity and ledger through a missing release, an incomplete manifest,
a manifest from a different build and an unavailable unit. The seed
then ran the integrated candidate from its verified archive. The
faucet command restored the earlier release on the same ledger.
The hosted release workflow and public deployment remain open.
The package and receipts are in `x2-node-release-install-20261120`.

On November 20 the release installer reported success for a systemd unit
with no main process and for a seed still running the previous executable.
Local signed fix `ae4437d1` verifies the selected unit's running file
under the deployment lock. The private ARM64 systemd trial rejected both
cases. After correcting the unit, the seed ran `52c3483c`. Rolling the
faucet back to `03c1d8fa` recovered the same peer identity, tip at block
767 and signed payment at block 490. A full-system x86-64 Linux guest
also matched the candidate executable and both archived blocks. It used a
test unit manager. The cloud campaign and hosted review remain open.
Both evidence disks hold `x2-deployed-node-20261121`.

### Single-relay recovery, November 20

The previous recovery script stopped the service and deleted the SSH
login's ledger and wallet before checking the release download. Local
candidate `04016d87` verifies the release first, identifies the selected
unit's data directory, and archives its executable and state before the
replacement starts. A recorded consensus failure stops the operation.

In two private ARM64 systemd trials, a missing release and a checksum
mismatch left the original relay running at block 767. A failed service
start restored the old executable and state. On successful recovery the
relay kept its peer identity and matched an independent node's block-14
hash on the replacement test chain. A third process reopened the archived
ledger at its original block-767 hash. Verification could resume without
restarting the relay. The two sets of trial results and release hashes are
in `x2-relay-recovery-20261120`. The cloud validator rejoin and formal
72-hour campaign remain open.

### Seed discovery, November 20

Public DNS returned five hostname-based seed records for the testnet on
November 20 UTC. In an isolated Linux test of upstream `c9212bac`, a fresh
node synced through an explicit IP address. The same node reached zero
peers when given the seed’s hostname or a TXT directory served by its
configured resolver. The production swarm lacked DNS transport, and the TXT
lookup sent queries to a fixed public resolver.

Local patch `c5da5f43` uses the system resolver for both steps. The ARM64
build and the integrated x86-64 build at `6ff52d8e` each discovered three
testnet seeds by name and synced from genesis to the same block 3. With
one seed offline, fresh nodes reached the other two and synced to that
block. The x86-64 candidate also connected to three seeds on an isolated
mainnet genesis. Both builds retained direct IP connectivity when the
service account could not read its DNS configuration. All trials ran on
one physical host, with x86-64 under translation. The public mainnet seed
directory returned `NXDOMAIN`. Provisioning and geographic failover
verification remain open. The receipts are in `x2-dns-bootstrap-20261120`.

Running nodes exposed a second bootstrap problem. The two builds above
queried their seed directory once in 90 seconds, despite its 75-second
TTL. When the original seed stopped, the clients lost their last peer.
Local change `9762e454` refreshes the directory at expiry and retries a
newly listed seed while the old one is still connected. On ARM64, this
restored connectivity, but two clients stayed at genesis while connected
to a current seed. The same behavior occurred with replacement ledgers
at blocks 3 and 14. The periodic status check kept selecting a responsive
peer at genesis.

Local candidate `a0d6ec3c` and integrated candidate `08f55f45` rotate
that status request across eligible peers at the existing 30-second
interval. On both Linux architectures, four DNS clients each caught up
to block 3 in one trial and block 14 in another. Three clients in each
trial received status replies from both seeds while they were connected.
Each build passed 167 focused tests, including the recovered-peer case.
The 131 sync tests passed eight further times per build with fresh peer
IDs. After the last reachable seed stopped and the directory returned
`NXDOMAIN`, the recovery client in each trial learned a third seed
without restarting. The integrated x86-64 build also completed this
rotation on an isolated mainnet genesis with minting disabled. The
private resolver, per-peer replies and ledger hashes are recorded in
`x2-dns-rotation-20261120`. Public seed provisioning and a regional
failover exercise remain open.

### Testnet reset rehearsal, November 20

Five private ARM64 Linux VMs exercised the seed reset runbook at local
commit `de08598f`. All five reopened copies of their retired ledgers with
the old binary and returned the same block 330. After the reset they kept
their peer IDs, reported the new binary at `c11d6333` and protocol
`10.0.0`, and agreed on blocks 1 and 2 of the fresh testnet. The producer
exceeded the trial unit’s 30-second stop timeout. The operator preserved
its stop result and journal and verified its archived ledger before
starting the new binary. All five VMs powered off. The run used a retained
release package and a private time source on one physical machine.
The evidence is in `x2-seed-reset-20261120`.
[Reset runbook issue](https://github.com/botho-project/botho/issues/1917)

In a follow-up, the original producer received SIGTERM while building its
RandomX dataset. Systemd killed it after 30.092 seconds. Local patch
`4ab03ec8` lets minting workers stop between dataset chunks. The ARM64
producer and the integrated x86-64 candidate at `c5077cea` each stopped
in under 0.23 seconds with one or three workers during startup and again
after minting. In each trial, four unchanged validators agreed with the
restarted producer on block 331, and the producer reopened that block after
another restart. The full epoch-zero dataset matched the original byte for
byte on both architectures. Each trial used one local Linux VM, with
Rosetta for the x86-64 producer. The results and local source bundles are
in `x2-producer-shutdown-20261120`.

### First wallet payment from mainnet genesis, November 21 UTC

On a fresh, isolated mainnet-format chain at local release `52c3483c`,
the standalone wallet recovered two 50 BTH mint rewards at height 2.
It declined to spend them because the inputs were too young. At height 11
the oldest reward met the ten-block confirmation rule. The wallet showed
550 BTH and still declined the payment because it found zero of the 19
other outputs it needed within its age window. Both checks used the
release's normal timing.

With one distinct mint output per block and no previous transfers or
lottery payouts, the first possible ring for this wallet occurs at tip
height 201. Only the reward from height 1 can qualify there, in two of
the 21 windows the wallet can draw. Through height 200, even the most
favorable window provides at most 18 other outputs. These bounds follow
from compiling the release's integer age-window functions and enumerating
every reward and offset. [Wallet age-window policy](../../botho-wallet/src/decoy_selection.rs)

On a separate isolated chain with a one-second slot setting, the ordinary
producer stopped minting at height 203 with 10,150 BTH and an empty
mempool. Its RPC faucet was disabled. The producer still applied the
10,000 BTH pause associated with the faucet wallet. At the same tip the
standalone wallet formed a ring and submitted a 1 BTH transfer. The
pending payment woke the producer, which confirmed it at height 204.
The recipient recovered the full 1 BTH. The fee was 0.001031252138 BTH.
[Minting policy and pending payments](https://github.com/botho-project/botho/issues/386)

Signed local fix `bf8ff239`, based on genesis PR #2042, restricts the
high-balance minting pause to testnet. On an isolated mainnet-format ledger,
a producer starting with 10,050 BTH at block 587 minted 3 empty blocks.
Integrated release `12c857df` minted 3 empty blocks from the same checkpoint
with the default slot interval and zero peers. After the release node stopped
and reopened, its standalone wallet recovered 10,200 BTH at height 590.
The wallet built directly on #2042 could not discover its local mainnet node
on port 7101. The integrated release includes the earlier network-aware
discovery change `67bb494b`. The node runtime suite passed 96 tests each on
macOS ARM64 and Linux x86-64, and the separate testnet pause and expiry test
passed on macOS. Both evidence disks hold `mainnet-producer-balance-20261121`.

A second producer joined at height 206. At height 214 the recipient still
held 1 BTH and its wallet found two of the required 19 other outputs.
The last observed tip was 311. Docker Desktop stopped the guest after a
host log write ran out of space. The recipient's signing material and
post-payment ledger were in temporary memory. The surviving evidence
ends before an onward spend or a cold restore of that payment. An independent
Linux x86-64 peer had synchronized all 67 blocks of an earlier checkpoint
and reopened it offline. The native macOS ARM64 node later verified the
saved ledgers at 67 and 203. Two disks hold signed copies of the receipts
and checkpoints in `mainnet-first-wallet-payment-20261121`.

In a separate retry, the packaged macOS ARM64 producer reopened the Linux
checkpoint at 203 and minted two blocks for a new wallet. After removal of
the working directories, each of two disks supplied a closed ledger, an
encrypted wallet and an encrypted recovery phrase. On each disk, both the
restored wallet and a fresh wallet recovered from the phrase showed exactly
100 BTH at block 205. All four scans agreed on the receiving address. The
two restored nodes had zero peers and agreed on every block hash from 203
through 205. Both copies use the same separately held fixture decryption
key. The signed packet is `mainnet-wallet-cold-recovery-20261121`.

On a frozen copy of the same fork at 358, the release exchange scanner
and the later scanner at `396ba848` both advanced past the two hybrid
mint rewards without reporting them. The RPC uses index `4294967295`
in the mint receipt and zero to derive its one-time key. Signed local
fix `f918aa5b` recovered both 50 BTH outputs from the current watch-only
export and kept the mint transaction hash and original receipt index for
each event. The historical export returned no receipts for this wallet.
All 38 scanner tests passed on macOS ARM64. The six scanner configurations
replayed identically on both disks. The frozen ledger, source bundle and
receipts are in `mainnet-exchange-mint-receipts-20261121`.

The replacement wallet paid 1 BTH on the private fork at block 406.
At block 586 its recipient's sole output had 19 eligible age windows.
Each contained 20 other outputs. The recipient's 0.25 BTH onward
payment confirmed at block 587, with 0.7499 BTH in change and a
0.0001 BTH fee. Independent restores from both disks recovered all
four wallet balances, both inclusions and the same 383 block hashes
from 205 through 587. At block 596 the packaged and corrected exchange
scanners both reported the onward deposit at their default ten
confirmations on native Linux ARM64 and Rosetta-translated Linux x86-64.
Only the corrected scanner reported the two opening mint rewards.
The two signed copies of `mainnet-onward-wallet-20261121` each contain
62 checksummed files.

The release at `52c3483c` displayed two classical keys in `botho status`.
Its `wallet_getAddress` response also lacked the v2 address that merchants
need for deposits. Local fix `0fbe462b` returns the same address through
the RPC, offline status, `botho address` and address-file export. On a
private copy of the mainnet-format ledger, the node recovered the original
recipient's 0.25 BTH at block 587. The receiving address was 4,381 ASCII
bytes on that chain. The merchant example encoded a short HTTPS checkout
URL in a QR code, which an independent decoder opened to a page showing
the full address, amount and memo. An expired URL returned HTTP 404.
Linux x86-64 and macOS ARM64 agreed for the mainnet wallet, testnet wallet,
testnet faucet and a relay. Both evidence disks retain the signed source,
receipts and test totals in `node-receiving-address-20261121`.

The standalone wallet at `52c3483c` could not attach the order reference
shown at checkout. Local commit `62cad069` adds `send --memo` and shows
the reference with the final fee before confirmation. On the isolated
mainnet-format fork, the merchant guide issued a 0.125 BTH invoice using
the node's receiving address. Transaction
`5b8e161fb0503fd132def1ae3f077f507a4d1e46425f97defbb1f0d5346390af`
confirmed at block 588 and reached six confirmations at 593. The payer
spent 0.126031252522 BTH including the fee. The merchant balance rose
from 0.25 to 0.375 BTH. A local receipt verifier checked ownership and
decrypted the invoice reference from the 66-byte memo. The change output
carried no memo. Both independent ledger restores recovered the same
receipt and wallet balances. The macOS ARM64 and Linux x86-64 wallet suites
each passed 397 tests with three fixture-gated tests. All three also passed
with fixtures enabled on macOS. The signed `standalone-checkout-20261121`
packet verified on both disks.

At 14:51 UTC on November 21, the campaign source check found PR #2038's
protocol-10 harness absent from upstream `main` at `c9212bac`. Its x-series
plan requested protocol 6. All 906 tests passed on the draft's `21bee084`
revision on macOS ARM64. Oregon EC2 reported zero running or pending
qualification hosts and none of the six November 19 instances or volumes.

### Mainnet genesis verification, November 19

**Release blocker on `c9212bac`.** The Linux x86-64 and ARM64 nodes both
reported `botho-mainnet` while serving the testnet genesis hash on a fresh
ledger. Reopening the ledger reproduced the mismatch on both architectures.
The node and offline CLI commands called the storage constructor that
defaults to testnet. The testnet rehearsal uses that genesis as intended.

The release header specifies mainnet genesis
`34ccd72482b8bc48d294951a1644062e96f67db9f726ebe63b59f08f910cb09b`
and testnet genesis
`9ba39a7a724ce1c954d9cbf9b83c019e898a5129ef5f485c0488a3fad6d396df`.
A separate Python encoding reproduced both SHA-256 hashes from the
164-byte header. The operator archive `x2-release-genesis-20261119`
contains the eight RPC observations, selected binaries' hashes and the
independent comparison. All processes ran with zero peers and minting disabled.
[Genesis header and hashing](../../botho/src/block.rs)

Local correction `9e9113e3` selects the configured network and verifies the
stored genesis before committing changes to an existing ledger. On Linux
x86-64 and ARM64, fresh starts, restarts and genesis-only snapshot restores
matched the expected hash for both networks. Each binary also opened and
restored a snapshot from the preceding 360-payment testnet rehearsal at
height 1,209. Both restores matched the full recorded tip hash. The ARM64
node library passed 1,770 tests with 15 ignored. The local native release
candidate at `52c3483c` includes the correction. On November 21 the signed
fix entered upstream review as a draft against `main`. Follow-up
`c13f1ddd` records the ledger file's new checksum in the CT source
inventory. The tracked fee-floor functions match the upstream source.
All five qualification PRs applied cleanly together in a local checkout.
The resulting tree at `6e9ffb8a` passed the nine CT vector tests and the
all-features dependency check. The Linux workspace build on the public genesis head passed on November 21
at 22:46 UTC. GitHub reported 25 passing checks and 10 skipped. Its only
failing check was `cargo deny`, with the three dependency findings covered
by #2040 and #2041.
[Mainnet genesis PR #2042](https://github.com/botho-project/botho/pull/2042)

On November 21 UTC the corrected ARM64 and x86-64 Linux CLIs refused a
legacy mainnet directory created by `c9212bac`. Failed startup, status
and export left its LMDB file byte-identical. Reopening a disposable copy
as testnet recovered the original snapshot. Both also rejected a testnet
checkpoint at block 1,209 on a fresh mainnet ledger and restored it on
testnet with the recorded tip.

The local release workflow at `dce79e2f` now checks both genesis hashes
on the packaged node. In control archives with the integrated wallet and
scanner, both original Linux nodes passed the preceding package check and
failed the new one on the mainnet hash. The integrated
release passed on Linux ARM64, translated Linux x86-64 and macOS ARM64.
Windows and native Intel macOS still need execution. The source bundles and
receipts are in `mainnet-genesis-upgrade-20261121`.

The same release check accepted three privately staged archives whose node
revision differed from the selected release. Both builds reported 0.6.0.
Signed local commit `6aee5800` checks the packaged node's own Git revision
on the restored block-8 testnet ledger. It accepted five matching selections
and rejected all three mismatches across Ubuntu 22.04 ARM64, translated
Ubuntu 22.04 x86-64 and native macOS ARM64. A replay using the second
disk's archives reproduced all eight outcomes. Both disks retain the
signed packet `release-node-identity-20261121`. Windows, native Intel macOS
and upstream review remain open.

The November 20 recovery drill found a separate snapshot publication defect.
While an operator exported a private mainnet ledger at genesis, a second
process installed a valid checkpoint at height 4. Both Linux packages at
`52c3483c` printed the genesis hash and wrote block 4. Restoring the file
with the printed hash failed. On the testnet ledger at height 816, an I/O
error or termination during replacement reduced a previously valid
5,309,496-byte snapshot to 65,536 bytes.

Local review revision `e643f879` and integrated revision `cdbf3e26`
write to a temporary file and publish it by rename. The CLI reports the
height and hash from the snapshot it published. Both integrated Linux
packages restored with the printed hash while another process advanced
the ledger. Both retained the complete height-816 file after an I/O error
and after the writer was terminated. Termination left a temporary file
beside the published snapshot. In concurrent exports, two writers on each
architecture replaced one pathname 30 times. Readers observed only complete
snapshots and each final file restored.

Two builds per Linux architecture reproduced the node, wallet, scanner
and compressed release archive. Twelve restores across ARM64 and x86-64
covered the private mainnet checkpoint at height 4 and testnet checkpoint
at height 816, including restores by the preceding release. All twelve
re-exported identical snapshot bytes. The runs shared one workstation,
with Linux x86-64 under translation. Evidence is in
`mainnet-snapshot-publication-20261120`.

On November 21 UTC the rehearsal node at `c9212bac` returned success from
`botho snapshot info` after reporting a commitment mismatch. The input
was a damaged copy of the November 19 block-767 snapshot. Signed local
revision `3aa75f14` returns a failing exit status on that file and on a
damaged copy of the private mainnet-format block-4 snapshot. Intact copies
passed inspection on Linux ARM64 and translated x86-64. The snapshot
publication candidate restored both intact backups with their recorded
tip hashes and re-exported identical bytes. The receipts are in
`x2-snapshot-inspection-20261121`.

The standalone wallet at `d8f2a068` could generate the correct receive address
for each network, but its balance command could not reach a local node on either
network's default port. Local wallet commit `67bb494b` found the corrected node
on port 7101 for mainnet and 17101 for testnet. On Linux ARM64 and emulated
x86-64, an encrypted wallet from the preceding candidate recovered 0.796200 test
BTH at block 1,209. The same recovery phrase showed zero on an isolated mainnet
genesis. Each scan sent requests only to the selected node. Both platforms also
reached a testnet node configured on legacy port 8545. The operator archive
`x2-wallet-network-defaults-20261119` contains the observations for both builds.

Local qualification commit `d3578276` combines the node and wallet fixes.
On Linux ARM64 and emulated x86-64, each build opened its own copy of the
same testnet ledger at height 1,209. Two restored wallets sent 0.02 test BTH
and returned 0.005. Each transfer cost 0.0001 test BTH. The closing balances
were 0.781100 and 0.805400 test BTH on both forks. Each architecture reopened
the other architecture's ledger with minting disabled and verified the full
tip hash, both inclusion blocks, fees and balances. The ARM64 fork ended at
height 1,213 and the x86-64 fork at 1,217. The operator archive
`x2-integrated-release-20261119` holds both ledger copies and their receipts.

All 15 node tests skipped by the default ARM64 run were exercised separately.
Fourteen passed at `d3578276`, including the 720-block wallet maturity check
and a snapshot with 1.1 million unspent outputs and 10.5 million key images.
The remaining snapshot benchmark gave its payout records the wrong creating
block. Test-only commit `78a726b9` constructs the 1,000 payouts through
the ledger writer. The corrected benchmark restored all 101,000 outputs and
verified the tip and payout count. The operator archive
`x2-release-extended-node-20261119` contains the original and corrected runs.

Local candidate `6ec160a3` backed up both archived payment forks while their
nodes were minting. The ARM64 copy captured height 1,214 and the x86-64 copy
captured height 1,218. Each restored on the opposite architecture with the
same tip hash, both payment receipts and both wallet balances. The ARM64
operator script also uploaded and re-downloaded its archive through a local
S3 emulator, then verified the stored object again with `--verify-only`.
Both builds restored the isolated mainnet genesis with a zero wallet balance.
The operator archive is `x2-integrated-ledger-backup-20261119`.

The Linux ARM64 release package at `07117118` reproduced an exchange
scanner defect on the archived testnet fork. The scanner warned about a
missing ML-KEM key and advanced through block 1,213 with zero deposits.
Its library, supplied with the matching key, recovered the 0.02 test BTH
receipt at block 1,210 and 0.0149 of change at block 1,213. The shipped
CLI configuration had no field for the key. The records are in
`x2-packaged-release-20261119/linux-aarch64/runtime.json`.

Two builds of `07117118` in separate checkouts reproduced all three
shipped executables and the compressed archive on Linux ARM64, Linux
x86-64, macOS ARM64 and macOS x86-64. The Linux packages and the macOS
ARM64 package also reopened their archived payment ledgers, verified two
transactions and backed up the testnet and isolated mainnet-format ledgers.
Intel macOS execution and Windows MSVC packaging remain open.

Local correction `eaeffc47` adds a watch-only export to the standalone
wallet. On Linux ARM64 and x86-64 the packaged exchange scanner recovered
the two historical outputs and credited a fresh 0.02 test BTH transfer to
customer subaddress 7. Restarting the scanner preserved the three credits.
Missing keys and a wrong-network endpoint each left the checkpoint intact.

**Standalone customer recovery.** On `eaeffc47`, the Linux ARM64 and
x86-64 owner wallets each reopened the other platform’s ledger and
displayed 0.8054 test BTH. Their default-and-change lookup missed a
confirmed 0.02 test BTH deposit to customer address 7, at block 1,214
on the ARM64 fork and block 1,218 on the x86-64 fork. The operator
archive `x2-watch-only-scanner-20261119` retains both ledgers.

Local candidate `eef5cb65` restored the full 0.8254 test BTH from the
mnemonic on both original tips using the packaged wallet’s `balance`
and `sync` commands. Restricting the configured range to address 8
reproduced 0.8054. Switching the range to address 7 recovered 0.8254.
The exported scanner configuration matched each range. Two clean builds on each of four targets reproduced all three packaged
executables and their compressed archive on Linux ARM64, Linux x86-64,
macOS ARM64 and macOS x86-64. The Linux archives also matched the packages
used in the customer recovery tests. On Apple Silicon, the packaged node reopened both original Linux
ledgers. A freshly restored wallet displayed 0.8254 on both, and the
packaged exchange scanner credited the same customer outpoint once per
ledger. The archived native results are in
`x2-owner-release-packages-20261119/macos-aarch64/restore.json`.
Each Linux platform also spent the exact 0.02 customer output from the
other platform’s ledger in a single-input transaction. Both private forks
confirmed at height 1,392. After a fresh restore, the recipient held 0.01
test BTH and the owner held 0.8153 after the 0.0001 fee. A separate
Apple Silicon ledger reader verified the actual transaction bodies and
their key images. The receipts are in
`x2-owner-subaddress-recovery-20261119`.

On a private descendant of the x86-64 ledger, the native Apple Silicon
wallet made 11 ordinary payments using automatic input selection. The
payment at block 1,412 spent the original customer outpoint. Its public
key image matched the one recovered independently on Linux. The fresh
owner balance was 0.14464 test BTH and the recipient balance was 0.6797.
Two lottery credits totaling 0.00004 test BTH accounted for the difference
from principal and fees alone. The public receipts and ledger are in the
same archive’s `macos-aarch64/payment.json` and `ordinary-spends.mdb.gz`.

The exact-input test also exposed a separate recipient-address issue in the
Rust wallet library. A test destination constructed with
`WalletKeys::pq_public_address()` received a confirmed 0.01 test BTH on
each fork, but its freshly restored stock wallet displayed zero. Both
sending wallets recovered their 0.0099 change and reconciled to 0.8153
after the 0.0001 fee. The alternate address uses different classical keys
from the address the standalone CLI publishes. The two public ledger
copies and receipts are in the `noncanonical-helper` directories of
`x2-owner-subaddress-recovery-20261119`.

Local candidate `03c1d8fa` makes the Rust helpers return the same address
as the CLI. A wallet restored from the original phrase also scans the
historical address family. Two fresh private testnet deposits of 0.01 test
BTH went to addresses generated by the preceding release, at indices 0
and 7. On each archived ledger the old wallet showed 0.79032 test BTH.
The corrected Linux CLI on the other architecture showed 0.80032. With
the customer range restricted to index 6, the default deposit remained
visible and the index-7 deposit was excluded.

The restored x86-64 wallet spent the historical default deposit in block
1,427. The restored ARM64 wallet spent the index-7 deposit in block 1,432.
Each transaction used that deposit as its only input, sent 0.005 test BTH,
paid a 0.0001 fee and returned 0.0049 in change. Both owner balances
reconciled to 0.79522 test BTH on a fresh restore. A separate native
ledger reader verified each transaction and its spent key image in the
confirmed block. The original ledgers, package hashes and receipts are in
`x2-alternate-address-recovery-20261119`.

Two clean checkouts of `03c1d8fa` on one workstation produced identical
node, wallet, scanner and archive bytes for Linux ARM64, Linux x86-64,
macOS ARM64 and macOS x86-64. Both Linux archives matched the ones used
for the historical-deposit spends. The three executables launched on
Ubuntu 24.04 ARM64 and Ubuntu 22.04 x86-64. On each, the packaged node
opened the opposite architecture's confirmed-spend ledger and verified
its backup at the same height and block hash. The x86-64 Linux checks ran
under translation. Inspection confirmed the Intel macOS binary's architecture.
The Apple Silicon host rejected execution with `Bad CPU type in executable`.
The Windows MSVC build stopped in the C dependency `ring` because the target
runtime headers were absent.
The package hashes, platform checks and Windows compiler log are in
`x2-canonical-wallet-packages-20261119`.

On November 21 UTC, a local wallet test interrupted an update after 64
bytes. The previous implementation left 64 of the original 627 bytes.
Signed wallet fix `95cfa59e` preserved the complete encrypted file and
allowed only the first of two concurrent CLI initializations to create
the wallet. All 169 wallet library tests with ledger fixtures passed on
macOS and Linux ARM64. The wallet file and page-lock modules compiled to
Windows x86-64 MSVC object code. Native Windows execution of the file
permission tests and CLI remains open. The comparison, CLI receipts and
source bundle are in `mainnet-wallet-publication-20261121`.

On private copies of the recovered testnet ledgers, the previous node
at `c9212bac` confirmed a new 0.005 test BTH payment on each Linux
architecture. The candidate reopened the same ledgers at blocks 1,428
(x86-64) and 1,433 (ARM64). Fresh wallet restores reconciled both payments
and fees. An independent ledger reader checked the new transactions and
the earlier historical spends against the physical backups. The x86-64
rollback used the same binary deployed on the rehearsal fleet.

The native Apple Silicon wallet restored both historical deposits. On
each private ledger it confirmed six ordinary payments using automatic
input selection. The sixth payment spent the historical default deposit
at block 1,436 and the customer-index-7 deposit at block 1,440 on the
respective forks. The packaged exchange scanner credited all twelve
transfers once. Fees, lottery awards and both wallets' balances reconciled.
An earlier trial confirmed five payments, then waited for enough similarly
aged ring members to consolidate the remaining coins. The completed trials
used a 0.0099 test BTH transfer at that point. The archive preserves the
earlier ledger as well as both completed trials.

On both Linux targets, `eef5cb65` opened a mainnet-format genesis backup
written by `03c1d8fa`. The candidate then opened a backup written by
`eef5cb65`. Every start had zero peers and minting disabled. Both packages
rejected verification of the same backup as testnet. This cold restore
covers block zero. The payment rollback above covers later testnet blocks.

On November 20, the backup script at `c11d6333` captured a running private
chain with mainnet genesis at block 4. The Linux ARM64 and x86-64 release
nodes each downloaded the archive and opened it with peers disconnected.
The restored owner wallet read 200 BTH from each node, matching four mint
rewards of 50 BTH. Each node then connected to the producer, caught up to
block 7 and reopened offline with the same tip hash. Both release binaries
also refused the archived ledger when started in testnet verification mode.

The trial used one Apple Silicon workstation, x86-64 translation and a
local S3-compatible store. The snapshot contained no ordinary transfers.
The archive, packages, receipts and replay commands are in the operator
archive `mainnet-populated-restore-20261120`.

In a separate Debian ARM64 VM, the installed backup service at `c11d6333`
failed to start when `/var/lib/botho` was absent. When pointed at the
packaged seed's ledger under `/home/ubuntu`, its systemd settings hid the
database. Local fix `9549dc7e` mounts the selected ledger into the service.
The timer triggered a verified backup while the mainnet-format seed stayed
online. Restoring that backup and rolling back to the preserved database
each returned the original peer identity and block-4 tip.

The stock testnet seed also stayed online while the service backed up its
block-1,205 ledger. An independent reader found all 360 rehearsal payments
at their recorded heights and fees and matched the spend heights of all
527 inputs in the downloaded archive. The VM used loopback object storage.
The seven downloaded archives, service journal, signed fix and replay are
in `seed-backup-service-20261120`.

On November 20, configuring backup alarms for a second seed in the same
simulated AWS Region replaced all four alarms for the first seed. Local fix
`b8c969cc` created four alarms per seed and preserved each seed's metric
identity across setup retries. Changing one seed's SNS topic and size floor
left the other seed's alarms intact. During a failed upload on one seed,
its backup service reported failure while the other reported success. The
retry produced a verified block-4 archive. The second seed's archive
reopened at block 1,205 with all 360 testnet payments at their recorded
heights and fees.

The two service configurations ran in one isolated Linux VM with a local
AWS emulator. The operator packet `seed-backup-alarms-20261120` includes
the alarm definitions, metric readbacks and a replay of the 26-hour rule.
Managed CloudWatch state transitions and SNS delivery remain open.

Local backup revision `bc468555` recovered a retained S3 object version
after a later upload and delete marker hid the original ledger. The seed
served its genesis ledger while the operator verified the archive. After
activation and restart it served all five original block hashes with the
same peer ID. Rollback restored the genesis ledger. The trial used a
network-isolated VM and a loopback S3 emulator. The Linux ARM64 and x86-64
release binaries verified the captured bytes. Two disks retain the signed
source and receipts in `seed-version-restore-20261120`.

On `03c1d8fa`, the standard exchange scanner advanced beyond both deposits
issued through the historical Rust helper without crediting them. Local
wallet commit `17e99e37` adds `export-scanner --historical-pq` for exchanges
that issued those addresses. The export gives the historical scanner its
own watch-only keys and checkpoint. Exchanges can keep issuing addresses
through the regular scanner while monitoring previously issued addresses.

On Linux x86-64, the historical scanner credited the 0.01 test BTH output
at block 1,215 to index 0. On Linux ARM64 it credited the separate output
at block 1,219 to index 7. Each address matched the original helper's
output. On each ledger the regular scanner recorded 52 credits, including
all 40 original grants to the wallet. The two scanners reported distinct
outputs and resumed without duplicate credits. The historical scanner
rejected the regular checkpoint. The Linux scanner executables
matched the previous release byte for byte. The test used private ledger
copies and translated Linux x86-64. The archive is
`x2-exchange-historical-receipts-20261119`.

### November 20 lottery payout spending

The Linux ARM64 and x86-64 packages at signed local candidate `52c3483c`
each recovered all four V2 awards from the saved block 1,217 payment.
Wallets 13, 10, 3 and 63 each received 0.006 test BTH. Together with the
sender and recipient, their six balance changes account for the full 0.030
fee, including 0.006 burned.

Two private ledger copies started at block 1,377. On ARM64 the four
winners spent their awards first. On x86-64 they spent their original
winning outputs first. Each remaining output was still spendable after
its counterpart confirmed. Each fork confirmed eight payments across
blocks 1,378 and 1,379, with 0.020 test BTH delivered and 0.0008 in fees.

The opposite Linux build verified the signed payments and reconciled
all five closing wallet balances on each fork. The recipient also won
0.000080 test BTH on the ARM64-written fork. A separate reader verified
the eight spend heights directly in each closing database. Two disks
retain the signed transactions and physical ledgers in
`mainnet-lottery-spend-20261120`. Both builds ran on one workstation
with Linux x86-64 under translation. Physical-device wallet acceptance
and independent review of the payout construction remain open.

### Watch-only exchange lottery receipts, November 21 UTC

The ARM64 and x86-64 exchange scanners at `52c3483c` found all four original
winning outputs from the block 1,217 rehearsal. The ordinary scan advanced past
the block with zero awards. The standalone wallets had recorded four independently
spendable awards of 0.006 test BTH each.

Local scanner candidate `396ba848` adds a dedicated payout scan with its own
checkpoint. Both Linux builds reported all four awards to the same owners,
with the same outpoints and amounts as the archived signer. Each also reported
the ordinary transfer and change through the existing deposit command. A scan
requiring ten confirmations deferred the awards at the paying block. After the
scanner reopened against the other architecture's descendant ledger, it reported
the awards with 163 confirmations. Four failed webhook acknowledgments left the
checkpoint intact. Retrying delivered the same award outpoint.

In a separate test on each architecture, an isolated scanner received only
delegated viewing credentials from the owner wallet. It identified wallet 13's
award and resumed without repeating it. All 37 scanner tests passed on Linux
ARM64, translated Linux x86-64 and macOS ARM64. The runs used one workstation
and a trusted testnet node. The branch awaits upstream review. The evidence
packet is `exchange-lottery-receipts-20261121`.

### November 18 wallet checks

The native stress signer at `f029e751` recovered a V2 lottery award through RPC. The ledger accepted separate spends of the award and its winning source after the 720-block maturity period. Node-wallet tests also covered repeated and nested awards. Five compiled-WASM fixture tests covered payout discovery and spending.
[Native RPC round trip](../../botho-wallet/tests/stress_node.rs) · [Node wallet](../../botho/src/ledger/store/v2/wallet/tests.rs) · [WASM payout fixtures](../../web/packages/wasm-signer/test/lottery-v2-wasm.test.ts)

The wallet and test harness at local commit `ef396eec` ran against an isolated protocol-10 node built from `3ddd3445`. Two independent Chrome profiles exchanged payments. On a fresh ledger, block 35 confirmed the 1 test BTH payment. After two three-second waits requested by the node, block 41 confirmed the 0.25 return payment. The ledger recorded 0.7499 in change and a 0.0001 fee, and the recipient wallet displayed 0.7499. A separate run from a funded checkpoint also reconciled both payments.
[Browser payment flow](../../web/e2e/tests/fullstack/send.spec.ts)

The standalone mobile bridge initially failed to generate a receiving address. Local commit `5ff77b0c` includes the post-quantum public keys in its build. All 29 standalone bridge tests passed. On a separate local node, its faucet funded a newly created wallet at height 76. At height 77 a second wallet received the full 333,333,333,333 picocredits sent. The following simulator run tested iOS integration.
[Mobile payment flow](../../mobile/rust-bridge/tests/live_testnet_e2e.rs) · [Device integration](../../mobile/NATIVE_INTEGRATION.md)

On local branch `qualification/ios-wallet-device` at `1365a4fb`, the Expo release app opened its setup screen on an iPhone 17 simulator. The Swift wallet and a copy of the release app with a JavaScript test entry each restored a wallet, took a one-test-BTH faucet grant and sent 333,333,333,333 picocredits. The recipient, the transaction RPC and the containing block agreed on both payments at heights 71 and 83. Each cost 100,000,000 picocredits. The Expo bridge also rejected a one-picocredit fee cap and an amount above the unsigned 64-bit limit. The Rust library built for both arm64 device and simulator targets. Physical iPhone and Android payment checks and independent wallet review remain open.

On November 19 the Android release app at local commit `a2175136` ran on an
ARM64 Android 16 emulator. Its first build returned an unlocked wallet to
setup after phrase backup. The corrected build opened the balance screen.
The ordinary Send screen transferred 0.250000 test BTH on a private protocol-10
ledger at block 132. The transaction paid exactly the user's 0.000100 BTH fee
cap. After restart, the recipient imported its phrase and recovered the same v2
address, balance and receive entry. The R8-minified build at `26e6b4d0`
repeated the recovery.

A separate JavaScript test entry sent 333,333,333,333 picocredits at block 59
and rejected a one-picocredit fee cap and an overflowing amount. The ARM64
payment build and the normal ARM64 app had identical DEX and native libraries.
The universal APK included four Android ABIs. The tests used local debug
signing and a preselected loopback node. Android's node picker did not verify
that plain-HTTP endpoint. Physical-device payments and distribution signing
remain open. The APKs, public ledger responses and independent checks are
in `android-wallet-20261119`.

On November 21 the minified Android wallet at `6dbdfa90` sent 0.25 test
BTH on an Android 16 ARM64 emulator with 16 KiB pages and compatibility
mode disabled. The packaged protocol-10 node at `52c3483c` confirmed it
in block 49 with a 0.0001 fee. An independent reader found the same
transaction in the closed ledger. After clearing app data, the minified
and universal APKs each recovered the recipient's full address, balance
and receive entry. On a second 16 KiB emulator, the Kotlin fee fixture
at `d68a4555` settled two 0.2 test BTH payments with rising and falling
quotes. Both balances reconciled in each run. The devices used local
signing keys and isolated testnet nodes. The receipts, ledger and
reproduction instructions are in `android-16k-wallet-20261121`.

On November 19, local commit `2b87cb14` moved the mobile node picker's
health check off the wallet's active connection. The Android and iOS
release apps each opened the picker with two preconfigured local endpoints.
After the operator dismissed the picker during a pending health check, the
original endpoint handled the next faucet request. The second endpoint
received only public status requests until the operator selected it. Both
apps kept that selection across a process restart. Android submitted a
0.25 test BTH payment through the newly selected endpoint. Block 64
confirmed it with a 0.0001 test BTH fee, and the restored recipient displayed
the credit. The apps ran on an emulator and a simulator against one isolated
protocol-10 ledger. The RPC trace, release builds and offline verification
are in `mobile-node-selection-20261119`.

On November 19, both published wallet endpoints, `seed.botho.io` and
`faucet.botho.io`, advertised protocol 8.0.0. Their identities and chain
queries agreed on block 202, timestamped November 4 at 00:09:37 UTC.
Both endpoints reported the same tip again more than six minutes after the
first identity check. The wallet candidate expects protocol 10. Public
protocol-10 wallet acceptance remains open.

Local commit `6dbdfa90` accepts a complete RPC URL in the mobile node picker
and preserves a seed's role when its identity is verified again. The minified
Android app displayed the published faucet's peer ID and protocol warning,
saved the entry after confirmation and kept its previous node selected
across restart. On an iPhone simulator the release app enrolled a private
protocol-10 node, showed its peer ID and node ID, and resumed scanning
through it after explicit selection and restart. The two device runs, public
block responses and offline checks are in `mobile-node-enrollment-20261119`.

### November 19 browser and native wallet recovery

On the restored 360-payment rehearsal ledger, the standalone wallet
CLI initially displayed 0.905960 for a wallet holding 0.790500 test BTH.
The excess equaled its ten spent inputs. After a full sync, reopening the
wallet showed zero because the stored height had no corresponding output
inventory. Local commit `ec8f21f0` reconstructs the unspent inventory and
displays the amount in BTH. The updated CLI on Linux ARM64 and x86-64
returned 0.790500 BTH on restore, full sync and reopen against the original
node binary for each architecture.

With the updated ARM64 node, the CLI recovered all 64 closing balances.
The node recorded 66 balance scans, zero wallet-specific key-image queries
and zero submissions. The public per-block spend data matched all 697 input
images from the 171 funding batches and 360 payments. That revision,
`ec8f21f0`, scanned from genesis for each CLI balance check. The results
are in `x2-postpayment-recovery-20261119/verification.json`.

Local wallet commit `66cab3a7` saves the confirmed outputs and block hash
in an encrypted checkpoint and refreshes pending spends when the wallet
opens. Before the first payment, participant 2 held 0.800000 test BTH at
height 1,067. After a non-minting relay synced 142 blocks from its peer,
the CLI read two pages of new outputs and returned 0.790500 test BTH.
A full rescan read 13 pages and returned the same balance. Reopening at
the same tip read zero output pages. A damaged checkpoint rebuilt from
the ledger, and returning to the earlier ledger restored the opening balance.

All 64 wallets matched the controller on cold scan and reopen, totaling
51.15042 test BTH. The 64 cold checks read 832 output pages. The 64 reopens
read zero, and each checked the mempool. Median CLI time on the local ARM64
relay was 1.744 seconds cold and 0.159 seconds on reopen. The older x86-64
fleet binary also returned the correct balance for participant 2. The
replay and build pins are in `x2-wallet-incremental-20261119/verification.json`
and `build.json` in the same directory. The native wallet and the rehearsal
transaction generator use separate scan paths. The rehearsal cadence
result still applies.

In a separate wallet test, the Linux x86-64 node from the memory qualification
ran a single test validator with zero peers. On the candidate web wallet, a
fresh Chrome profile lost the import form when its first service worker took
control. Local wallet branch `qualification/x2-browser-wallet-launch` applies
the first-install fix and the node-directed wait handling to `c9212bac`.
Two Chrome profiles on web build `bf88a46a` exchanged 1 test BTH at height
100 and returned 0.25 at height 106. On the return payment, the test
driver waited the 27 seconds shown by the wallet before retrying the
send action. Both transaction hashes, fees
and output amounts matched the ledger. A third Chrome profile restored the
recipient from its 12-word phrase and displayed the same 0.7499 test BTH.
An offline rebuild reproduced the browser signer and its JavaScript bindings
byte for byte.

The native signer at `c9212bac` rejected the browser's 12-word phrase.
Local wallet commit `69cfcfe3` accepts checksum-valid 12- and 24-word
imports. On a cold copy of the ledger at height 124, the Linux ARM64 and
x86-64 signers recovered the same address and both recipient outputs. The ledger marked
the 1 test BTH output spent and the 0.7499 change output unspent. The
native CLI on both architectures imported, encrypted, reopened and exported
both phrase lengths. All 411 web tests in the wallet and adapter suites
passed. At test commit `601b4299`, Linux ARM64 release and macOS ARM64
debug builds each passed 310 native tests, with three ignored. The
operator archive is `x2-browser-linux-20261119`.

### Standalone wallet payment confirmation, November 20

The standalone CLI on `c9212bac` includes the signed transaction in a fee
request before displaying the confirmation prompt. Local fix `ce079358`
removes the signatures and both key images from each input in the pricing
copy. It preserves the encoded size and all fields the node uses to price
the payment. The wallet submits the original transaction after approval.
[Wallet issue #2024](https://github.com/botho-project/botho/issues/2024)

On integrated candidate `6899fa42`, the Linux ARM64 and translated Linux
x86-64 wallets each requested a quote for a two-input 0.02 test BTH
payment on a private ledger. Declining left both balances unchanged and
produced zero submissions. Approving produced one payment at the displayed
0.0001 test BTH fee. Both wallets reconciled their closing balances after
the node reopened its ledger. In a separate ARM64 trial, a controlled
fee increase caused the CLI to request two quotes before each decision.
All four requests withheld the signatures and key images. The approved
payment confirmed at the displayed 0.0002 test BTH fee.

Two verified copies retain the patch and receipts in
`x2-wallet-confirmation-20261120`. Each integrated target passed 328 wallet
library and binary tests and 58 integration tests. The check for spend
authorization also passed with default features disabled. Upstream review
of the confirmation fix remains open.

### Standalone wallet fee retries, November 20

Local patch `d8f1399b`, integrated at `c51b3bc0`, keeps each input's
complete ordered ring when the node asks the wallet to raise the fee.
A private test on the restored rehearsal ledger increased the quoted fee
on a 0.02 test BTH payment. At a fee of 0.0002 test BTH the wallet
funded the difference from change and retained both rings. At 0.03 test
BTH it needed a third input. The wallet kept both original rings in
order and appended one ring. Both the destination and change addresses
kept their original one-time keys and post-quantum ciphertexts in each
case. The observer retained digests of the encoded rings and outputs.

The Linux ARM64 and x86-64 releases covered both declining and approving
each fee. The four approved payments confirmed at the displayed fees. All
four declines preserved both balances. Both wallets recovered the expected
balances after each ledger reopened. The x86-64 binary ran under translation.
Each target passed 332 wallet library and binary checks, 58 integration
tests and both fee-retry regressions with default features disabled. Two
verified copies retain the builds and receipts in
`x2-wallet-pricing-rings-20261120`. The browser and mobile wallets have
separate fee-retry paths. Those changes and upstream review of the
standalone wallet remain open.
[Wallet privacy issue 2025](https://github.com/botho-project/botho/issues/2025)

### Browser and mobile fee consent, November 20

The shared browser, Snap and mobile signer at `75370bfb` checks the fee
including dust before signing. A payment over the user's ceiling returns
the exact fee for approval. Within the ceiling, the client quotes a copy
with cleared signatures and key images, then retains the signed payment
for submission. The mobile candidate carries this change at `b27fa787`
on its previously qualified wallet-creation and node-selection fixes.

On a private protocol-10 ledger, a fresh mobile wallet received 1 test
BTH and paid a fresh Chromium wallet at block 45. The browser returned
the balance after its fee at block 57. The wallets initially declined
fees of 100,000,123 and 100,000,321 picocredits. Neither decline produced
a pricing request or a submission. Each approval produced one redacted
quote and one confirmed payment at that exact fee. The final mobile
balance was 0.999799999556 test BTH and the browser held zero. The mobile
API ran on macOS ARM64. Both evidence disks retain the receipts and
binaries in `x2-client-fee-consent-20261120`.

The Android ARM64 and iOS simulator ARM64 release libraries both export
the fee-capped send method. The candidate passed 76 native checks, 230
WebAssembly and web-wallet tests, and 119 Snap tests. The Snap bundle
matches the checksum committed in the candidate manifest at `4a409ce6`.
The formal 72-hour run and the browser and mobile ring-selection work
remain open.

### Browser and Snap fee retries, November 20

The browser and MetaMask Snap now retain the original ordered input rings
and recipient keys while the user considers a higher fee. For a fixed
payment, the signer preserves the recipient amount and funds the higher fee
from change or additional inputs. A sweep preserves the gross amount and
reduces the recipient amount. The source patch is `5c91f05e`, integrated
at `6872321f`. Test-only follow-ups bring the two local branches to
`114468cc` and `5f02f8c2`.

Chromium and the production Snap each ran against a separate, isolated
copy of the protocol-10 ledger. A local proxy raised the first fee quote
from 0.0001 to 0.0002 test BTH. Both clients declined the increase and
preserved their balances. On the approved attempts the observer matched
the complete ordered 20-member ring across both quotes and the final
submission. Every quote had cleared authorization fields. The browser
sweep confirmed at block 58 and the Snap payment at block 47. Both paid
the displayed fee. The mobile funding driver recovered 0.999699999877
test BTH after the sweep, and the Snap recovered 0.9998 test BTH after
its self-payment.

The integrated candidate passed 549 signer and web-wallet tests, 119 Snap
tests, the separate funded Snap test, and 69 mobile and signer library
tests. Both disks hold verified copies of the receipts and release bundles
in `x2-priced-client-rings-20261120`. Both branches await upstream review.
[Wallet privacy issue 2025](https://github.com/botho-project/botho/issues/2025)

### Mobile fee retries on iOS and Android, November 20

Local candidate `d68a4555` retains each unfinished payment's input rings,
recipient and change keys in the unlocked wallet session. A caller can
approve a higher fee or retry at the existing ceiling if the network fee
falls. After a lost submission reply the wallet checks its original
transaction hash. The source branch at `1072d7c3` includes the
post-quantum wallet dependency and UniFFI runtime needed by standalone
mobile builds.

Four 0.2 test BTH transfers settled on isolated protocol-10 ledgers. An
iOS 26.5 simulator and an Android API 36 emulator each received quotes of
0.000125 and 0.0002 test BTH against an initial ceiling of 0.00015.
On each platform, one payment settled at the newly approved 0.0002 fee.
The other settled at 0.0001 when the node's quote fell and the user kept
the original ceiling. The complete ordered 20-member ring, recipient and
change keys, post-quantum ciphertexts and original height matched across
every quote and the submitted payment. In all four runs the test proxy
dropped the node's successful submission reply. Each wallet recovered
the accepted transaction hash with one status lookup and one total
submission. Both wallets' closing balances reconciled in every run.

Both local branches passed 80 mobile and signer checks, including a fee
increase that required adding an input while preserving the original ring.
The device tests used the integrated candidate's Swift and Kotlin bindings.
The 41-file manifests and receipts passed verification on both evidence
disks under `x2-mobile-priced-rings-20261120`. Upstream review and the
formal 72-hour cloud qualification remain open.
[Wallet privacy issue 2025](https://github.com/botho-project/botho/issues/2025)

### November 18 operator monitoring checks

On local branch `qualification/seed-monitoring`, commit `f96f845e` gives each seed six independently named CloudWatch alarms. A signed Linux CloudWatch agent sampled two isolated Botho processes at one-minute intervals. When one seed stopped, its process count fell to zero for two samples while the other stayed at one. After restart, both reported one. The agent also delivered journal entries from both supported service names. Managed CloudWatch alarm evaluation and SNS delivery still need a deployment check.

The Grafana supply and burned-fee queries at `a55e2e55` were checked against two nodes opening the same height-34 ledger. The release at `3ddd3445` and the local candidate at `86a94d00` both displayed 1,700 BTH minted and 0.000226250428 BTH burned, matching the ledger RPC. The previous dashboard displayed 17 million BTH and 2.26250428 BTH for that ledger.

## Merged engineering evidence at this review

The following changes are in the pinned merged baseline. Their linked PRs retain
validation scope and limitations; none establishes launch readiness alone.

- [#1269](https://github.com/botho-project/botho/pull/1269): HTTP/TLS dependency
  repairs and the pinned Bulletproofs cleanup migration with compatibility
  evidence. Remaining dependency exceptions still require review.
- [#1291](https://github.com/botho-project/botho/pull/1291): pinned Rust build
  compatibility and the heed test-helper repair; this defers the Alloy 2 migration.
- [#1276](https://github.com/botho-project/botho/pull/1276) and
  [#1287](https://github.com/botho-project/botho/pull/1287): actual integration and
  consensus test execution, including production-wallet hybrid test recovery.
  Ordinary wallet coverage does not establish lottery payout recovery.
- [#1298](https://github.com/botho-project/botho/pull/1298),
  [#1303](https://github.com/botho-project/botho/pull/1303) and
  [#1305](https://github.com/botho-project/botho/pull/1305): reproducible Solana npm
  installation, removal of native bigint conversion from the dependency path,
  and a compiler gate with a narrowly pinned declaration repair.
- [#1275](https://github.com/botho-project/botho/pull/1275): mobile SDK dependency
  alignment and drift checks. This is not device send/scan/spend acceptance.

- [#1288](https://github.com/botho-project/botho/pull/1288) and
  [#1335](https://github.com/botho-project/botho/pull/1335): actual inactive
  single-input and combined arithmetic proofs. The combined pilot has 14 passing
  tests and measurements for 1/16 inputs and outputs, including shared commitment
  variables, exact aggregate bucket bounds and conservation. That September
  pilot measured the arithmetic portion of a transfer. The November
  [ownership measurements](../../scripts/research/ct-demurrage/EXACT-RESOURCES.md)
  also cover signatures on synthetic rings. Wallet witness generation,
  authenticated ledger inputs, full transaction admission and timing against
  a block deadline remain open.
- [#1315](https://github.com/botho-project/botho/pull/1315): actual selector and
  bounded accounting evidence, with full failed-selection denominators. These
  finite experiments are not calibrated steady-state economics or policy approval.
- [#1316](https://github.com/botho-project/botho/pull/1316) and
  [#1330](https://github.com/botho-project/botho/pull/1330): reviewed network
  dependency updates and real local WebRTC connection/teardown tests. Public
  STUN/TURN and browser interoperability are not established by loopback tests.
  WebRTC remains inactive in the transport manager.
- [#1328](https://github.com/botho-project/botho/pull/1328): restored desktop
  release builds. Declared platform minimums still need reconciliation and actual
  minimum-runtime acceptance under [#1327](https://github.com/botho-project/botho/issues/1327).
- [#1333](https://github.com/botho-project/botho/pull/1333): optimized complete
  transaction-core CI execution, preserving debug assertions and overflow checks.
  Fuzz build checks elsewhere establish compilation, not completed fuzz campaigns.

### Fee modeling direction and pending reviewed work

The owner requests the smallest feasible payment supported by steady-state
network-wide electricity and compute costs, with floating BTH value. Modeling
must expose throughput/utilization, resource costs, security expenditure, fee
recipient shares/burn and exchange-value sensitivity. A fixed minimum BTH
payment or affordability percentage has not been supplied; the model should
produce a tradeoff frontier rather than invent one. The proposed 0.5 BTH base
for a typical payment with change remains unapproved. Cost recovery alone does
not establish privacy, anti-spam adequacy or incentive equilibrium; these remain
separate acceptance questions on #1306 and the CT policy issues.

The November 19 testnet rehearsal measured the effect of the proposed
0.25 BTH base unit on 360 confirmed payments. The 64 wallets opened with
51.2 test BTH and paid 0.084 in fees. Their recorded input/output shapes
would require 186 BTH in base fees alone. Even if each payment used just
one unit, the cohort would need 90 BTH. No recorded selection of inputs
could cover the proposed fee and preserve the recipient's amount. Five
validators' receipts and all 64 restored balances supported the calculation.

The pinned 72-hour harness expands to 21,880 scheduled payments. Its
mandatory multi-input probes raise the most favorable CT1 base total to
5,473 BTH, compared with the harness's 100 test BTH aggregate fee cap.
Protocol 10 uses its existing fee rule. Local research commit `a0495e71`
and archive `ct1-rehearsal-affordability-20261120` contain the replay
and the Rust reference comparison. The fixed faucet denominations limit
what this workload establishes about mainnet affordability. Fee policy
and the cost of creating lottery tickets remain open for owner review.

The November 18 and 19 cloud runs used the same node executable and
instance types. During four hours of minting with zero transfers, the
five node services averaged 2.117 busy CPU cores, including 1.257 on the
producer. They averaged 0.035 cores during the 30-minute idle phase.
In the separate 20-minute payment window, the five nodes cost an estimated
$0.161074 at the archived Oregon list rates. The load generator added
$0.132630. The 360 reconciled payments averaged $0.000447 in node rental
apiece. This includes the cost of keeping the chain running and excludes
transfer charges. The runs had no electricity meter.

Local research commit `0d650dcd` reproduces the measurements and the
September model's historical source pins. Local harness `52fa6c12`
records available service CPU, disk and IP counters for future payment
runs. In a private systemd test, the observer tracked two invocations
of the rehearsal binary and recovered after a restart. The evidence is
in `x2-resource-calibration-20261120`.

For the November 6 campaign, 52.33 hours elapsed from activation to the
first hold. At the applicable Oregon list rates, the five validators
accounted for $25.29 of rental and the load generator for $20.82. The
23-hour sustained phase delivered 5,520 payments at $0.002013 of node
rental per payment. Twelve five-minute bursts delivered 1,200 at $0.000403
each. During six hours with no new offers, the nodes accounted for $2.90
and their recorded height advanced from 2,452 to 2,986. Two preceding
payments finished reconciliation in that interval. These allocations
exclude setup, time after the hold and data transfer. Local research
commit `61b89e11` and both copies of `x2-campaign-phase-cost-20261120`
retain the per-phase denominators, dated catalogs and replay.

The following is an open-PR snapshot at this review, not merged evidence:

| PR / exact head | Outstanding scope |
|---|---|
| [#1317](https://github.com/botho-project/botho/pull/1317) / `41d488987ee7186700958444ad639e8423f61c3b` | Archived Squads recovery; rebased onto the merged engine, fresh CI pending. |
| [#1322](https://github.com/botho-project/botho/pull/1322) / `6a7692dccbc41dc6877ebe24d6db7fcf1bbbca22` | Durable retry/fee budgets and marker rent; stacked on the prior recovery head and requires reconciliation. |
| [#1320](https://github.com/botho-project/botho/pull/1320) / `4e24f2f473c710b12e32d0a66a7b336d5111ffdb` | Fixed-capital controls; fresh checks after inheriting the shallow-checkout reporting correction. |
| [#1331](https://github.com/botho-project/botho/pull/1331) / `f443bfa80a9809152282df01bd1aa6d2f332433b` | Funded-payment/public-ticket model; needs parent reconciliation and passing CI. Local eight-test evidence is not final hosted acceptance. |
| [#1338](https://github.com/botho-project/botho/pull/1338) / `c54bc534e9b598bd65be8c177d8d3e9237201176` | Reviewed fallback target-key uniqueness fix, published with owner approval; CI pending. It does not resolve lottery ownership or migration. |

Historical experiment artifacts retain their recorded source hashes and
assumptions. Rebasing or changing a selector does not silently recalibrate those
results; new claims require new observations and explicit provenance.

## Bridge activation: no mainnet value until its gates close

These requirements apply when activating the bridge, independently of whether
optional DeFi demonstrations or hosting products launch with the core network.

On November 21 UTC, two private protocol-10 validators confirmed three
one-BTH Ethereum bridge releases to the same recipient in blocks 55, 74 and
79. The first used the historical minimum fee. A later burn stalled because
the node required a higher fee. Signed local candidate `dd25a25d` quotes
the release before recording it and enforces the operator's fee limit. Its
block-79 payout cost 0.009479063353 BTH. The receipt checks matched both
validator ledgers, the Ethereum events and the reopened bridge database.
The harness started each wrap at a simulated confirmed deposit and used
a private 2-of-2 Safe. The public deposit-watcher and federation drill,
Solana round trip, custody sign-off and external audit remain open.
The signed evidence packet is `protocol10-bridge-roundtrip-20261121`.

| Gate and requirement | Current evidence/status | Evidence needed to close; owner/action |
|---|---|---|
| Internal and external bridge audits ([#830](https://github.com/botho-project/botho/issues/830)) | **Internal completed for its dated scope; external incomplete.** [July bridge report](../../audits/2026-07-13-bridge.md) records 0 Critical/High and the [threat model](../security/bridge-threat-model.md) is published. The reopening comment explicitly preserves the external audit and sign-off gate. Later transports/custody changes need coverage. | Security/release owners: prepare contract **and protocol** scope and internal evidence now. External commissioning and spending are deferred by owner instruction. Later independent assessment, report/retest and explicit sign-off remain required. [#1246](https://github.com/botho-project/botho/issues/1246) is a provider inquiry, not an engagement or completed audit. [#830](https://github.com/botho-project/botho/issues/830) requires no mainnet bridge value until closure. |
| Threshold custody configuration ([#1019](https://github.com/botho-project/botho/issues/1019)) | **Incomplete.** Tasks require distinct Solana mint/admin/pauser Squads authorities, program upgrade-authority revocation, Ethereum single-Safe versus separated-role decision, nonzero slippage bounds and external sign-off. Testnet deployment is not the mainnet ceremony. | Maintainer: document role separation and thresholds. Operators: review/fund keys and vaults, execute/record ceremony and deployed configuration; revoke upgrade authority only at the approved final step. Verify limits, rotation/recovery and deployed authorities against [custody ADR](../decisions/0002-bridge-custody-scp-validator-federation.md) and [elected federation ADR](../decisions/0010-elected-bridge-multisig.md). |
| Both-chain real threshold round trips ([#868](https://github.com/botho-project/botho/issues/868)) | **Unproven.** July drill reached 2-of-3 release authorization but failed safely on an invalid destination; it did not complete a value-moving loop. It detected bootstrap supply drift. [#1050](https://github.com/botho-project/botho/issues/1050) is now closed; [federation.rs](../../bridge/service/src/federation.rs) includes signed order replication and separate-store tests. That former code blocker is not live execution evidence. | Operators: resolve live BTH funding/block-production prerequisites ([#1051](https://github.com/botho-project/botho/issues/1051)) and Solana setup ([#1052](https://github.com/botho-project/botho/issues/1052)/[#1086](https://github.com/botho-project/botho/issues/1086)), then run [the federation driver](../../scripts/bridge-testnet-federation.sh) and [runbook](../bridge/testnet-e2e-runbook.md). Publish deposit→mint→burn→release tx links on **both** chains with independent federation stores, threshold evidence, factor-1 amounts, exactly-once assertions and live reserve/combined-supply accounting. Explicitly reconcile bootstrap supply; an allowed tolerance is not proof of full backing. |
| Squads mint execution and recovery ([#1267](https://github.com/botho-project/botho/issues/1267)/[#1268](https://github.com/botho-project/botho/issues/1268)) | **Local engine implementation merged; custody readiness incomplete.** Merged [#1279](https://github.com/botho-project/botho/pull/1279) reports real pinned-program local CPI and 19 receipts. Merged [#1300](https://github.com/botho-project/botho/pull/1300) reports durable engine/member-store execution and 13 finalized receipt logs. Its confirmed-deposit rows are fixtures, not a live BTH round trip. | Complete and validate archived/late-member recovery [#1295](https://github.com/botho-project/botho/issues/1295), bounded retries and marker-rent funding [#1299](https://github.com/botho-project/botho/issues/1299). Retain backing on ambiguous/unsupported recovery. Then separately evidence authority configuration and both-chain operator drills; local CPI success does not authorize rotation or bridge value. |
| Proof of reserves after CT | **Design handoff required.** [Post-CT analytics](../design/post-ct-analytics.md) describes the disclosure problem: public ledger amounts will no longer provide reserve balances. | Protocol/bridge authors and auditor: specify and validate view-key/attested-opening disclosure, freshness, rotation and revocation with the final CT design; demonstrate that stale or spoofed disclosures cannot establish solvency. Carry this into both audit scopes. |

## Separate service and venue launches

| Workstream | Current evidence/status | Acceptance/owner |
|---|---|---|
| Multi-venue testnet DeFi ([#865](https://github.com/botho-project/botho/issues/865)) | **Incomplete.** Issue records completed Uniswap/Orca and NTT work, with [#868](https://github.com/botho-project/botho/issues/868) and [#877](https://github.com/botho-project/botho/issues/877) outstanding. | Bridge/operators: satisfy [#865](https://github.com/botho-project/botho/issues/865)'s real-federation trading and return-flow evidence across all three venues. This is its own demo acceptance, not a replacement for core or bridge safety gates. |
| Hosted node service ([#721](https://github.com/botho-project/botho/issues/721)/[#722](https://github.com/botho-project/botho/issues/722)) | **Open service gates.** Test-mode rollout and live/legal review are tracked separately. | Service operator: complete their acceptance and business decisions before activating the corresponding service. Do not infer authorization or readiness from a core release. |
| Snap distribution ([#1089](https://github.com/botho-project/botho/issues/1089)) | **Open product acceptance.** [Internal key-handling audit](../../audits/2026-07-20-snap-keyhandling.md) is dated/scoped evidence, not distribution or live-send completion. | Wallet owner: record parity, live-send and publishing acceptance on [#1089](https://github.com/botho-project/botho/issues/1089); supported-wallet claims must match tested releases. |

## Recording a launch decision

For each applicable gate, record the responsible owner, immutable source/tag,
build features, configuration, test/audit artifacts, execution date and explicit
residual disposition in its linked issue. Recheck issue status at handoff.
Historical reports remain unchanged; update this inventory when new evidence
supersedes it. A final go decision needs those artifacts and the required
operator/auditor sign-offs, not simply a count of closed issues.
