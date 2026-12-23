"""Compare checkout charges and public observations when wallet selection policies coexist."""
import argparse
import math
from collections import Counter
from fractions import Fraction
from pathlib import Path

from epoch_inventories import BTH, COHORTS, SEEDS, population, read


def choices(panels):
    """Weight each household's two funded options using the same holdings and seed."""
    counts = Counter()
    fees = {}
    for n in COHORTS:
        for row, weight in population(panels["twenty_five", "none", n], 1, 2):
            options = [(row[key], epoch) for epoch, key in enumerate(("old_fee", "new_fee")) if row[key]]
            assert options[0] == (row["fee_pico"], row["epoch"])
            assert row["amount_pico"] == 25 * BTH
            for rule, (fee, epoch) in enumerate((options[0], min(options))):
                assert fees.setdefault(epoch, fee) == fee
                counts[n, row["seed"], rule, epoch] += weight
    assert len(set(fees.values())) == len(fees) == 2
    return counts, fees


def old_probabilities(counts, seeds):
    probabilities = {}
    for n in COHORTS:
        for rule in (0, 1):
            older, newer = (sum(counts[n, seed, rule, epoch] for seed in seeds) for epoch in (0, 1))
            assert older + newer == len(seeds) * 2**20
            probabilities[n, rule] = Fraction(older, older + newer)
    return probabilities


def crossing(probabilities):
    small, large = COHORTS
    first = probabilities[large, 0] - probabilities[small, 0]
    cheap = probabilities[large, 1] - probabilities[small, 1]
    assert cheap < 0 < first
    return first / (first - cheap)


def information(probabilities):
    # Public origin identifies the fee exactly in these uncapped 25 BTH quotes.
    # The cohort prior is one half each. All invoices have a funded quote.
    def entropy(p):
        return -sum(float(x) * math.log2(float(x)) for x in (p, 1 - p) if x)
    a, b = probabilities
    return entropy((a + b) / 2) - (entropy(a) + entropy(b)) / 2


def table(counts, fees):
    p = old_probabilities(counts, range(SEEDS))
    neutral = crossing(p)
    disclosed = [information([p[n, rule] for n in COHORTS]) for rule in (0, 1)]
    for share in (0, Fraction(1, 4), neutral, Fraction(1, 2), Fraction(3, 4), 1):
        origins = [(1 - share) * p[n, 0] + share * p[n, 1] for n in COHORTS]
        charges = [float((o * fees[0] + (1 - o) * fees[1]) / BTH) for o in origins]
        if share == neutral:
            assert origins[0] == origins[1] and information(origins) == 0
        observable = information(origins)
        known = (1 - share) * disclosed[0] + share * disclosed[1]
        assert known + 1e-12 >= observable
        yield (f"| {float(share):.2%} | {charges[0]:.6f} | {charges[1]:.6f} | "
               f"{charges[0]/100:.4%} | {charges[1]/1000:.4%} | {observable:.4f} | {known:.4f} |")
    leave_one_out = [crossing(old_probabilities(counts, [s for s in range(SEEDS) if s != i]))
                     for i in range(SEEDS)]
    yield ""
    yield (f"Omitting each of the {SEEDS} seeds in turn moved the equal-charge point from "
           f"{float(min(leave_one_out)):.2%} to {float(max(leave_one_out)):.2%}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    result = "\n".join(table(*choices(read(args.csv))))
    if args.check_report and result not in args.check_report.read_text():
        raise SystemExit("Published wallet choice comparison differs from the quote records")
    print(result)
