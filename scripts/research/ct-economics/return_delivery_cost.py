"""Charge the cost of periodic confidential payouts to the same award pool."""

import argparse
from collections import defaultdict
from fractions import Fraction as F
import json
from math import ceil

from fee_return_budget import DATA, INCIDENCE, RESULT, TRACE, decimal, render_csv
from fee_return_cashflow import historical_budgets
from return_participation import allowed, intersection

PERIODS = (1, 7, 30, 90)
PERIOD_TABLE = DATA / "ct-return-periods.csv"
THRESHOLD_TABLE = DATA / "ct-return-period-thresholds.csv"
ACCESS_TABLE = DATA / "ct-return-period-access.csv"


def constraints(
    network, worst, small_fee_share, small_purchase_share, cost, diverted, usable=(1, 1)
):
    """Vary one of redirection, frequency or usable share, holding the others fixed."""
    kept = 1 - diverted
    remaining = diverted * network - cost
    small = remaining * small_purchase_share * usable[0]
    large = remaining * (1 - small_purchase_share) * usable[1]
    old_gap, high_small, high_large = worst
    return (
        remaining,
        kept * old_gap + 2 * small - large - (3 * small_fee_share - 1),
        small_fee_share - kept * high_small - small,
        1 - small_fee_share - kept * high_large - large,
    )


def period_bounds(rows, network, worst, diversion):
    """Allowed reciprocal periods from zero (costless delivery) to one daily payout."""
    intervals = [
        allowed(
            [
                constraints(network, worst, s, q, cost * freq, diversion)
                for freq in (0, 1)
            ]
        )
        for s, q, cost in rows
    ]
    low, high = intersection(intervals)
    if high <= 0 or high < low:
        return None
    days = ceil(1 / high)
    if F(1, days) < low:
        return None
    return days


def study():
    network, _, worst = historical_budgets(
        json.loads(TRACE.read_bytes()), json.loads(RESULT.read_bytes())
    )
    dataset = json.loads((DATA / INCIDENCE["cache"]).read_bytes())
    grouped = defaultdict(list)
    for case in dataset["scenarios"]:
        for annual in case["years"]:
            low, high = [
                sum(map(F, x.values())) for x in annual["fee_bps_of_opening_per_day"]
            ]
            small = low / (low + 2 * high)
            c1, c2 = map(F, annual["coverage"])
            share = c1 / (c1 + c2)
            daily = F(annual["gross_bth_per_100_days"]) / 100
            assert abs(daily - (low + 2 * high) / 200) < F(1, 10**9)
            for output_shape in ("single_exact", "single_change"):
                cost = F(case["floors_pico"][output_shape], 10**12) / daily
                grouped[
                    (case["rule"], case["schedule"], case["unit_pico"], output_shape)
                ].append((small, share, cost))
    periods = []
    thresholds = []
    access = []
    for (rule, schedule, unit, shape), rows in sorted(grouped.items()):
        assert len(rows) == 30
        key = dict(rule=rule, schedule=schedule, unit_pico=unit, payout=shape)
        for days in PERIODS:
            lo, hi = intersection(
                [
                    allowed(
                        [
                            constraints(network, worst, s, q, cost / days, r)
                            for r in (F(0), F(1))
                        ]
                    )
                    for s, q, cost in rows
                ]
            )
            periods.append(
                dict(
                    **key,
                    days=days,
                    feasible=int(lo <= hi),
                    min_redirected_awards=decimal(lo) if lo <= hi else "",
                    max_redirected_awards=decimal(hi) if lo <= hi else "",
                )
            )
            for r in (F(9, 10), F(1)):
                for condition in ("both_equal", "larger_all"):
                    endpoints = (
                        [(0, 0), (1, 1)]
                        if condition == "both_equal"
                        else [(0, 1), (1, 1)]
                    )
                    lo, hi = intersection(
                        [
                            allowed(
                                [
                                    constraints(
                                        network, worst, s, q, cost / days, r, fractions
                                    )
                                    for fractions in endpoints
                                ]
                            )
                            for s, q, cost in rows
                        ]
                    )
                    access.append(
                        dict(
                            **key,
                            days=days,
                            redirected_awards=decimal(r),
                            condition=condition,
                            feasible=int(lo <= hi),
                            min_smaller_usable=decimal(lo) if lo <= hi else "",
                            max_smaller_usable=decimal(hi) if lo <= hi else "",
                        )
                    )
        for r in (F(9, 10), F(1)):
            days = period_bounds(rows, network, worst, r)
            thresholds.append(
                dict(
                    **key,
                    redirected_awards=decimal(r),
                    fewest_whole_days=days if days else "",
                )
            )
    return periods, thresholds, access


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, rows in zip(
        (PERIOD_TABLE, THRESHOLD_TABLE, ACCESS_TABLE), study(), strict=True
    ):
        content = render_csv(rows)
        if args.write:
            path.write_text(content)
        elif path.read_text() != content:
            raise SystemExit(f"Published {path.name} differs")
