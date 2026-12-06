# What does it cost to verify a confidential payment?

The smaller of two certified payments took **18.3 ms** to verify in memory on Linux and **123.8 ms** to validate with its ledger. The larger payment took **39.7 ms** in memory and **42.4 ms** with its ledger. The ranking reversed because the validator spent about **104 ms** authenticating historical issuance for the smaller payment. In a model that charged buyers for that lookup, the 100 BTH wallet completed **62.44%** of its 2025 purchases and the 200 BTH wallet completed **44.92%** at the higher two-input price. Under the reference count-based fee, the same wallets covered **86.09% and 87.41%** of the same invoices. All balances, fees and purchase outcomes below come from isolated rehearsals or simulations.

## Certified payments

The sample comprises 15 payments from six isolated rehearsals. It includes ordinary recipients, change, settled-payment ring members, reward ring members and payments from different origin epochs. Each payment is present in a certified batch on a pinned committee, including the two-output cases that share a size but have different proof costs. The table reports ranges across payments. Each time is the median of 25 warm verifications of that signed transaction, with payment order shuffled each round.

| Inputs | Outputs | Certified payments | Wire bytes | Proof multiplication gates | macOS verification (ms) | Linux verification (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 2 | 4000 | 264–434 | 8.5–9.3 | 8.9–9.7 |
| 1 | 2 | 5 | 5310–5374 | 500–514 | 9.4–12.4 | 9.8–12.8 |
| 2 | 2 | 3 | 6928–7056 | 764–3388 | 17.6–38.4 | 18.3–39.7 |
| 3 | 2 | 2 | 8482 | 996–1002 | 23.1 | 24.0 |
| 8 | 2 | 2 | 16380 | 2216–2232 | 66.9–67.0 | 69.9–70.1 |
| 16 | 2 | 1 | 28876 | 4168 | 132.8 | 138.4 |

The verification call reconstructs the referenced records, checks their funding commitment, and verifies the proof and ring signatures. It also returns the circuit’s number of multiplication gates and constraints. The 6,928-byte payment involved 764 gates. Two 7,056-byte payments from the later-epoch mining rehearsal involved 3,388 gates each. This comparison establishes the cost of those specific wires. The payments differ in their public context and proof statements, so it cannot isolate the effect of origin epoch alone.

Both release builds used the same Rust revision on an Apple M3 Ultra. Linux ran in an arm64 container on that host. Elapsed times exclude loading the archived JSON, certificate checks, network delivery, wallet signing and database operations. The random order reduces dependence on a particular case always going first. [Measurement samples](generated/ct-verification-measurements.json) · [Signed payment and committee inputs](generated/ct-verification-payments.json.gz)

## Validation at the original ledger tip

Starting at three signed rehearsal checkpoints, each node replayed 329 certified blocks containing seven payments. The restored ledgers matched all three original closing tips and state roots on both operating systems. Five of the seven transactions also appear in the in-memory sample. At each payment’s original parent, the replay measured 11 warm validations of the confidential batch. It separately timed the funding record lookup and the epoch issuance lookup inside it. Each table entry summarizes medians for individual payments. The separate runs can give a slightly higher median for the inner operation. The batch times exclude committing the block, certificate verification, network delivery and waiting for consensus.

| Origin at spend | Inputs / outputs | Payments | Linux funding context (ms) | Linux epoch anchor alone (ms) | Linux full batch validation (ms) | macOS full batch validation (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Open | 1 / 2 | 3 | 0.2 | 0.0 | 10.2–10.3 | 9.9–10.1 |
| Open | 2 / 2 | 2 | 2.4–2.5 | 2.0–2.1 | 42.3–42.4 | 41.2–43.1 |
| Closed | 1 / 2 | 1 | 104.5 | 104.6 | 117.8 | 117.6 |
| Closed | 2 / 2 | 1 | 105.1 | 104.2 | 123.8 | 127.2 |

At height 17,322, the 6,928-byte payment used an origin whose issuance epoch had closed. The node authenticated the blocks that established its gross issuance. The same lookup dominated the next block’s one-input payment. At heights 6,307,540 and 6,307,546, the 7,056-byte transactions used an open origin epoch and needed about 2 ms for issuance. The three one-input payments from the first, still-open epoch could use the ledger’s existing total. These observations cover two closed-origin payments at adjacent heights and five open-origin payments. Repeated runs on one machine measure warm execution. [Paired ledger measurements and closing roots](generated/ct-verification-ledgers.json) · [Issuance lookup implementation](../../botho/src/ledger/store/ct_origin.rs)

## Pricing the same invoices

Both modeled wallet sizes face the same first merchant invoice from each observed buyer-day. A wallet tries each single receipt before combining two. It declines a fee above 10% of the invoice. The observed block activity determines whether a suitable ring is available. The nine comparisons based on transaction shape keep the charge for one input with change at **0.050 BTH** at the reference level. The reference calculation charges 0.025 BTH per size unit. It charges two units for either two inputs or two outputs.

For each shape-based alternative, divide a shape’s observed wire bytes, gate count or median verification time by the corresponding sample median for one input with change. Multiplying by 0.050 BTH gives the size component. Low and high use the smallest and largest observations within each other shape. Gate counts and wire sizes are reproducible across builds. The time-based rows test how prices would change if verification effort determined the charge. They use fixed measured numbers for each scenario.

Four more comparisons let the charge depend on the origin of a single receipt. They price a newer receipt with change at 0.050 BTH and an older one in proportion to the observed closed/open validation times for that platform. Each platform supplies two possible two-input charges from its fastest and slowest two-input batches. Four matched controls keep the same two-input charges and charge the open-origin rate for either single receipt. The model assigns closed-origin costs to the original older receipt and open-origin costs to the newer one. This assignment tests the effect of passing through the current node’s lookup costs. It uses the same purchase preferences in every comparison.

The table uses the 2025 lower-group invoices and applies the calibrated fee factor to each input before averaging. Coverage counts successful checkouts among attempts. The fee and tag guess uses two earlier diary years for training and scores only completed 2025 payments. The equal-weight score averages the fraction correct within each balance group. The last column weights buyer-days and both balance groups as in the matched-invoice study.

| Size charge basis | Older receipt with change (BTH) | Two-input floor (BTH) | Covered, 100 BTH / 200 BTH | Smaller / larger gross fees per opening BTH | Fee and tag guess correct, all / equal group weights | Two-input payments per 100 buyer-days |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Reference count | 0.05000 | 0.05000 | 86.09% / 87.41% | 1.825 | 66.05% / 65.86% | 4.09 |
| Wire bytes, low | 0.05000 | 0.06524 | 86.09% / 87.41% | 1.824 | 66.05% / 65.86% | 4.09 |
| Wire bytes, high | 0.05000 | 0.06644 | 86.09% / 87.41% | 1.824 | 66.05% / 65.86% | 4.09 |
| Proof gates, low | 0.05000 | 0.07520 | 86.09% / 87.41% | 1.823 | 66.05% / 65.86% | 4.09 |
| Proof gates, high | 0.05000 | 0.33346 | 78.87% / 79.93% | 1.767 | 67.91% / 67.70% | 0.36 |
| Linux proof time, low | 0.05000 | 0.09245 | 86.09% / 87.41% | 1.821 | 66.05% / 65.86% | 4.09 |
| Linux proof time, high | 0.05000 | 0.20015 | 78.87% / 86.70% | 1.523 | 69.22% / 67.71% | 2.08 |
| Linux full validation, low | 0.57495 | 0.20671 | 62.44% / 51.69% | 1.645 | 75.43% / 73.97% | 2.08 |
| Linux full, high, common single-input price | 0.05000 | 0.60432 | 78.87% / 79.93% | 1.720 | 67.91% / 67.70% | 0.36 |
| Linux full validation, high | 0.57495 | 0.60432 | 62.44% / 44.92% | 1.797 | 73.45% / 70.34% | 0.36 |

The change in access occurs over a narrow range of fees. Among the extra 2025 purchases the 100 BTH wallet covered by combining two inputs at the reference price, the weighted median maximum affordable **two-input size charge was 0.12029 BTH**. For the 200 BTH wallet it was **0.24700 BTH**. The budget here is what remains after the origin charge and the invoice, subject to the 10% ceiling. An increase above the smaller group’s limit removes that purchase from its paid sample. At the higher Linux proof-time price, the smaller wallet's gross fees per opening BTH fell from 1.825 to 1.523 times the larger wallet’s. Its coverage fell by 7.21 percentage points at the same time.

On the same invoice set, the higher Linux proof-time price yielded **2.41688 BTH** in size charges per 100 buyer-days. Cutting every size price in that schedule by ten raised coverage to **98.66% and 99.99%** and reduced size-charge revenue to **0.26541 BTH**. With the smaller charges, the measured payment shapes imply 504–672 ms of Linux in-memory verification per 100 buyer-days, compared with 431–597 ms at the higher charges. These figures price a normalized set of purchases. They exclude the cost of operating a validator and do not establish a sustainable BTH price.

With full Linux validation time setting the fee, an older receipt with change cost 0.57495 BTH while a newer one cost 0.05000 BTH. Even at the lower two-input price of 0.20671 BTH, coverage fell to 62.44% and 51.69%. Raising that two-input price to 0.60432 BTH reduced larger-wallet coverage to 44.92%. At that price, an observer using the public fee and origin tags correctly classified the sender’s starting balance group in **73.45%** of completed 2025 purchases. Always using the balance group most common in training scored **58.16%**. At the reference count price those figures were 66.05% and 50.38%. The matched control held the two-input price at 0.60432 BTH and charged either single receipt 0.05000 BTH. Coverage recovered to **78.87% and 79.93%**. Giving the balance groups equal weight among completed purchases, the observer scored **67.70%** in this control and **70.34%** with the older-receipt premium. The observer recognized **35.78%** of smaller-wallet payments in the control and **89.40%** with the premium. The corresponding larger-wallet figures were **99.62%** and **51.29%**. The price changed both which invoices settled and which group the observer could recognize most often.

## Privacy and progressive incidence

The simulation crossed two fee levels, 17 schedules, two mixed-input rules, two invoice sources and three years. Of the 408 comparisons, 216 use the original count, byte, gate or proof-time schedules. The remaining 192 compare full batch costs with and without charging a premium for a single older receipt. For those 216 comparisons, at the reference level the 2025 smaller-wallet gross burden ranged from **1.522 to 1.825 times** the larger wallet’s fees per opening BTH. At one tenth of that level the range was **1.463 to 1.594 times**. Some lower ratios came with fewer completed purchases. The observer’s accuracy in the example above rose from **66.05% to 69.22%** as the higher verification price removed checkouts from the sample.

In the native-grant award replay, assign 16 confidential and 16 native senders to each balance group and scale wallet awards to the share of *all* network fees they received. **None of the 408 comparisons reached net fee parity in any of the 32 assignments**, even when the smaller wallets received the largest available awards within each route. The calculation combines historical rehearsal awards with modeled household fees and holds their allocation fractions fixed when the price changes. [Wallet award allocation method](ct-award-wallet-routing.md#can-awards-close-the-fee-gap-for-smaller-wallets) · [All purchase and award comparisons](generated/ct-verification-incidence.json)

The timing and byte measurements are for certified single-origin payments. A proposed payment combining different origins might require a different proof. The simulation uses the observed two-input class as a proxy. Every selected purchase returned change. The sample contains no certified two-input exact drain. Each modeled invoice starts with the same original portfolio, and the purchase model holds ring conditions and origin fees fixed when it reprices funding choices. The modeled 100 BTH and 200 BTH balances do not identify household wealth.

## Reproduction

Run the wallet probe in release mode. It checks committee signatures, batch inclusion, the transaction ID and the production settled-transfer verifier before timing. The sample check compares deterministic wire sizes, outputs, references and circuit metrics with the archived payments. Timings depend on the machine.

```sh
cost_dir=$(mktemp -d)
export BOTHO_CT_COST_FIXTURE="$cost_dir/public-payments.json"
export BOTHO_CT_COST_SAMPLES="$cost_dir/samples.json"
export BOTHO_CT_COST_ROUNDS=25
gzip -dc docs/research/generated/ct-verification-payments.json.gz > "$BOTHO_CT_COST_FIXTURE"
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib commands::ct1_send::funding::verification_cost::certified_payments -- --ignored --exact
python3 scripts/research/ct-economics/verification_report.py --check-samples "$BOTHO_CT_COST_SAMPLES"
python3 scripts/research/ct-economics/verification_incidence.py /path/to/diaries --check
```

The diary input consists of the three verified public archives described in the [matched-invoice study](ct-ring-checkout.md#giving-both-wallet-sizes-the-same-invoices). With the retained rehearsal packets, the [fixture collector](../../scripts/research/ct-economics/verification_fixture.py) rebuilds the public payment fixture after checking each packet signature and the digest of every file it reads.

To reproduce the node measurements, restore copies of the signed rehearsal ledgers into a fresh directory and run the node probe there. The ledger tool must support certified snapshot restore. The test uses the rehearsals’ original network identifiers on disposable local files.

```sh
export BOTHO_CT_COST_LEDGERS="$cost_dir/inputs"
export BOTHO_CT_COST_LEDGER_SAMPLES="$cost_dir/node-samples.json"
python3 scripts/research/ct-economics/verification_ledgers.py /path/to/rehearsal-packets "$BOTHO_CT_COST_LEDGERS" --ledger-tool /path/to/botho-ct1-ledger
cargo test --release --locked -p botho --features ct1 --lib ledger::store::ct_origin::settlement::verification_cost::ledger_payments -- --ignored --exact
```

The report builder accepts both platforms’ JSON outputs with `--build` for the wallet verifier and `--build-ledgers` for node validation. Run the economic replay with `--write` to calculate new scenarios after replacing the archived samples.

A follow-up replays the same certified blocks with a validator that retains verified issuance for closed epochs and tests checkout pricing at five assumed frequencies of a historical scan. [Closed-epoch validation and checkout study](ct-closed-issuance.md)
