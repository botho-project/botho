"""Resample both opening balances and purchase menus of the held-out 2025 respondents."""

import argparse
from collections import defaultdict
import csv
from functools import cache
from itertools import product
import json
import math
from pathlib import Path
import random

from reported_balances import (
    BTH,
    DATA,
    EVIDENCE,
    REBATES,
    OUTPUT as PRICE_RESULTS,
    annual,
    annual_baskets,
    funding_windows,
    inventory,
    opening_terms,
    tariffs,
)
from fee_return_budget import render_csv
from return_invoice_privacy import predict_group
from second_checkout_incidence import day_quotes

OUTPUT = DATA / "ct-reported-balance-resampling.csv"
SEED = 20251206
REPLICATES = 999


def respondent_draws(n):
    rng = random.Random(SEED)
    for _ in range(REPLICATES):
        counts = [0] * n
        for _ in range(n):
            counts[rng.randrange(n)] += 1
        yield counts


def cells(panels, market, price, credit, limit, award_share, training):
    """Aggregate paid fees, rebates and award margins by balance owner and invoice-menu owner."""
    birth, mix, heights, factors = market
    floors, cap = price

    @cache
    def prediction(pair):
        return predict_group(training, pair)

    ids = sorted({b.person for panel in panels for b in panel})
    index = {who: i for i, who in enumerate(ids)}
    weights = [[0.0] * len(ids) for _ in panels]
    for g, panel in enumerate(panels):
        for b in panel:
            weights[g][index[b.person]] += b.mass
    matrices = []
    for g, k in product(range(2), repeat=2):
        data = [defaultdict(lambda: [0.0] * 5) for _ in ids]
        for payer in panels[g]:
            source = data[index[payer.person]]
            for menu in panels[k]:
                net = payout = margin = correct = completed = 0.0
                for reserve in (False, True):
                    first, second = day_quotes(
                        menu.timed,
                        payer.opening,
                        reserve,
                        min(heights),
                        max(heights),
                        birth,
                        mix,
                        factors,
                        limit,
                        floors,
                        10,
                        surcharge_cap=cap,
                    )
                    charges = list(second)
                    if first is not None:
                        charges.append((1.0, first))
                        for probability, fee in second:
                            completed += probability
                            if prediction((first, fee)) == g:
                                correct += probability
                    for probability, fee in charges:
                        returned = min(credit, fee)
                        payout += probability * returned
                        net += probability * (fee - returned)
                        margin += probability * (award_share * fee - returned)
                mass = (
                    payer.mass * menu.mass / 2
                )  # private mixture of the two receipt layouts
                record = source[index[menu.person]]
                record[0] += mass * 10000 * net / payer.opening
                record[1] += mass * 10000 * payout / payer.opening
                record[2] += mass * margin / BTH
                record[3] += mass * correct
                record[4] += mass * completed
        matrices.append(
            [
                (i, [(j, *v) for j, v in row.items()])
                for i, row in enumerate(data)
                if row
            ]
        )
    return matrices, weights


def estimates(matrices, weights, copies):
    """Apply the same multiplicity on both sides, then renormalize each panel separately."""
    masses = [
        sum(w * c for w, c in zip(panel, copies, strict=True)) for panel in weights
    ]
    if not all(masses):
        return None
    net_gap = smaller_rebate = margin = 0.0
    hits, pairs = [0.0, 0.0], [0.0, 0.0]
    for (group, menu_panel), rows in zip(
        product(range(2), repeat=2), matrices, strict=True
    ):
        net = rebate = cash = correct = completed = 0.0
        for payer, row in rows:
            payer_count = copies[payer]
            if not payer_count:
                continue
            for owner, rate, returned, budget, hit_mass, pair_mass in row:
                weight = payer_count * copies[owner]
                if weight:
                    net += weight * rate
                    rebate += weight * returned
                    cash += weight * budget
                    correct += weight * hit_mass
                    completed += weight * pair_mass
        # Each survey panel supplies half the menu. Average sponsor costs across both groups.
        denominator = 2 * masses[group] * masses[menu_panel]
        net_gap += (net if group == 0 else -net) / denominator
        if group == 0:
            smaller_rebate += rebate / denominator
        margin += cash / (2 * denominator)
        hits[group] += correct / denominator
        pairs[group] += completed / denominator
    accuracy = (
        sum(right / total for right, total in zip(hits, pairs, strict=True)) / 2
        if all(pairs)
        else None
    )
    return net_gap, smaller_rebate, margin, accuracy


def percentile(values, q):
    ordered = sorted(values)
    pos = (len(values) - 1) * q
    lo = math.floor(pos)
    return ordered[lo] + (pos - lo) * (ordered[math.ceil(pos)] - ordered[lo])


def summarize(matrices, weights, row, original_score):
    n = len(weights[0])
    unit = [1] * n
    gap, _, margin, accuracy = estimates(matrices, weights, unit)
    base_gap = float(row["net_small_bps"]) - float(row["net_large_bps"])
    assert (
        abs(accuracy - original_score) < 1e-9
        and abs(gap - base_gap) < 2e-9
        and abs(margin - float(row["available_for_delivery_bth_per_day"])) < 1e-9
    )
    delivery = float(row["five_bth_warm_delivery"])
    draws = [
        outcome
        for counts in respondent_draws(n)
        if (outcome := estimates(matrices, weights, counts)) is not None
    ]
    gaps = [g for g, _, _, _ in draws]
    scores = [score for _, _, _, score in draws if score is not None]
    cash = [7 * m - delivery for _, _, m, _ in draws]
    return dict(
        tariff=row["tariff"],
        invoice_fee_limit=row["invoice_fee_limit"],
        respondents=n,
        replicates=len(draws),
        privacy_replicates=len(scores),
        seed=SEED,
        ceiling_pico=row["selected_ceiling_pico"],
        full_linked_balanced_accuracy=f"{accuracy:.9f}",
        linked_accuracy_p025=f"{percentile(scores, 0.025):.9f}" if scores else "",
        linked_accuracy_p975=f"{percentile(scores, 0.975):.9f}" if scores else "",
        full_net_small_minus_large_bps=f"{gap:.9f}",
        net_gap_p025_bps=f"{percentile(gaps, 0.025):.9f}",
        net_gap_p975_bps=f"{percentile(gaps, 0.975):.9f}",
        full_seven_day_margin_bth=f"{7 * margin - delivery:.9f}",
        seven_day_margin_p025_bth=f"{percentile(cash, 0.025):.9f}",
        seven_day_margin_p975_bth=f"{percentile(cash, 0.975):.9f}",
        net_parity=sum(g <= 0 for g in gaps),
        weekly_delivery_funded=sum(m >= 0 for m in cash),
        both_tests=sum(g <= 0 and m >= 0 for g, m in zip(gaps, cash, strict=True)),
        both_tests_if_small_uses_99pct=sum(
            g + 0.01 * r <= 0 and m >= 0
            for (g, r, _, _), m in zip(draws, cash, strict=True)
        ),
    )


def study(folder):
    panels = annual_baskets(folder, 2025)
    training_panels = [annual_baskets(folder, year) for year in (2023, 2024)]
    evidence = json.loads(EVIDENCE.read_bytes())
    birth, last, old = inventory(evidence)
    heights, factors = opening_terms(evidence)
    market = birth, funding_windows("early_10", birth, last, old), heights, factors
    cashflow = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    share = cashflow["awards_pico"] / cashflow["fees_pico"]
    with REBATES.open() as stream:
        policies = list(csv.DictReader(stream))
    qualify = {r["tariff"] for r in policies} - {
        r["tariff"] for r in policies if r["passed"] != "1"
    }
    prices, scores = {}, {}
    with PRICE_RESULTS.open() as stream:
        for row in csv.DictReader(stream):
            name = row["tariff"]
            if (
                name in qualify
                and row["year"] == "2025"
                and row["population"] == "reported_common"
            ):
                scores[name, row["invoice_fee_limit"]] = float(
                    row["linked_balanced_accuracy"]
                )
            if name not in qualify or name in prices:
                continue
            cap = (
                int(row["max_origin_charge_pico"])
                if row["max_origin_charge_pico"]
                else None
            )
            floors = tariffs()["installed" if name == "installed" else "linux_low_0"][0]
            if row["flat_fee_pico"]:
                floors = (int(row["flat_fee_pico"]),) * 2
            prices[name] = floors, cap
    results = []
    for row in policies:
        if row["population"] != "reported_common" or row["tariff"] not in prices:
            continue
        assert row["passed"] == "1"
        limit = row["invoice_fee_limit"] == "ten_percent"
        floors, cap = prices[row["tariff"]]
        training = [
            [
                b.signal(True)
                for b in annual(p, "reported_common", market, floors, cap, limit)
            ]
            for p in training_panels
        ]
        matrices, weights = cells(
            panels,
            market,
            prices[row["tariff"]],
            int(row["selected_ceiling_pico"]),
            limit,
            share,
            training,
        )
        results.append(
            summarize(
                matrices, weights, row, scores[row["tariff"], row["invoice_fee_limit"]]
            )
        )
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    data = render_csv(study(args.diaries))
    if args.write:
        OUTPUT.write_text(data)
    elif OUTPUT.read_text() != data:
        raise SystemExit("The held-out respondent resampling differs")
