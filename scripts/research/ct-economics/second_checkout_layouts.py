"""Measure what two linked fees disclose when a payer's opening receipt sizes are unknown."""

import argparse
from collections import Counter
from itertools import product
import json
from pathlib import Path

from checkout_sizes import DATA, YEARS
from fee_return_budget import render_csv
from matched_return_use import EVIDENCE
from return_invoice_privacy import held_out
from ring_checkout import diary_samples
from second_checkout import PRINCIPALS, inventory, ratio, review_fits, tariffs
from second_checkout_incidence import day_quotes, funding_windows, opening_terms


OUTPUT = DATA / "ct-second-checkout-layouts.csv"


def fee_signals(days, birth, origins, factors, mix, floors, limit, seconds):
    """Retain the unnormalized joint frequencies for each group and layout."""
    layouts = {}
    weight = sum(float(d.weight) for d in days)
    for group, principal in enumerate(PRINCIPALS):
        for reserve in (False, True):
            signals = Counter()
            fees = 0.0
            for d in days:
                mass = float(d.weight) / weight
                first, second = day_quotes(
                    d.timed,
                    principal,
                    reserve,
                    min(origins) if reserve else origins[group],
                    max(origins),
                    birth,
                    mix,
                    factors,
                    limit,
                    floors,
                    seconds,
                )
                fees += mass * ((first or 0) + sum(p * f for p, f in second))
                if first is not None:
                    for probability, fee in second:
                        signals[first, fee] += mass * probability
            layouts[group, reserve] = signals, 10000 * fees / principal
    return layouts


def combine(layouts, share):
    views = [[], [], []]
    coverage, rates = [], []
    for group in (0, 1):
        joint = Counter()
        rate = 0.0
        for reserve, fraction in ((False, 1 - share), (True, share)):
            if fraction:
                signals, fees = layouts[group, reserve]
                for pair, mass in signals.items():
                    joint[pair] += fraction * mass
                rate += fraction * fees
        total = joint.total()
        coverage.append(total)
        rates.append(rate)
        # Condition on completed pairs only after mixing the offered populations.
        normalized = [Counter(), Counter(), Counter()]
        for pair, mass in joint.items():
            for view, signal in zip(normalized, (*pair, pair), strict=True):
                view[signal] += mass / total
        for dest, view in zip(views, normalized, strict=True):
            dest.append(view)
    return views, coverage, rates


def study(evidence, samples):
    birth, last, old = inventory(evidence)
    origins, factors = opening_terms(evidence)
    rows = []
    for traffic in ("quiet", "early_10"):
        mix = funding_windows(traffic, birth, last, old)
        for tariff, panel, limit, seconds in product(
            tariffs(), (0, 1), (False, True), (5, 10)
        ):
            floors, _ = tariffs()[tariff]
            annual = [
                fee_signals(
                    [d for d in days if d.group == panel and len(d.timed) >= 2],
                    birth,
                    origins,
                    factors,
                    mix,
                    floors,
                    limit,
                    seconds,
                )
                for days, _ in samples
            ]
            for share in (0.0, 0.5, 1.0):
                years = [combine(layouts, share) for layouts in annual]
                views, paid, rates = years[-1]
                scores = [
                    held_out([year[0][i] for year in years[:-1]], view)
                    for i, view in enumerate(views)
                ]
                row = dict(
                    traffic=traffic,
                    tariff=tariff,
                    seconds_per_block=seconds,
                    within_wallet_approval=int(review_fits(seconds, 45)),
                    invoice_panel=("lower", "higher")[panel],
                    limit="ten_percent" if limit else "none",
                    households_with_two_receipts=ratio(share, 1),
                    holdout_year=YEARS[-1],
                )
                for label, covered, rate in zip(
                    ("small", "large"), paid, rates, strict=True
                ):
                    # A rare payment-only ring can have less than one part per billion.
                    row[label + "_two_paid_share"] = f"{covered:.9g}"
                    row[label + "_all_day_gross_fee_bps"] = ratio(rate, 1)
                for label, score in zip(
                    ("first", "second", "linked"), scores, strict=True
                ):
                    row[label + "_fee_accuracy"] = (
                        "" if score is None else ratio(score, 1)
                    )
                rows.append(row)
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = render_csv(
        study(json.loads(EVIDENCE.read_bytes()), diary_samples(args.diaries))
    )
    if args.write:
        OUTPUT.write_text(data)
    elif OUTPUT.read_text() != data:
        raise SystemExit("The fee comparison across receipt sizes differs")
