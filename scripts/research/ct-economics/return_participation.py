"""Compare delivered fee returns and aggregate count disclosure on matched invoices."""

import argparse
from collections import defaultdict
from fractions import Fraction as F
from functools import lru_cache
import json
from math import comb

from fee_return_budget import (
    DATA,
    INCIDENCE,
    RESULT,
    TRACE,
    decimal,
    render_csv,
    restrict_interval,
)
from fee_return_cashflow import historical_budgets

OUTPUT = DATA / "ct-return-participation.csv"
THRESHOLDS = DATA / "ct-return-delivery-thresholds.csv"
# Deliberate sensitivity settings, independent of the observed invoice groups.
RATES = [(F(1), F(1)), (F(9, 10), F(9, 10)), (F(9, 10), F(1)), (F(1), F(9, 10))]


def margins(s, q, network, worst, diverted, small_rate, large_rate):
    """Small/large returns per unit of gross fees, tested at assignment extrema."""
    historical_gap, max_small, max_large = worst
    small = diverted * network * q * small_rate
    large = diverted * network * (1 - q) * large_rate
    kept = 1 - diverted
    return (
        kept * historical_gap + 2 * small - large - (3 * s - 1),
        s - kept * max_small - small,
        1 - s - kept * max_large - large,
    )


def allowed(endpoints):
    """Intersect three affine inequalities over the same policy parameter."""
    interval = F(0), F(1)
    for a, b in zip(*endpoints, strict=True):
        interval = restrict_interval(interval, a, b)
    return interval


@lru_cache(maxsize=4096)
def count_distribution(coverage, delivered, persistent, attempts):
    rate = coverage if persistent else coverage * delivered
    counts = [
        comb(attempts, k) * rate**k * (1 - rate) ** (attempts - k)
        for k in range(attempts + 1)
    ]
    if persistent:
        counts = [delivered * p for p in counts]
        counts[0] += 1 - delivered
    return counts


def count_score(training, holdout, rates, persistent, attempts=30):
    train = [
        count_distribution(c, p, persistent, attempts)
        for c, p in zip(training, rates, strict=True)
    ]
    test = [
        count_distribution(c, p, persistent, attempts)
        for c, p in zip(holdout, rates, strict=True)
    ]
    # Equal class priors and deterministic ties towards the smaller group.
    return (
        sum(test[int(b > a)][k] for k, (a, b) in enumerate(zip(*train, strict=True)))
        / 2
    )


def intersection(intervals):
    return max(lo for lo, _ in intervals), min(hi for _, hi in intervals)


def study():
    dataset = json.loads((DATA / INCIDENCE["cache"]).read_bytes())
    network, _, worst = historical_budgets(
        json.loads(TRACE.read_bytes()), json.loads(RESULT.read_bytes())
    )
    by_price = defaultdict(list)
    for case in dataset["scenarios"]:
        key = case["rule"], case["schedule"], case["unit_pico"]
        by_price[key].append(case)
    rows = []
    thresholds = []
    for (rule, schedule, unit), cases in sorted(by_price.items()):
        assert (
            len({(c["invoices"], c["miss_percent"]) for c in cases}) == len(cases) == 10
        )
        annual = []
        panels = []
        for case in cases:
            coverage = [list(map(F, y["coverage"])) for y in case["years"]]
            train = [(a + b) / 2 for a, b in zip(*coverage[:2], strict=True)]
            panels.append((train, coverage[2]))
            for y, (small_c, large_c) in zip(case["years"], coverage, strict=True):
                a, b = [
                    sum(map(F, fees.values()))
                    for fees in y["fee_bps_of_opening_per_day"]
                ]
                annual.append((a / (a + 2 * b), small_c / (small_c + large_c)))
        for diversion in (F(9, 10), F(1)):
            row = dict(
                rule=rule,
                schedule=schedule,
                unit_pico=unit,
                award_fraction=decimal(diversion),
            )
            for label, equal in (
                ("equal_delivery", True),
                ("small_delivery_if_large_collects_all", False),
            ):
                lo, hi = intersection(
                    [
                        allowed(
                            [
                                margins(
                                    s,
                                    q,
                                    network,
                                    worst,
                                    diversion,
                                    p,
                                    p if equal else 1,
                                )
                                for p in (F(0), F(1))
                            ]
                        )
                        for s, q in annual
                    ]
                )
                row["min_" + label] = decimal(lo) if lo <= hi else ""
                row["max_" + label] = decimal(hi) if lo <= hi else ""
            thresholds.append(row)
        for small_rate, large_rate in RATES:
            keep = []
            for s, q in annual:
                keep.append(
                    allowed(
                        [
                            margins(s, q, network, worst, r, small_rate, large_rate)
                            for r in (0, 1)
                        ]
                    )
                )
            lo, hi = intersection(keep)
            rows.append(
                dict(
                    rule=rule,
                    schedule=schedule,
                    unit_pico=unit,
                    small_delivery=decimal(small_rate),
                    large_delivery=decimal(large_rate),
                    feasible=int(lo <= hi),
                    min_award_fraction=decimal(lo) if lo <= hi else "",
                    max_award_fraction=decimal(hi) if lo <= hi else "",
                    worst_independent_count_balanced=decimal(
                        max(
                            count_score(a, b, (small_rate, large_rate), False)
                            for a, b in panels
                        )
                    ),
                    worst_persistent_count_balanced=decimal(
                        max(
                            count_score(a, b, (small_rate, large_rate), True)
                            for a, b in panels
                        )
                    ),
                )
            )
    return rows, thresholds


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--write", action="store_true")
    modes.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, rows in zip((OUTPUT, THRESHOLDS), study(), strict=True):
        content = render_csv(rows)
        if args.write:
            path.write_text(content)
        elif path.read_text() != content:
            raise SystemExit(f"Published {path.name} differs")


if __name__ == "__main__":
    main()
