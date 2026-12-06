"""Price the extra input when a customer spends a periodic return beside another receipt."""

import argparse
from collections import defaultdict
from fractions import Fraction as F
import json
from math import ceil

from fee_return_budget import DATA, INCIDENCE, RESULT, TRACE, decimal, render_csv
from fee_return_cashflow import historical_budgets
from return_participation import allowed, intersection

COST = DATA / "ct-return-redemption-cost.csv"
FREQUENCY = DATA / "ct-return-redemption-frequency.csv"


def margins(network, worst, s, q, transport, smaller_cost, larger_cost, redirected):
    remaining = redirected * network - transport
    small = q * remaining - smaller_cost
    large = (1 - q) * remaining - larger_cost
    kept = 1 - redirected
    gap, high_small, high_large = worst
    return (
        remaining,
        small,
        large,
        kept * gap + 2 * small - large - (3 * s - 1),
        s - kept * high_small - small,
        1 - s - kept * high_large - large,
    )


def bounds(network, worst, panels, endpoints):
    return intersection(
        [
            allowed(
                [
                    margins(
                        network, worst, s, q, t * freq, a * freq, b * freq, fraction
                    )
                    for freq, fraction in endpoints
                ]
            )
            for s, q, t, a, b in panels
        ]
    )


def study():
    network, _, worst = historical_budgets(
        json.loads(TRACE.read_bytes()), json.loads(RESULT.read_bytes())
    )
    raw = json.loads((DATA / INCIDENCE["cache"]).read_bytes())
    rows = defaultdict(list)
    for case in raw["scenarios"]:
        price = case["floors_pico"]
        # One receipt already funds the next purchase with change. Joining
        # the return replaces that route with a two-input payment with change.
        add = {
            kind: F(price["two_inputs"] - price[field], 10**12)
            for kind, field in (("active", "single_change"), ("closed", "older_change"))
        }
        for year in case["years"]:
            low, high = (
                sum(map(F, fees.values()))
                for fees in year["fee_bps_of_opening_per_day"]
            )
            s = low / (low + 2 * high)
            a, b = map(F, year["coverage"])
            q = a / (a + b)
            pair_daily = 2 * F(year["gross_bth_per_100_days"]) / 100
            sponsor = 2 * F(price["single_change"], 10**12) / pair_daily
            for small in ("active", "closed"):
                for large in ("active", "closed"):
                    key = (
                        case["rule"],
                        case["schedule"],
                        case["unit_pico"],
                        small,
                        large,
                    )
                    rows[key].append(
                        (
                            s,
                            q,
                            sponsor,
                            add[small] / pair_daily,
                            add[large] / pair_daily,
                        )
                    )

    costs, frequency = [], []
    for (rule, price, unit, small, large), panels in sorted(rows.items()):
        assert len(panels) == 30
        key = dict(
            rule=rule,
            schedule=price,
            unit_pico=unit,
            small_base=small,
            large_base=large,
        )
        for days in (7, 30, 90):
            lo, hi = bounds(network, worst, panels, [(F(1, days), r) for r in (0, 1)])
            costs.append(
                dict(
                    **key,
                    days=days,
                    feasible=int(lo <= hi),
                    min_redirected=decimal(lo) if lo <= hi else "",
                    max_redirected=decimal(hi) if lo <= hi else "",
                )
            )
        for r in (F(9, 10), F(1)):
            lo, hi = bounds(network, worst, panels, [(freq, r) for freq in (0, 1)])
            days = ceil(1 / hi) if hi > 0 and hi >= lo else None
            feasible = days is not None and F(1, days) >= lo
            frequency.append(
                dict(
                    **key,
                    redirected=decimal(r),
                    fewest_whole_days=days if feasible else "",
                )
            )
    return costs, frequency


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for output, rows in zip((COST, FREQUENCY), study(), strict=True):
        rendered = render_csv(rows)
        if args.write:
            output.write_text(rendered)
        elif output.read_text() != rendered:
            raise SystemExit(f"Published {output.name} differs")
