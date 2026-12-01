# bth-ct-demurrage-reference

Inactive, test-only research crate: an exact-integer R1CS encoding of the CT
demurrage charge, plus randomized Bulletproofs prove/verify experiments. It is
not production proof code, consensus validation, or an accepted ADR. CI runs it
in `Workspace Build` (`cargo test --locked --release -p
bth-ct-demurrage-reference`).

The [wallet transfer experiment](WALLET-TRANSFER.md) spends ordinary encrypted
outputs through the combined protocol-10 proof and measures exact-height
transfers on native, browser and mobile runtimes.

## Current exact relation

For full-u64 amount, factor, elapsed and year, and a u32 rate:

```text
p      = clamp(factor, 1000, 6000) - 1000
charge = 0                                             if year = 0
         min(u64::MAX, floor(value * rate * p * elapsed
                            / (50_000_000 * year)))     otherwise
```

Capitalized reset is the positive difference of independently capped input and
output horizon charges. Monotonicity under factor clamping preserves the
production raw-factor early return. Settled spend is the maximum of accrued
and capitalized charge; the fixed spend horizon is checked against production
`SETTLEMENT_HORIZON_BLOCKS`. Differential tests and proof fixtures use the live
`bth_cluster_tax` functions. The frozen `src/legacy_kernel.rs`, including its
historical commentary, is retained only for an explicit old-versus-exact
short-hold discriminator: maximum amount, equal factors 6000, elapsed 1,
rate 200 and year 6,307,200 give exact charge **58,494,241,735**, legacy zero,
and capitalized difference zero. An actual arithmetic proof covers that case.

Each exact division uses `c64`, `excess147`, `remainder90` and `complement90`:
`N = D*(c+excess)+remainder`, `remainder+complement = D-1`, and
`c*excess = u64::MAX*excess`. Year zero uses public coefficient zero and
`D=1`. `Candidate` supplies canonical witnesses; the verifier's `CircuitLayout`
is constructed independently from public parameters. Tests bound both sides
of every equation for arbitrary ranged assignments, including invalid ones,
and generate in-range malformed proofs that the cryptographic verifier rejects.

The original uniform-rate experiment uses the identifier
`botho/inactive/demurrage-exact-9-v1`. The split-rate experiment uses
`botho/inactive/demurrage-split-rate-10-v1`. Its prover and verifier derive
the holding and exit rates from the mainnet policy mirror at the inclusion
height. The holding rate prices the elapsed term. The exit rate prices both
horizon terms. The single-input transcript, combined transcript and ownership
statement bind the relation identifier, height and both rates. The combined
verifier checks the inclusion height supplied by its caller against every
input and uses the five-second reference year and five-year settlement horizon.

At height 1, the 16-input fixture proves a 0.1 BTH exit charge on its first
one-BTH input at factors 6000 and 1000. A one-BTH input held in class at
factor 6000 incurs zero at height 6,307,199. At 6,307,200, one reference
year of holding incurs 0.02 BTH. These are the individual charges before
the experimental fee bucket and base fee. The fixtures use synthetic
rings and supplied factors. Authentication of ring ages and cluster wealth,
the CT aggregation rule, and independent construction review remain open.

The current allocation formulas are 1,557 range bits plus five products per
input: **1,562 multipliers and 3,140 constraints**, checked against actual
prover/verifier allocations. For `n` inputs and `m` outputs, the combined
circuit has `1562*n + 64*m + 136` multipliers and
`3140*n + 129*m + 275` constraints. Ownership uses the same arithmetic circuit.
Existing allocation and section-size ceilings remain unchanged.

## Current review and resource evidence (#1914)

[RESOURCES.md](RESOURCES.md), [COMBINED.md](COMBINED.md),
[OWNERSHIP.md](OWNERSHIP.md), and their retained manifests, reviews and captures
remain historical evidence for the pre-9.0.0 quantized circuit. They have not
been regenerated or relabeled as exact-relation evidence.

[EXACT-RELATION-REVIEW.md](EXACT-RELATION-REVIEW.md) and its
[source manifest](exact-relation-review-sources.json) provide #1953's independent,
source-pinned derivation of the exact allocator in both directions, including
strict bounds and conditional ownership/composition obligations. The review
records primary-reference provenance and precise applicability limits.
[EXACT-RESOURCES.md](EXACT-RESOURCES.md) and its
[measurement index](exact-measurements.json) provide #1954's fresh arithmetic and
macOS ownership captures plus the complete source-matched Linux workflow artifact.
Both matrices retain eight processes/thirteen composed proofs, unchanged limits,
raw logs/RSS, Cargo identities and original plus supplemental source archives.
The report maps implementation #1952, review #1953 and measurements #1954 to their
separate delivered sources; [check_exact_resources.py](check_exact_resources.py)
validates the new evidence without changing historical validation.
Finite tests and allocation counts establish no cryptographic security proof,
formal Rust/R1CS equivalence theorem, or activation claim. No new Lean theorem
or production policy change is included.
