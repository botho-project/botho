# Reusing closed-epoch issuance during confidential validation

On Linux, the validator took **595.1 ms** to admit, propose, validate and commit the first closed-epoch payment. The candidate took **283.6 ms**. For the next payment using that epoch, the same four stages fell from **567.4 to 149.8 ms**. Both builds produced identical fees, funding digests and issuance values for all seven certified payments. All three closing state roots reproduced on macOS and Linux.

The node computes the supply for an origin epoch by checking accepted block headers, native bodies, payout contexts and confidential batch commitments. A completed epoch’s issuance is fixed, and ordinary block production appends new history. The candidate retains up to 32 verified epoch totals per opened ledger. Each total belongs to a committed LMDB revision. The node can carry totals through an immediately adjacent local commit that preserves the historical records. A revision it cannot account for, an evicted result or a reopened ledger requires another scan. Current epochs use the existing issuance calculation. Every payment still verifies its funding records, proof, signatures and spent inputs at its own parent.

## Validation replay

Both builds used the same test driver on the same Apple M3 Ultra. Linux ran in an arm64 Ubuntu container with the database files on its own filesystem. The three isolated replay histories contain 329 certified blocks and seven payments. Each trial started from the original checkpoint and verified every certificate, transaction identity and closing state root. A separate replay obtained the funding context twice through the ledger method used by the wallet RPC and verified each original signed payment against both results. The collector compares its exact fee, funding digest and issuance across both builds and platforms. Five of those issuance values are also available in the earlier signed payment captures. Five payments referenced an open epoch and two referenced the same closed epoch in adjacent blocks.

The four measured stages are mempool admission, saving the validated proposal, validating the proposed block and applying its archived certificate. The table reports the median of three sums for continuous operation. A fourth trial reopened the local ledger before each payment. The batch columns come from 11 pairs of validations of exactly the same payment. The first validation in each pair used a fresh ledger handle sharing the same open LMDB environment. The second retained that handle. The operating system could keep database pages resident throughout. These timings exclude fee review, network delivery and reaching agreement among validators.

| Payment height | Inputs | Linux batch, first / repeat (ms) | Linux four stages, before / after (ms) | macOS four stages, before / after (ms) | Linux four stages after reopening (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 6307540 | 2 | 42.2 / 42.2 | 869.8 / 873.7 | 868.1 / 867.2 | 858.8 |
| 6307546 | 2 | 42.1 / 42.2 | 194.5 / 195.7 | 189.5 / 190.7 | 195.7 |
| 17003 | 1 | 10.2 / 10.1 | 483.6 / 471.6 | 474.7 / 472.8 | 465.6 |
| 17039 | 1 | 10.2 / 10.2 | 134.6 / 135.4 | 140.9 / 139.2 | 137.4 |
| 17076 | 1 | 10.2 / 10.1 | 135.6 / 134.8 | 140.3 / 139.5 | 137.6 |
| 17322 | 2 | 123.5 / 19.2 | 595.1 / 283.6 | 670.7 / 285.5 | 286.5 |
| 17323 | 1 | 116.9 / 13.1 | 567.4 / 149.8 | 663.6 / 153.0 | 258.7 |

At height 17,323, Linux admission took 118.4 ms in the baseline and 13.9 ms in the continuous candidate run. After reopening the ledger, admission took 121.7 ms. The candidate then reused the result during the remaining stages. The two historical payments paid 0.506442450944 and 0.603079215104 BTH in both builds.

## Checkout coverage and disclosure

The previous study priced two mixed-input options by the measured validator work of certified single-origin transfers. Here the validator’s cold and repeat batch times set two cost observations for each closed-origin payment. Each scenario takes a fixed weighted mean of those observations and applies the same rate to each modeled buyer. Validators can have different cache contents at the same tip. The candidate computes the transaction’s actual fee under the existing consensus rule, independently of its local timing. Open-origin costs stay fixed across scenarios. The model holds the ordinary newer receipt’s fee at 0.050 BTH in the reference comparison. A separate fee level divides that charge by ten. The assumed frequency of a fresh historical scan is a sensitivity parameter. Actual node cache use depends on traffic, restarts and intervening database writes.

| Closed-epoch lookups needing a scan | Older single-input floor (BTH) | Two-input floor (BTH) | Purchases covered, 100 / 200 BTH | Fee burden ratio | Fee/tag guess, equal group weights |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0% | 0.06471 | 0.20791 | 70.02% / 78.03% | 1.491 | 69.96% |
| 25% | 0.19250 | 0.22299 | 62.44% / 50.32% | 1.807 | 76.63% |
| 50% | 0.32029 | 0.35153 | 62.44% / 44.92% | 1.896 | 72.18% |
| 75% | 0.44808 | 0.48008 | 62.44% / 44.92% | 1.823 | 70.63% |
| 100% | 0.57587 | 0.60862 | 62.44% / 44.92% | 1.797 | 70.34% |

The table gives the same 2025 lower-group invoices to 100 and 200 BTH wallets and uses individually weighted input factors. The observer trains on 2023–24 completions and receives only the fee and output origin tag. The displayed score gives both balance groups equal weight among completed purchases. The two-input floor uses the higher of the certified two-input costs recorded at the stated scan frequency.

Using the always-scan price, the two wallets covered **62.44% and 44.92%** of invoices. At the repeat-lookup price they covered **70.02% and 78.03%**. The observer’s equal-group accuracy was 70.34% with every lookup scanned, 76.63% at a one-in-four scan rate and 69.96% with every lookup reused. The similar endpoints conceal a switch in which group the observer recognized. At the repeat-lookup price it correctly classified 40.47% of completed smaller-wallet purchases and 99.46% of larger-wallet purchases. At the always-scan price those rates were 89.40% and 51.29%. The smaller wallet’s gross fees per opening BTH were 1.797 and 1.491 times the larger wallet’s at those two prices.

The study tested 480 comparisons across both invoice groups, two mixed-input rules, two fee levels, two platforms, two possible two-input costs, five scan rates and three diary years. In every comparison the smaller wallet paid more in net fees per opening BTH at equal confidential adoption, even under its most favorable historical award assignment. The gross fee ratios ranged from 1.467 to 2.170. Awards come from the native rehearsal and their shares are held fixed as fees change. Opening balances represent modeled portfolios. Mixed-origin proof costs and the frequency with which a deployed node would repeat the scan remain unmeasured.

## Reproduction

Build the parent revision `05f9a6c31ce095a8777bc54339413bd8e4fcafe4` and the candidate in separate checkouts with the same compiler. Copy the candidate’s test-only `botho/src/ledger/store/ct_origin/settlement/verification_cost.rs` into the parent checkout. Restore the three public rehearsal ledgers as described in the [verification cost study](ct-verification-cost.md#reproduction). Set `BOTHO_CT_COST_LEDGERS` to that directory. In each checkout run the following commands for the appropriate platform and version. Each run requires writable temporary space alongside the restored ledgers.

```sh
probe=ledger::store::ct_origin::settlement::verification_cost
for run in 1 2 3; do
  BOTHO_CT_VALIDATION_SAMPLES="$raw_dir/$platform-$version-lifecycle-$run.json" cargo test --release --locked -p botho --features ct1 --lib "$probe::payment_validation_lifecycle" -- --ignored --exact
done
BOTHO_CT_VALIDATION_REOPEN=1 BOTHO_CT_VALIDATION_SAMPLES="$raw_dir/$platform-$version-reopen.json" cargo test --release --locked -p botho --features ct1 --lib "$probe::payment_validation_lifecycle" -- --ignored --exact
BOTHO_CT_VALIDATION_SAMPLES="$raw_dir/$platform-$version-batch.json" cargo test --release --locked -p botho --features ct1 --lib "$probe::cold_and_warm_batches" -- --ignored --exact
BOTHO_CT_VALIDATION_SAMPLES="$raw_dir/$platform-$version-terms.json" cargo test --release --locked -p botho --features ct1 --lib "$probe::wallet_payment_terms" -- --ignored --exact
```

The collector takes `darwin` and `linux` as platform names and `baseline` and `candidate` as versions. Run `python3 scripts/research/ct-economics/closed_issuance.py --collect "$raw_dir"` to regenerate the measurement archive. To reproduce the published fee and privacy results from the frozen measurements, run `python3 scripts/research/ct-economics/closed_issuance.py --check /path/to/diaries`. [Paired measurements and certified roots](generated/ct-closed-issuance-measurements.json) · [Matched-invoice comparisons](generated/ct-closed-issuance-incidence.json)
