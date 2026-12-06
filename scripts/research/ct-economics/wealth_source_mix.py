"""Separate a household's balance from the source of funds used for one purchase."""

import argparse
from collections import Counter
import csv
from fractions import Fraction
import json
import math
from pathlib import Path

from settled_fee_returns import (
    BTH,
    BUDGET,
    CAPSULE,
    OLD,
    STUDIES,
    baskets,
    household_costs,
)

SMALL = 100 * BTH
LARGE = (125 * BTH, 150 * BTH, 200 * BTH)
PAIRS = 100


def tagged_checkouts():
    with (STUDIES / "ct-mixed-invoice-prices.csv").open() as f:
        records = {
            (int(r["old_pico"]), r["output_policy"]): (
                int(r["old_ppm"]),
                int(r["new_ppm"]),
            )
            for r in csv.DictReader(f)
            if r["rule"] == "hidden"
        }
    result = {}
    for dest, policy, legs in baskets():
        tags = [(0, 0) if policy == "flat" else records[old, policy] for old in OLD]
        result[dest, policy] = [(legs[i], *tags[i]) for i in range(2)]
    return result


def bit_gain(q):
    def term(p):
        return float(p) * math.log2(float(p)) if p else 0.0

    return 1 + term(q) + term(1 - q)


def counted_observation(keys, aligned):
    # Every pair has one household in each wealth group and one of each basket.
    public = Counter()
    for group in (0, 1):
        public[group, keys[group]] += aligned
        public[group, keys[1 - group]] += PAIRS - aligned
    total = 2 * PAIRS
    successes = 0
    bits = 0.0
    for observation in set(keys):
        counts = [public[group, observation] for group in (0, 1)]
        successes += max(counts)
        for n in counts:
            if n:
                bits += n / total * math.log2(2 * n / sum(counts))
    return Fraction(successes, total), bits


def simulate(capsule):
    assert min(SMALL, *LARGE) >= max(BUDGET)
    public = tagged_checkouts()
    for dest, policy, rates, _, _ in household_costs(capsule):
        costs = [r * b for r, b in zip(rates, BUDGET)]
        low, high = costs
        assert 0 < low <= high
        signature = public[dest, policy]
        for large in LARGE:
            ratio = Fraction(large, SMALL)
            # Equality between the two groups' expected net-fee/balance rates.
            threshold = (
                (ratio * high - low) / ((1 + ratio) * (high - low))
                if high > low
                else None
            )
            first = None
            for aligned in range(PAIRS + 1):
                q = Fraction(aligned, PAIRS)
                small_charge = (aligned * low + (PAIRS - aligned) * high) / PAIRS
                large_charge = (aligned * high + (PAIRS - aligned) * low) / PAIRS
                assert small_charge + large_charge == low + high
                fair = small_charge / SMALL <= large_charge / large
                assert fair == (threshold is not None and q >= threshold)
                accuracy, bits = counted_observation(signature, aligned)
                distinct = signature[0] != signature[1]
                assert accuracy == (max(q, 1 - q) if distinct else Fraction(1, 2))
                assert math.isclose(
                    bits, bit_gain(q) if distinct else 0.0, abs_tol=1e-12
                )
                if fair and first is None:
                    first = (aligned, accuracy, bits)
                if q == Fraction(1, 2):
                    assert accuracy == Fraction(1, 2) and bits == 0
                    assert small_charge / SMALL == ratio * large_charge / large
            if first:
                assert threshold <= 1 and first[0] == math.ceil(threshold * PAIRS)
            else:
                assert high / low < ratio
            yield dest, policy, large, threshold, first


def tables():
    results = list(simulate(json.loads(CAPSULE.read_bytes())))
    assert len(results) == 2 * 6 * len(LARGE)
    yield "| Supplier terms | Checkout policy | 100 vs 125 BTH | 100 vs 150 BTH | 100 vs 200 BTH |"
    yield "|---|---|---:|---:|---:|"
    policies = dict.fromkeys((d, p) for d, p, _, _, _ in results)
    for dest, policy in policies:
        cells = []
        for d, p, _, threshold, first in results:
            if (d, p) != (dest, policy):
                continue
            cells.append(f"{float(threshold) * 100:.2f}%" if first else "Unattainable")
        yield "| " + " | ".join([dest, policy, *cells]) + " |"
    yield ""
    yield "| Supplier terms | Checkout policy | Larger balance | Aligned pairs out of 100 | Wealth guesses correct | Wealth information per checkout |"
    yield "|---|---|---:|---:|---:|---:|"
    for dest, policy, large, _, first in results:
        if first:
            n, accuracy, bits = first
            yield f"| {dest} | {policy} | {large // BTH} BTH | {n} | {float(accuracy) * 100:.0f}% | {bits:.3f} bits |"


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--check-report", type=Path)
    args = ap.parse_args()
    output = "\n".join(tables())
    if args.check_report:
        saved = (
            args.check_report.read_text()
            .split("<!-- mix tables -->\n")[1]
            .split("\n<!-- /mix tables -->")[0]
        )
        assert output == saved
    else:
        print(output)


if __name__ == "__main__":
    main()
