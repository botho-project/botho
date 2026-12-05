# Confidential payout enrollment, household fees and source privacy

A wallet’s ability to collect payouts changes who bears the fee. For households starting with 100 BTH in confidential outputs, 64-block enrollment batches produced a **1.86% net gain** on opening wealth when everyone participated. When half the smaller households enrolled and all larger households did, the smaller group had a **1.07% net cost**. The same 5 BTH purchases cleared at the same fees in both runs. A separate replay of 800 certified rehearsal blocks found that a batch waiting for 16 distinct payments would still be open at shutdown. These results leave both the payout rule and the mixed-input fee rule open.

## Who receives the proceeds

Twenty households start with 100 BTH each and twenty with 1,000 BTH each. A separate miner receives block rewards. Each household makes six 5 BTH purchases over 4,939 blocks using the candidate per-input charge. Each row below pools 16 draw seeds. The full grid covers two funding inventories, five batch widths and three participation patterns, for 480 histories and 115,200 funded payments. Transactions, selections and debits are paired with the previous study. Opening funds, purchases, change and awards remain eligible throughout the historical-output age window, including after a spend, when they meet the applicable registration and value requirements. Wallets hold their awards throughout the experiment. [Funded household model](ct-fee-beneficiaries.md)

| Opening funds | Batch in blocks | Wallets enrolling | Expected payout share, smaller / larger / miner | Realized net cost, smaller / larger | Private draw opportunities retained |
|---|---:|---|---|---|---:|
| Ten confidential outputs per wallet | 1 | All | 14.05% / 14.08% / 71.87% | −2.28% / 5.14% | 100.00% |
| Same | 16 | All | 13.99% / 14.10% / 71.91% | −1.99% / 5.06% | 100.00% |
| Same | 64 | All | 13.92% / 13.96% / 72.13% | −1.86% / 5.14% | 99.28% |
| Same | 64 | Half smaller, all larger | 7.75% / 15.45% / 76.80% | 1.07% / 4.99% | 74.40% |
| Same | 256 | All | 13.23% / 13.10% / 73.67% | −1.85% / 5.21% | 88.89% |
| Same | 1,024 | All | 7.11% / 7.15% / 85.74% | 1.46% / 5.47% | 75.56% |
| Native outputs of 10 BTH each | 64 | All | 6.67% / 51.05% / 42.28% | 4.27% / 0.25% | 97.83% |

Net cost is fees paid less payouts received, divided by that group’s opening wealth. The small and large groups open with 2,000 and 20,000 BTH in total. Expected shares weight each actual payout pool by the tier’s fraction of that draw’s eligible tickets. Realized net cost uses the winners actually drawn. Opportunities count a private output once per draw at which its true value and age qualify. Participation is fixed by wallet for the entire run. The two opening inventories illustrate how strongly denominations and existing native tickets can affect the sign of redistribution. [All expected and realized shares](generated/ct-enrollment-households.csv)

## What an observer learns

The current public draw can be recomputed from its seed and candidate order. If the candidate IDs are source outpoints, reproducing the draw recovers the winning payment and output index even when those fields are omitted from the award. Under the previous source-linked simulation, winners identified 24.73% of all qualifying private outputs at least once in the all-private opening inventory. [Payout and ledger observations](ct-fee-beneficiaries.md)

This experiment instead assumes a public roster of enrolled source outpoints in each batch and a separate roster of tickets, privately assigned one-to-one. Participation and the batch membership of each source are public. Drawing a ticket reveals its batch, and repeat awards identify the same ticket. All tickets from a fixed width share the same eligibility interval, from the last possible birth block plus 720 through the first possible birth block plus 10,000. Early members wait longer, and later members expire earlier. Two different test assignments produced identical public registration and draw traces with different private award balances. The deterministic simulation seeds are published for reproduction. A deployment would need a cryptographic implementation of the hidden mapping.

With one-block batches and full participation, **685 of 685** distinct winning tickets from purchases or change pointed to exactly one source transaction. Each had two possible outputs. The initial grants are excluded from this denominator because 40 synthetic grant transactions share height zero. With 64-block batches the 663 winning purchase or change tickets each had at least 16 possible source transactions in the dense simulation. These counts describe the public roster alone. They give an upper bound on source ambiguity because an observer could have additional timing, ownership or network information. [Registry and trace check](../../botho/tests/common/payout_enrollment.rs)

## How much traffic the rehearsal supplied

The committee reader authenticated the header, parent and stored body of every block from 17,003 through 17,802. The four-of-five certificates covered 14 ordinary payments and 28 outputs. In a one-block batch, all 14 payments were the only possible source transaction for either of their tickets. The four fully observed, nonempty 16-block windows had 2, 2, 2 and 5 payments. The two fully observed, nonempty 64-block windows had 4 and 5. Both 256-block windows containing observed payments crossed an observation boundary, as did both nonempty 1,024-block windows. The rehearsal used scheduled payments and a single mining wallet. Launch traffic and the number of independent participants remain unknown. [Certified heights, bin counts and partial windows](generated/ct-enrollment-traffic.json)

A second calculation starts with an empty batch at height 17,003 and seals it after a minimum number of distinct incoming transactions, assuming all qualifying outputs enroll. Blocks until sealing exclude the subsequent 720-block maturity wait.

| Transactions needed | Batches sealed | Longest wait to seal among closed batches | Payments still pending at shutdown |
|---:|---:|---:|---:|
| 4 | 3 | 740 blocks | 2 |
| 8 | 1 | 768 blocks | 6 |
| 16 | 0 | — | 14, oldest waiting 789 blocks |

For the eight-transaction rule, the earliest receipt arrived at 17,013. The batch sealed at 17,781 and could first enter a draw at 18,501, beyond the observed tip. Only the first four-transaction batch reached eligibility during the interval. Even many distinct transactions can belong to one wallet.

## What changes at higher traffic

Botho’s 72-hour protocol 10 endurance run provides a measured payment schedule with 21,880 campaign transfers in 6,600 occupied blocks. For every transfer the archived controller recorded the same transaction and inclusion height from all five validators. The separate 360 rehearsal transfers are excluded. The payments used the public protocol. For this sensitivity test, either all campaign transfers supply private sources or a seeded sample of 10% or 1% does. The two lower rates pool 16 matched samples. [Archived campaign and ledger evidence](../operations/testnet-stress-evidence/2026-11-26-x2-endurance.json) · [Block arrival counts](generated/ct-enrollment-campaign-counts.json)

| Assumed private use | Median potential source transactions in a 64-block batch | Transactions alone in a full 64-block batch | Wait for a 16-transaction batch to seal, median / 95th percentile |
|---:|---:|---:|---:|
| 100% | 173 | 0 of 21,625 | 2 / 5 blocks |
| 10% | 22 | 0 of 34,376 | 20 / 59 blocks |
| 1% | 3 | 452 of 3,479 (13.0%) | 200 / 645 blocks |

A fixed-window count weights each observed source transaction once and excludes both partial observation windows. The adaptive rule starts empty at the first campaign payment. Its wait is measured for each transaction in a sealed batch and excludes the 720-block maturity delay. At 1% adoption, 134 of 3,526 sampled transactions were still pending at the end of their respective runs. Participants in an actual launch may use the private path in correlated groups. This replay measures timing under independent sampling and counts transactions, which can share an owner. [Complete results, including pending counts](generated/ct-enrollment-campaign.json)

## What the minimum-value proof costs

Each of the 28 authenticated output commitments supported a separate 64-bit Bulletproof that its amount was at least 1,000,000 picocredits. The verifier subtracts the floor using Botho’s asset-zero value generator and verifies a range proof on the adjusted commitment. The original payment must already establish a valid unsigned 64-bit amount. The transcript binds the network, genesis, source transaction, output index, original commitment and threshold. Each proof was **672 bytes**, or **1,344 bytes** for a two-output payment before framing. The ARM64 macOS release build took a median 6.48 ms to generate and 0.95 ms to verify each proof in one 28-output run. Generator initialization and wallet recovery are outside those timings. [Public records, proofs and verifier](../../scripts/research/ct-demurrage/tests/ticket_floor.rs)

The detached proof identifies the source. A private enrollment design still needs to authenticate source membership, eligibility and ownership together, enforce one ticket per eligible output, and deliver a recoverable award without tying a ticket to a later spend. The study assumes perfect assignment privacy, free enrollment, no missed registration among participating wallets, no network metadata and candidate counts below the production cap. The costs of those requirements remain unmeasured. An ordinary payment must preserve its single informed approval, including time to read the fee. Wallet availability, automatic enrollment, catch-up after downtime and forgone payouts need end-to-end measurement before a policy choice.

## Reproduction

From the repository root, run the funded study and the public proof controls using the pinned Rust toolchain. The checked-in fixtures need no wallet data. macOS and Linux ARM64 produced identical raw simulation results (SHA-256 `c4ce3cca363f16dcf41d5b3a725ed7ffe0ebe519c00b239be49d5769c472a7ba`) and reproduced the earlier household baseline byte for byte.

```sh
workdir=$(mktemp -d)
cargo test --locked --release -p bth-ct-demurrage-reference --test ticket_floor
BOTHO_ENROLLMENT_RESULT="$workdir/runs.json" cargo test --locked --release -p botho \
  --test ct_household_beneficiaries payout_enrollment::funded_enrollment_sweep -- --ignored --exact
python3 scripts/research/ct-economics/payout_enrollment.py "$workdir/runs.json" \
  docs/research/generated/ct-enrollment-traffic.json "$workdir/households.csv" "$workdir/summary.json"
cmp "$workdir/households.csv" docs/research/generated/ct-enrollment-households.csv
cmp "$workdir/summary.json" docs/research/generated/ct-enrollment-traffic.json
```

The historical-traffic sensitivity runs from the checked-in block counts. To re-extract them, pass `--extract-journal /path/to/journal.sqlite` to the same script with a scratch path for its first argument. The journal comes from the controller archive identified in the endurance evidence.

```sh
python3 scripts/research/ct-economics/enrollment_traffic.py docs/research/generated/ct-enrollment-campaign-counts.json "$workdir/campaign.json"
cmp "$workdir/campaign.json" docs/research/generated/ct-enrollment-campaign.json
```

To verify the traffic input independently, unpack the previous signed rehearsal packet into the scratch directory. Set `packet` to the prior packet’s absolute path. The replay authenticates all 800 blocks, checks the roster against the reviewed payments and extracts the public records used by the floor verifier. [Ledger unpacking instructions](ct-fee-beneficiaries.md#reproduce-the-certified-draws)

```sh
export BOTHO_BENEFICIARY_LEDGER="$workdir/ledger" BOTHO_REGISTRATION_PACKET="$packet"
export BOTHO_REGISTRATION_TRAFFIC="$workdir/traffic.json" BOTHO_REGISTRATION_PUBLIC="$workdir/public-receipts.bin"
cargo test --locked --release -p botho --features ct1 --lib beneficiary_replay::certified_registration_traffic -- --ignored
cmp "$workdir/public-receipts.bin" scripts/research/ct-demurrage/tests/fixtures/ticket-floor/public-receipts.bin
python3 scripts/research/ct-economics/payout_enrollment.py "$workdir/runs.json" "$workdir/traffic.json" \
  "$workdir/households.csv" "$workdir/summary.json"
cmp "$workdir/summary.json" docs/research/generated/ct-enrollment-traffic.json
```
