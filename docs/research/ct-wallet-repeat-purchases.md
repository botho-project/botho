# Repeated confidential purchases under three size fees

At the candidate size fee of 0.25 BTH, 1,208 of 6,144 modeled 5 BTH purchases fit a 10% fee ceiling. Halving the size fee raised that count to 2,633. Reducing it to 0.025 BTH raised it to 3,794. Under the lowest fee, the 1,000 BTH wallets paid 4.77% on completed purchases and the 100 BTH wallets paid 2.28%. That ordering reversed for wallets that started with their balance in one output. The larger wallets in that group could make only 64 of 768 purchases.

Each simulated wallet tried twelve purchases, retained its exact change and removed the inputs it spent. A declined purchase left its balance intact. Across 7,680 wallet histories the study recorded 92,160 attempts. Only the 0.25 BTH unit is the current confidential candidate. Both reduced units were priced in temporary research builds. All three used the ordinary wallet selector, origin charge, rounding, exact-spend rule and ring requirements. [All purchase attempts, compressed CSV](generated/ct-wallet-repeat-purchases.csv.gz) · [Single-purchase comparison](ct-wallet-fee-limits.md)

## Purchase access and paid fees

Both cohorts attempted the same number of purchases. Each cell counts funded purchases against all scheduled attempts, including refusals. The rates divide total fees paid by the recipient amounts on those purchases. Information is the empirical mutual information between opening balance cohort and the fee, input count and output count on one funded payment. An observer knows the purchase amount and study conditions. The unit is bits per funded payment.

| Purchase | Size unit | Funded, 100 BTH | Funded, 1,000 BTH | Paid rate, 100 BTH | Paid rate, 1,000 BTH | Wealth information, bits |
|---|---:|---:|---:|---:|---:|---:|
| 1 BTH | 0.25 BTH | 0 / 3,072 | 0 / 3,072 | — | — | — |
| 1 BTH | 0.125 BTH | 0 / 3,072 | 0 / 3,072 | — | — | — |
| 1 BTH | 0.025 BTH | 946 / 3,072 | 1,100 / 3,072 | 5.21% | 5.18% | 0.002 |
| 5 BTH | 0.25 BTH | 482 / 3,072 | 726 / 3,072 | 10.00% | 10.00% | 0.087 |
| 5 BTH | 0.125 BTH | 1,522 / 3,072 | 1,111 / 3,072 | 5.84% | 5.69% | 0.089 |
| 5 BTH | 0.025 BTH | 2,128 / 3,072 | 1,666 / 3,072 | 2.28% | 4.77% | 0.138 |

At 1 BTH, even the middle size fee leaves the one-output minimum above the sender's 0.1 BTH ceiling. At 5 BTH, cutting the size unit from 0.25 to 0.125 BTH changes which cohort can buy more often. Under the 0.025 BTH unit, holding ten equal notes produced the largest observed difference in paid rates. For holders with 10 BTH in every note, the rates were close. The two balance cohorts always had equal representation before payment selection.

| Opening inventory at the 0.025 BTH unit | Funded, 100 BTH | Funded, 1,000 BTH | Paid rate, 100 BTH | Paid rate, 1,000 BTH |
|---|---:|---:|---:|---:|
| One output | 336 / 768 | 64 / 768 | 2.89% | 1.00% |
| Ten equal outputs | 704 / 768 | 720 / 768 | 1.91% | 8.40% |
| 10 BTH per output | 704 / 768 | 768 / 768 | 1.91% | 2.00% |
| Ten small receipts and a reserve | 384 / 768 | 114 / 768 | 3.12% | 2.69% |

![Purchase access and effective fees for each opening inventory, comparing 100 BTH and 1,000 BTH wallets](generated/ct-wallet-repeat-purchases.png)

Across the eight seeds, the overall paid-rate difference ranged from 2.24 to
2.89 percentage points, with the larger wallets paying more. For ten equal
outputs it ranged from 6.10 to 6.75 points. For a single starting output the
larger wallets paid less under all six seeds where both cohorts completed
purchases. The other two seeds yielded no paid-rate comparison for that inventory.
Of the 64 larger wallets that started with a single output, 44 went all
twelve rounds without making a purchase. All 64 smaller wallets with a
single output completed at least one.

Changing the population mix can therefore change the conclusion even with
the same fee rule and purchase amount. Suppose every wallet holds either
one output or ten equal outputs, with the same inventory proportions in
both balance cohorts. Starting from all wallets holding one output, increase
the share holding ten equal outputs in one-percentage-point steps. The
following are the first shares at which the larger wallets pay more.

| Definition of paying more | Share of wallets holding ten equal outputs |
|---|---:|
| Fee percentage on completed purchases | 3% |
| Total fees over the twelve scheduled purchases | 17% |

Between those thresholds the larger wallets pay a higher percentage on
the purchases they complete, yet spend less on fees over the schedule because
they complete fewer purchases. These thresholds describe the two modeled
inventories. Their prevalence among actual users is unknown.

## Information visible in a completed purchase

Every funded 5 BTH purchase under the current size unit and the 10% ceiling paid exactly 0.5 BTH. A different mix of input counts between cohorts still conveyed 0.087 bits. At the lowest size unit, the fee itself conveyed 0.125 bits across the purchases that went through.

| Size unit | Funded purchases | Fee alone, bits | Input and output counts, bits | Fee and counts together, bits |
|---|---:|---:|---:|---:|
| 0.25 BTH | 1,208 | 0.000 | 0.087 | 0.087 |
| 0.125 BTH | 2,633 | 0.029 | 0.040 | 0.089 |
| 0.025 BTH | 3,794 | 0.125 | 0.030 | 0.138 |

These values describe single transactions in this finite set of hypothetical wallets. The ledger cannot observe a local refusal. The study measures neither an observer's ability to connect several purchases to one wallet nor privacy against an observer who knows its starting inventory. Conditioning on a funded purchase changes the relative frequency of each cohort.

## Spending the change

An uncapped first 1 BTH purchase could spend a large reserve note. Subsequent purchases sometimes used the smaller change. Others used a different initial receipt, or could find no suitable inputs. Under the fixed 0.51 BTH ceiling the two cohorts paid nearly the same average fee on the purchases that went through. The larger wallets completed more of their subsequent purchases.

| Sender ceiling at the 0.25 BTH unit | Attempts | Funded, 100 BTH | Funded, 1,000 BTH | Paid rate, 100 BTH | Paid rate, 1,000 BTH | Wealth information, bits |
|---|---|---:|---:|---:|---:|---:|
| No ceiling | First | 256 / 256 | 256 / 256 | 72.39% | 273.90% | 0.303 |
| No ceiling | Following eleven | 2,096 / 2,816 | 2,144 / 2,816 | 53.58% | 69.95% | 0.141 |
| 0.51 BTH | First | 92 / 256 | 112 / 256 | 50.42% | 50.35% | 0.012 |
| 0.51 BTH | Following eleven | 794 / 2,816 | 930 / 2,816 | 50.20% | 50.17% | 0.002 |

Change retains the spending inputs' origin epoch. A native reward minted after that epoch closed cannot supply a decoy for this change. Among 1,536 attempted 1 BTH purchases per cell, the availability of third-party outputs from the old epoch made the following difference. A payment that reused change may also have used initial receipts.

| Blocks between purchases | Additional old-origin payments per block | Funded, no ceiling | Used prior change | Funded, 0.51 BTH ceiling | Used prior change |
|---:|---:|---:|---:|---:|---:|
| 12 | 0 | 896 | 0 | 379 | 0 |
| 12 | 3 | 1,312 | 416 | 557 | 178 |
| 200 | 0 | 1,008 | 112 | 389 | 5 |
| 200 | 3 | 1,536 | 800 | 603 | 227 |

### What happened on five validators

A customer previously received 24 BTH and two 0.8 BTH payments. It spent both small receipts on one 1 BTH purchase and the large receipt on a second. Its remaining change totaled **22.490478333952 BTH**. At the closing tip, after twelve additional blocks and after thirty-six additional blocks, the customer could not obtain an uncapped 1 BTH quote. A separately funded wallet obtained a quote from the same relay at all three heights. Each successful control quote was declined before submission. The five validators certified only native rewards during the continuation. After 36 blocks the two change outputs were 37 and 36 blocks old and still unspent. Both belonged to the closed origin epoch. [Certified continuation and snapshot receipt](../operations/testnet-stress-evidence/2026-12-06-ct-repeat-purchases.json)

A scan of the certified funding history from height 16,500 through 17,359
found 790 outputs from the customer's origin. These comprised 780 mining
rewards and both outputs of all five payments. The 22.396920784896 BTH
change was the only remaining customer output large enough to pay 1 BTH on
its own. It arrived at height 17,323. Excluding that output, the nineteenth
most recent compatible output dated to height 17,264, a gap of 59 blocks.

If nobody makes another payment from that origin, the wallet's age window
first spans the gap at age 600. At that age only two of its 61 possible
positions supply a ring. The table gives the chance for one window drawn
at each age. The live rehearsal ended at age 36.
[Funding heights and amounts](../operations/testnet-stress-evidence/2026-12-06-ct-wallet-fee-ceiling.json)

| Age of the larger change in blocks | Eligible window positions | Chance of finding 19 decoys |
|---:|---:|---:|
| 36 | 0 / 3 | 0.00% |
| 599 | 0 / 59 | 0.00% |
| 600 | 2 / 61 | 3.28% |
| 720 | 14 / 73 | 19.18% |
| 1,180 | 60 / 119 | 50.42% |
| 5,900 | 532 / 591 | 90.02% |

### Applying the timing of a measured workload

The November 72-hour native rehearsal provides an independent record of payment clustering. Two validator snapshots yielded the same 22,411 indexed transactions over their 7,773 shared blocks. This includes funding and other transactions outside the 21,880 scheduled campaign payments. The busiest block contained 15 transactions and 956 blocks contained none. [Native block counts](generated/ct-native-traffic.csv) · [Endurance evidence](../operations/testnet-stress-evidence/2026-11-26-x2-endurance.json)

Suppose an additional payment creates one customer change output and one recipient output. An ordinary one-input spend can use the recipient output as one decoy and needs eighteen more. The table models each native transaction as a two-output confidential payment. One scenario assigns them all to the customer's old origin. The other assigns each independently to that origin with probability 10%. The native data record transaction timing only. The even-timing control distributes exactly the same total count across the same blocks.

| Age of change, blocks | All share the origin, measured timing | All share the origin, even timing | 10% share the origin, measured timing | 10% share the origin, even timing |
|---:|---:|---:|---:|---:|
| 12 | 1.18% | 0.00% | 0.00% | 0.00% |
| 36 | 32.08% | 64.97% | 0.00% | 0.00% |
| 200 | 89.92% | 100.00% | 24.18% | 14.75% |

Entries are the probability that a single randomly offset wallet age window contains enough decoys, averaged over the same 7,553 possible birth blocks. Percentages are rounded to two decimal places. The 10% case uses the binomial probability of at least nine qualifying two-output transactions. At 36 blocks, even spacing overestimates eligibility when all payments share the origin. At 200 blocks, clustering helps when only 10% share it. A qualifying window still requires spendable funds, an acceptable fee and a valid signed payment.

## Fees collected and work admitted

For each row, 6,144 purchases were attempted under the 10% ceiling. A chargeable size unit is the larger of the input and output counts. It measures the quantity priced by the fee rule. Independent verifier timings for one- and two-input payments appear in the earlier rehearsal. [Signed payment size and verification times](ct-wallet-fee-limits.md#two-certified-payments-from-the-same-wallet)

| Purchase | Size unit | Funded | Above ceiling | No funding set | Total size units | Total fees per 100 attempts, BTH | Origin surcharge per 100 attempts, BTH |
|---|---:|---:|---:|---:|---:|---:|---:|
| 1 BTH | 0.25 BTH | 0 | 6,144 | 0 | 0 | 0.000 | 0.000 |
| 1 BTH | 0.125 BTH | 0 | 6,144 | 0 | 0 | 0.000 | 0.000 |
| 1 BTH | 0.025 BTH | 2,046 | 3,864 | 234 | 4,092 | 1.729 | 0.064 |
| 5 BTH | 0.25 BTH | 1,208 | 4,784 | 152 | 2,416 | 9.831 | 0.000 |
| 5 BTH | 0.125 BTH | 2,633 | 3,231 | 280 | 5,266 | 12.381 | 1.668 |
| 5 BTH | 0.025 BTH | 3,794 | 1,218 | 1,132 | 8,148 | 10.426 | 7.110 |

At the lowest size unit, 2,350 of the 5 BTH purchases failed. For 1,218 the wallet found a funded quote above the ceiling. For the other 1,132 it found no set of inputs with eligible rings to cover the amount and fee. These counts distinguish two different obstacles to paying with the selected wallet and recorded ring draw.

For 5 BTH purchases the middle size fee collected the most gross fees of the three while customers accepted more than twice as many payments as under the current unit. The lowest unit admitted the most work and collected the most origin surcharge. Gross fees alone cannot establish validator cost recovery or net household redistribution. The experiment does not allocate the proceeds, model competition for a full block or estimate the response of real customers to lower fees.

## Assumptions and reproduction

The starting inventory, ring randomization and origin-epoch issuance match the [single-purchase study](ct-wallet-fee-limits.md#what-was-priced). Purchases start at height 17,290. Each wallet attempts a fixed 1 or 5 BTH payment every 12 or 200 blocks. The four inventories and eight seeds are equally represented. Each funded purchase is modeled as included in the following block. The buyer receives only change and the recipient keeps the payment. Spent outputs remain available as public decoys. The private balances reconcile to opening balance less every payment and fee, down to the picocredit.

The study independently varies prior traffic and ongoing traffic between zero and three additional two-output payments per block. Ongoing traffic represents a supply of compatible old-origin outputs from other wallets. Their funding and future behavior are assumptions. No new native reward enters the closed origin's pool. The only budgets are no ceiling, 10% of the purchase, and a separate 0.51 BTH ceiling on 1 BTH purchases. All results weight the stated scenarios equally. Customer income, merchant refunds, real-world wealth and the frequency of these inventories are outside the model. The hypotheses concern domestic payments funded from one origin. The separate decision about combining different hidden source classes is still open. [Mixed-input policy study](https://github.com/botho-project/botho/pull/2077)

Regenerate the raw data from a committed checkout with the repository's Rust toolchain. The runner exports that revision to a temporary directory and changes the single wallet fee-unit constant there for the two alternatives. It invokes only the research test. The table checker independently reconciles each balance, checks the twelve heights per history and matches every current-price first purchase against the earlier one-shot data. macOS ARM64 and network-isolated Linux ARM64 produced identical CSV bytes with SHA-256 `44c7fdee3256d9e0e522849047f073c3309c8f46ccde63f2589c492bc48ab685`.

```sh
python3 scripts/research/ct-economics/repeat_fee_units.py /tmp/ct-repeat.csv --release
python3 scripts/research/ct-economics/repeated_purchase_tables.py /tmp/ct-repeat.csv --check-report docs/research/ct-wallet-repeat-purchases.md
python3 scripts/research/ct-economics/measured_receipt_windows.py docs/research/generated/ct-native-traffic.csv --customer-receipt docs/operations/testnet-stress-evidence/2026-12-06-ct-wallet-fee-ceiling.json --check-report docs/research/ct-wallet-repeat-purchases.md
```

The traffic exporter accepts `--from-index` followed by the text output of `mdb_dump -s tx_index` on the archived validator database. It keeps heights 0 through 7,772, checks unique transaction positions and writes only the per-block counts.

The figure can be regenerated with Matplotlib and `python3 scripts/research/ct-economics/plot_wallet_circulation.py docs/research/generated/ct-wallet-repeat-purchases.csv.gz docs/research/generated/ct-wallet-repeat-purchases.png`.
