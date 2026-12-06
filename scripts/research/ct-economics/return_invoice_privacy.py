"""Infer which of two fixed receipt portfolios paid, from the price of completed invoices."""

import argparse
from collections import Counter
from fractions import Fraction as F
import json

from matched_return_use import (
    BINS,
    DATA,
    EVIDENCE,
    ROUTES,
    availability,
    decimal,
    render_csv,
    scenarios,
    funding_heights,
)

OUTPUT = DATA / "ct-return-invoice-privacy.csv"


def distribution(weights, masks, choices, visible, routing):
    """Conditional signal frequencies among funded offers. Invoice bins exclude exact drains."""
    counts = Counter()
    costs = {
        bit: (entry[2], 1 if bit in (1, 2) else 2)
        for bit, entry in zip(ROUTES, choices, strict=True)
    }
    order = (
        (1, 4, 2)
        if routing == "principal_first"
        else sorted(ROUTES, key=lambda r: (*costs[r], r))
    )
    for available, draws in masks.items():
        for mask, weight in enumerate(weights):
            route = next(
                (bit for bit in order if bit & available & mask & visible), None
            )
            if route is not None and weight:
                counts[costs[route]] += draws * weight
    total = sum(counts.values())
    return {k: v / total for k, v in counts.items()}


def predict_group(training, symbol):
    evidence = [
        sum(pair[group].get(symbol, 0) for pair in training) for group in (0, 1)
    ]
    return int(evidence[1] > evidence[0])


def held_out(training, test):
    if not all(test) or not all(all(pair) for pair in training):
        return None
    score = F(0)
    for symbol in test[0].keys() | test[1].keys():
        prediction = predict_group(training, symbol)
        score += test[prediction].get(symbol, F(0)) / 2
    return score


def study(evidence, bins):
    offers = {tuple(map(tuple, b["menu"])): b["years"] for b in bins}
    heights = funding_heights(evidence)
    tip = 200 + max(w["return"]["height"] for w in evidence["wallets"].values())
    samples = {}
    for group, age, name, choices in scenarios(evidence):
        if age != 200:
            continue
        w = evidence["wallets"][group]
        masks = availability(
            heights, tip, w["principal"]["height"], w["return"]["height"]
        )
        for entry in offers[tuple(choices)]:
            for limit, weights in zip(
                ("none", "ten_percent"), entry["weights"], strict=True
            ):
                weights = list(map(F, weights))
                for visible, routing in (
                    (1, "principal_only"),
                    (7, "principal_first"),
                    (7, "lowest_fee"),
                ):
                    key = (name, ("lower", "higher")[entry["panel"]], limit, routing)
                    samples.setdefault(key, {})[int(entry["year"]), group] = (
                        distribution(weights, masks, choices, visible, routing)
                    )
    rows = []
    for (name, panel, limit, routing), dist in sorted(samples.items()):
        panels = [
            [dist[y, group] for group in ("small", "large")] for y in (2023, 2024, 2025)
        ]
        rows.append(
            dict(
                price=name,
                invoice_panel=panel,
                limit=limit,
                routing=routing,
                balanced_accuracy_2025=decimal(held_out(panels[:2], panels[2])),
                small_test_signals=len(panels[2][0]),
                large_test_signals=len(panels[2][1]),
                common_test_signals=len(panels[2][0].keys() & panels[2][1].keys()),
            )
        )
    return rows


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = p.parse_args()
    content = render_csv(
        study(json.loads(EVIDENCE.read_bytes()), json.loads(BINS.read_bytes()))
    )
    if args.write:
        OUTPUT.write_text(content)
    elif OUTPUT.read_text() != content:
        raise SystemExit("Published invoice privacy results differ")
