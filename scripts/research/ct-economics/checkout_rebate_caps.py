"""Fit a single fee-limited rebate across training portfolios and test it on held-out days."""

from collections import Counter
from dataclasses import dataclass, field
from math import ceil
from typing import NamedTuple

from checkout_sizes import BTH, YEARS

MILLIBTH = BTH // 1000


class DeliveryCosts(NamedTuple):
    active: float
    five_warm: float
    five_cold: float


def expensive_share(budget, cheaper, dearer):
    if budget < cheaper:
        return ""
    if budget >= dearer:
        return "1.000000000"
    return f"{(budget - cheaper) / (dearer - cheaper):.9f}"


@dataclass
class PaymentFees:
    counts: Counter = field(default_factory=Counter)
    balance_weights: Counter = field(default_factory=Counter)

    def record(self, fee, mass, opening):
        self.counts[fee] += mass
        self.balance_weights[fee] += mass * 10000 * BTH / opening

    def rebate(self, ceiling):
        paid = net_bps = 0.0
        for fee, count in self.counts.items():
            credit = min(fee, ceiling)
            paid += count * (credit / BTH)
            net_bps += self.balance_weights[fee] * ((fee - credit) / BTH)
        return paid, net_bps


def terms(pair, ceiling, award_share):
    small, large = pair
    small_payout, small_rate = small.payments.rebate(ceiling)
    large_payout, large_rate = large.payments.rebate(ceiling)
    gross = small.fees + large.fees
    paid = small_payout + large_payout
    margin = (award_share * gross - paid) / 2
    return dict(
        net_small_bps=small_rate,
        net_large_bps=large_rate,
        fee_fraction_returned=paid / gross,
        available_for_delivery_bth_per_day=margin,
        passed=int(small_rate <= large_rate + 1e-10 and margin >= -1e-12),
    )


def train(cases, award_share):
    # Above the largest observed fee all completed purchases already receive a full refund.
    largest = max(max(b.payments.counts) for pair in cases for b in pair)
    runs = []
    for units in range((largest + MILLIBTH - 1) // MILLIBTH + 1):
        if all(terms(pair, units * MILLIBTH, award_share)["passed"] for pair in cases):
            if runs and runs[-1][1] == units - 1:
                runs[-1][1] = units
            else:
                runs.append([units, units])
    return runs


def access(pair, result, sponsor_fee):
    """Minimum usable award share before the smaller cohort loses net-rate parity."""
    small, large = pair
    small_return = small.fee_bps - result["net_small_bps"]
    large_return = large.fee_bps - result["net_large_bps"]
    gap = small.fee_bps - large.fee_bps
    same = gap / (small_return - large_return) if gap > 0 else 0.0
    needed = max(0.0, small.fee_bps - result["net_large_bps"])
    smaller = needed / small_return if needed else 0.0
    margin = result["available_for_delivery_bth_per_day"]
    return dict(
        min_equal_usable_share=f"{same:.9f}",
        min_small_usable_share_if_large_uses_all=f"{smaller:.9f}",
        offered_days_per_example_delivery=ceil(sponsor_fee / margin)
        if margin > 0
        else "",
    )


def evaluate(populations, award_share, sponsor_fees):
    rows = []
    for name in sorted({name for _, name, _ in populations}):
        cases = {
            (p, limit): years
            for (p, tariff, limit), years in populations.items()
            if tariff == name
        }
        training = [pair for years in cases.values() for pair in years[:-1]]
        runs = train(training, award_share)
        selected = None
        if runs:
            low, high = max(runs, key=lambda run: run[1] - run[0])
            selected = (low + high) // 2 * MILLIBTH
        for (p, limit), years in cases.items():
            row = dict(
                tariff=name,
                population=p,
                invoice_fee_limit="ten_percent" if limit else "none",
                holdout_year=YEARS[-1],
                training_cases=len(training),
                training_intervals_millibth=" ".join(f"{lo}-{hi}" for lo, hi in runs),
                selected_ceiling_pico=selected if selected is not None else "",
                net_small_bps="",
                net_large_bps="",
                fee_fraction_returned="",
                available_for_delivery_bth_per_day="",
                passed="",
                min_equal_usable_share="",
                min_small_usable_share_if_large_uses_all="",
                example_delivery_bth=f"{sponsor_fees[name].active:.12f}",
                offered_days_per_example_delivery="",
                five_bth_warm_delivery=f"{sponsor_fees[name].five_warm:.12f}",
                five_bth_cold_delivery=f"{sponsor_fees[name].five_cold:.12f}",
                seven_day_warm_delivery_margin_bth="",
                seven_day_max_large_sponsor_share="",
                seven_day_max_cold_five_share="",
            )
            if selected is not None:
                result = terms(years[-1], selected, award_share)
                for key, value in result.items():
                    row[key] = value if key == "passed" else f"{value:.9f}"
                if result["passed"]:
                    cost = sponsor_fees[name]
                    row.update(access(years[-1], result, cost.active))
                    budget = 7 * result["available_for_delivery_bth_per_day"]
                    # Two purchases per day for seven days, each rebate limited by the posted ceiling.
                    if 14 * selected / BTH + cost.five_warm < 5:
                        row["seven_day_warm_delivery_margin_bth"] = (
                            f"{budget - cost.five_warm:.9f}"
                        )
                        row["seven_day_max_large_sponsor_share"] = expensive_share(
                            budget, cost.five_warm, cost.active
                        )
                        if 14 * selected / BTH + cost.five_cold < 5:
                            row["seven_day_max_cold_five_share"] = expensive_share(
                                budget, cost.five_warm, cost.five_cold
                            )
            rows.append(row)
    return rows
