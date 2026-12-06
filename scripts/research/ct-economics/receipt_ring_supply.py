"""Enumerate wallet window choices for the two small receipts in the fee rehearsal."""
import argparse
from collections import Counter
from fractions import Fraction
from pathlib import Path


RECEIPTS = (17_003, 17_039, 17_076)
SMALL = RECEIPTS[1:]


def windows(tip, birth):
    # Matches botho-wallet/src/decoy_selection.rs, with the 10-block age floor.
    age = tip - birth
    width = 2 * (age * 500 // 10_000)
    for offset in range(width + 1):
        start = age - offset
        yield range(tip - (start + width), tip - max(10, start) + 1)


def feasible_offsets(age, extra_payments):
    tip = SMALL[-1] + age
    # In this epoch each block has one reward. Every extra payment creates two
    # outputs. Each actual deposit also creates a recipient and change output.
    # Exclude both real inputs from all decoy pools. A deposit's change remains.
    supply = Counter({h: 2 for h in RECEIPTS})
    supply.subtract(SMALL)

    def count(heights):
        return sum(1 + 2 * extra_payments + supply[h] for h in heights)

    # For two rings, each needs 19 available outputs and the union needs 38.
    pairs = eligible = 0
    for first in windows(tip, SMALL[0]):
        for second in windows(tip, SMALL[1]):
            pairs += 1
            if count(first) >= 19 and count(second) >= 19 and count(set(first).union(second)) >= 38:
                eligible += 1
    return Fraction(eligible, pairs)


def table_rows():
    for age in (19, 20, 179, 180, 244):
        sparse, busy = (feasible_offsets(age, extra) for extra in (0, 3))
        yield f"| {age} | {100 * sparse}% | {100 * busy}% |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    table = "\n".join(table_rows())
    print(table)
    if args.check_report and table not in args.check_report.read_text():
        raise SystemExit("Published ring eligibility differs from the enumerated windows")
