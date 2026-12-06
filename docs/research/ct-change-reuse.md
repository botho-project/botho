# When a shopper can spend confidential change again

In the 2025 payment diary, letting shoppers reuse confirmed change at the next
distinct reported minute increased the purchases covered by a hypothetical
0.025 BTH size unit from **60.8% to 77.2%** in the lower-balance group and
from **56.8% to 76.1%** in the higher group. The lower-balance group still spent
**1.60 times** as much of its opening balance on fees per buyer-day when
receipt ownership was independent of balance. At the current 0.25 BTH size
unit, even the fast-reuse case covered only **11.6% and 15.7%**.

These comparisons cap fees at 10% of each invoice and let shoppers make one
approval per payment. The ordinary wallet can use confirmed change only when
it can also assemble an eligible ring. The private testnet below measures
that condition. The survey compares possible availability times over a day.

## Checkout access at reported purchase times

Each shopper begins with one older-origin receipt and one newer-origin receipt.
Spending consumes the entire chosen receipt. The wallet pays the merchant,
deducts the exact modeled fee and carries the remaining change in the same
origin. A later spend consumes that change and starts its confirmation clock
again. A declined purchase leaves both holdings intact.

The percentages give the lower and higher balance groups respectively. Both
groups have the same chance of starting with the larger older receipt.
The newer-origin ring includes a mining reward in these rows. The older
ring contains only payment outputs. [Original rings and wallet quotes](../operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json)

| Size unit, BTH | Earliest reported gap using change, older / newer origin | Purchases covered | Share of paid purchases funded by change | Lower / higher fee burden |
|---:|---|---:|---:|---:|
| 0.25 | Next day / next day | 11.4% / 14.4% | 0% / 0% | 1.23× |
| 0.25 | 1 min / 1 min | 11.6% / 15.7% | 5.8% / 12.9% | 1.15× |
| 0.025 | Next day / next day | 60.8% / 56.8% | 0% / 0% | 1.62× |
| 0.025 | 61 min / 61 min | 72.2% / 69.3% | 22.5% / 25.8% | 1.62× |
| 0.025 | 16 min / 16 min | 75.4% / 73.7% | 27.4% / 33.2% | 1.61× |
| 0.025 | 1 min / 1 min | 77.2% / 76.1% | 30.1% / 36.8% | 1.60× |
| 0.025 | Next day / 16 min | 70.8% / 67.7% | 14.1% / 16.1% | 1.59× |

The dates and times come from 4,405 in-scope purchases in the Federal
Reserve diaries for October 2023–2025. All retained purchases had a readable
local minute in diary order. Of the 646 successive within-day purchase pairs
in 2025, 25 shared a minute, 106 were less than 16 minutes apart and 293 were
less than 61 minutes apart. The model gives transactions in the same
reported minute the same parent. Actual times within a minute are unknown.
[Atlanta Fed public releases](https://www.atlantafed.org/research-and-data/surveys/survey-and-diary-of-consumer-payment-choice) · [2025 codebook, pp. 347 and 379](https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/2025/dcpc-2025-data-codebook.pdf)

At a five-second target block interval, the model advances 12 parent heights
per reported minute. A purchase against parent H creates change at H+1.
Parent-age thresholds of 10, 180 and 720 blocks first permit another
purchase 1, 16 and 61 reported minutes later, respectively. With one
same-origin reward per block, both outputs of the original purchase and no
other payments, the wallet’s age window can hold at most 19 members at age
179 and can hold 21 at age 180, given enough surrounding same-origin
blocks. An older origin that has stopped issuing rewards depends on other
payments for that supply. Congestion, block production and eligible output
supply determine actual customer waits. Turning off all same-day reuse
reproduces the earlier daily coverage, burden and observer results across
all three years. [Two-receipt shopping-day comparison](ct-shopping-day.md)

![Purchase coverage and gross fee burden for the 0.025 BTH size unit at different change availability times.](generated/ct-change-reuse.png)

## Fee burden and what the observer learns

The lower and higher groups have 100 and 200 modeled BTH. A group's fee
burden is its fees on covered purchases divided by opening balance and
buyer-days, including days with no purchases. A rejected checkout pays no
fee. The simulation holds the two starting receipt values and origin factors
at the previously verified checkpoint and changes only the size unit,
availability and fee treatment of subsequent rings. Balance is a scenario
variable. The diary groups had prior-day checking balances of $1,000 to
under $2,000 and $2,000 to under $4,000. Each invoice takes the same share
of modeled balance as the reported payment took of checking balance.

With fast reuse at 0.025 BTH per unit, the 2025 independent-assignment burden
ratio was **1.60×**, with a middle 95% range of **1.30–1.99×** over 999
whole-respondent resamples. The corresponding point estimates were 1.48× in
2023 and 1.93× in 2024. Fast change therefore improved payment access in
all three samples while the lower group's gross fees still took a larger
share of its modeled balance.

We varied the probability that the higher group holds the larger older
receipt. The lower group gets it with the complementary probability. At
0.025 BTH with fast reuse, the groups' fee rates met when the higher group
held it **16.09%** of the time. At that crossing the best guess of a covered
payer's group was correct **52.3%** of the time using the mix of covered
purchases and **75.5%** after seeing the public fee and origin. With a
16-minute wait, the crossing moved to **12.95%**, and correct guesses rose
from **51.7% to 77.1%**. Holding just the older-origin change until the next
day removed the crossing in the sample. The full assignment range is
covered because the difference in expected group rates is linear in the
probability of assigning each complete day's portfolio.

At independent ownership in the fast-reuse case, public fee and origin
changed guessing accuracy from 55.97% to 56.09%. Across **all** assignments
where the lower group's fee burden was equal to or below the higher group's,
the lowest accuracy after observing the fee and origin was **75.48%**. The
smallest gain over guessing from the mix of paid purchases was **23.15
percentage points**. For a 16-minute wait those minima were 77.11% and
25.44 points. The calculation checks both ends of the allowed ownership
range and every point where the most likely group changes, for the baseline
and for each distinct fee and origin. Between adjacent points the two scores
are ratios of linear functions with a positive denominator. Each reaches
its minimum at an endpoint. [Observer calculation](../../scripts/research/ct-economics/change_privacy.py)

The fee on the new spend matters even when the wait is identical. If
newer-origin change can use payment-only rings, fast-reuse coverage at
0.025 BTH rises to **78.7% / 79.2%**. The equality assignment becomes
**5.62%** and using the fee and tags raises correct guesses from **53.1%
to 84.7%** there. A payment-only ring carries the same factor into both
outputs. With a newer-origin reward in the ring, the wallet applies the
higher public ring factor to the actual remaining value. These two
specified ring compositions are sensitivity cases. Their prevalence and
any link between receipt ownership and household wealth require separate
evidence.

## Spending confirmed change on a private testnet

Five validators on one host ran a private testnet with a four-signature
quorum. Each of two ordinary CLI wallets received 22 BTH in block 36 and
bought 8 BTH of goods in block 47. Each paid 0.512884901888 BTH and received
13.487115098112 BTH in change. At parent 56, the wallet could not yet quote a
purchase from that change. At parent 57, both wallets displayed the following
6 BTH purchases with a 0.508589934592 BTH fee and 6.978525163520 BTH left.

| Buyer | Time to review the follow-up fee | Approvals | Block that settled the follow-up |
|---|---:|---:|---:|
| First | 31.0 s | 1 | 58 |
| Second | 70.8 s | 1 | 59 |

Block 58 settled during the second buyer's review. The CLI signed against
the new parent within the original terms and submitted once. All five
validators reached the same block 59. Replaying the certified transactions
recovers each buyer's change and derives its spend key image, which matches
the input to that buyer's follow-up purchase. This ties the result to the
original change. A balance scan alone would also count unrelated receipts.
[Signed testnet fixtures](../../botho-wallet/tests/fixtures/ct1-change-reuse) · [Native replay](../../botho-wallet/tests/ct1_settlement/change_reuse.rs)

At the first eligible parent, all 20 ring members must come from the output's
creation block. Blocks 36 and 47 each contained ten payments and a reward,
yielding 21 eligible outputs. The same ordinary CLI could not quote an
equally mature 22 BTH receipt from block 35, which held one payment and a
reward. Its first ten eligible parent heights each allowed just those three
outputs. At parent 55 the random age window first widened enough for two
of its three possible offsets to reach block 36.

At the common final tip, 32 of 48 fresh quote attempts from that sparse
receipt produced an 8 BTH quote. Each successful quote used 20 different
outputs in an allowed window. All 48 trials ended before submission. The
fraction of successful attempts describes this fixed ledger. Estimating a
customer's wait on mainnet would also require the rate and origin of nearby
payments. [Recorded ring selections](../../botho-wallet/tests/fixtures/ct1-change-reuse/sparse-rings.json)

## Measurement scope and reproduction

The price comparison keeps the launch-era holding rate and origin issuance
at the height-17,885 calibration. It conserves each day's initial funds
across fees, merchant receipts and remaining balances. It uses the wallet's
older-origin-first search with one unspent receipt per origin and keeps the
fee cap on every checkout. In the earlier comparison that kept change until
the next day, allowing hidden-weight mixed payments raised coverage at the
0.025 BTH unit from 60.8% / 56.8% to 63.5% / 58.4%. This experiment
isolates how much the single-origin wallet gains from spendable change.
Fees on later purchases using mixed-origin change depend on the tags that
change carries and the eligible ring supply. [Mixed-input shopping-day comparison](ct-shopping-day.md)

Lottery awards, wage inflows,
merchant repricing and a real distribution of eligible decoys are outside
this comparison. The observer sees one fee and its origin. These scores do
not measure transaction linkage or the probability of identifying a person.

The aggregate covers 117 timing, price and ring scenarios, each with three
receipt assignments and a continuous assignment comparison. An independent
SQLite diary join and cash-flow calculation reproduced all 351 sampled
combinations. The Rust wallet matched the current-unit fee and change or
insufficient-funds result on all 22,829 distinct input and invoice cases
encountered across all units. [Aggregate results](generated/ct-change-reuse.json) · [Payment simulation](../../scripts/research/ct-economics/change_reuse.py)

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/test_change_reuse.py
python3 scripts/research/ct-economics/change_reuse.py /tmp/botho-surveys --check
cargo test --locked -p botho-wallet --features ct1-wallet --test ct1_settlement
```
