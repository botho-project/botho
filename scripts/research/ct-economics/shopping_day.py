"""Replay purchases in diary order against the same two receipts for a day."""

import argparse
import json
from collections import Counter, defaultdict
from pathlib import Path
from typing import NamedTuple

from checkout_resampling import summarize_respondents

from checkout_sizes import (
    BALANCES,
    DATA,
    D,
    UNIT,
    YEARS,
    Totals,
    diary,
    fmt,
    menus,
    metrics,
    principal,
    quote,
)

RECEIPTS = {"older": 1, "newer": 2, "mixed": 3}
RESULT = DATA / "ct-shopping-day.json"


class ShoppingDay(NamedTuple):
    person: str
    group: int
    weight: D
    invoices: list[int]


def group_days(purchases):
    days = defaultdict(list)
    for p in purchases:
        days[p.person, p.day].append(p)
    ordered = []
    for records in days.values():
        assert len({(p.group, p.checking, p.weight) for p in records}) == 1
        assert len({int(p.sequence) for p in records}) == len(records)
        records.sort(key=lambda p: int(p.sequence))
        ordered.append(
            ShoppingDay(
                records[0].person,
                records[0].group,
                records[0].weight,
                [principal(p, "balance") for p in records],
            )
        )
    return ordered


def spend_day(menu, invoices, cap):
    # The two bits represent the unspent older and newer receipt. A mixed
    # payment consumes both. Change is held until after this shopping day.
    remaining = 3
    by_mask = [
        [o for o in menu if RECEIPTS[o.origin] & mask == RECEIPTS[o.origin]]
        for mask in range(4)
    ]
    fresh, carried = [], []
    # Maximum purchase count with advance knowledge of every invoice. Skipping
    # an invoice is allowed, and each consumed receipt stays unavailable.
    best = {3: 0}
    for amount in invoices:
        fresh.append(quote(menu, amount, cap))
        offer = quote(by_mask[remaining], amount, cap)
        carried.append(offer)
        if offer:
            remaining ^= RECEIPTS[offer.origin]
        following = dict(best)
        for mask, n in best.items():
            for o in by_mask[mask]:
                if o.band.low <= amount <= o.band.high and (
                    cap is None or 100 * o.band.fee <= cap * amount
                ):
                    left = mask ^ RECEIPTS[o.origin]
                    following[left] = max(following.get(left, 0), n + 1)
        best = following
    bound = max(best.values())
    assert sum(bool(o) for o in carried) <= bound <= min(2, sum(bool(o) for o in fresh))
    return fresh, carried, bound


def scenarios(days, weights, unit, rule, cap, alignments):
    # Each day has a fixed receipt portfolio. Assignment probabilities weight
    # complete day trajectories. All zero-purchase days remain in weights.
    samples = []
    for _, group, weight, invoices in days:
        samples.append(
            (
                group,
                weight,
                invoices,
                [spend_day(menu, invoices, cap) for menu in menus(unit, rule)],
            )
        )

    def evaluate(alignment):
        totals = [[Totals(), Totals()], [Totals(), Totals()]]
        ceiling = [D(0), D(0)]
        for group, weight, invoices, cases in samples:
            p_large = alignment / 100 if group else 1 - alignment / 100
            for probability, (fresh, carried, bound) in zip(
                (1 - p_large, p_large), cases
            ):
                if not probability:
                    continue
                w = weight * probability
                ceiling[group] += w * bound
                for j, offers in enumerate((fresh, carried)):
                    for amount, offer in zip(invoices, offers):
                        totals[j][group].add(amount, w, offer)
        fresh, carried = totals
        m = metrics(carried, weights)
        for g, tag in enumerate(("lower", "higher")):
            m[tag + "_fresh_share"] = fmt(fresh[g].paid / fresh[g].attempts)
            m[tag + "_planning_bound"] = fmt(ceiling[g] / carried[g].attempts)
        m["burden_ratio"] = fmt(
            (carried[0].fees / (weights[0] * BALANCES[0]))
            / (carried[1].fees / (weights[1] * BALANCES[1]))
        )
        gap = carried[0].fees / (weights[0] * BALANCES[0]) - carried[1].fees / (
            weights[1] * BALANCES[1]
        )
        return m, gap

    points = {a: evaluate(D(a)) for a in alignments}
    left, right = points[0][1], points[100][1]
    if left > 0 and right > 0:
        parity = {"direction": "none"}
    elif left <= 0 and right <= 0:
        parity = {"direction": "all"}
    else:
        crossing = (100 * left / (left - right)).quantize(D("0.000000000001"))
        m, gap = evaluate(crossing)
        assert abs(gap) < max(abs(left), abs(right)) * D("1e-12")
        parity = dict(
            direction="at_most" if left <= 0 else "at_least",
            alignment_pct=fmt(crossing),
            prior_guess=m["prior_guess"],
            visible_guess=m["visible_guess"],
        )
    return {str(a): r[0] for a, r in points.items()}, parity


def resample_days(days, people):
    policies = [
        (u, r) for u in (UNIT, UNIT // 10) for r in ("single", "hidden", "maximum")
    ]
    # Preserve each respondent's zero-purchase days and all of their purchase
    # sequences, including respondents who switch balance groups between days.
    draws = {
        p: [float(w) for w in people[p]] + [0.0] * (4 * len(policies))
        for p in sorted(people)
    }
    for j, (unit, rule) in enumerate(policies):
        for day in days:
            for basket, menu in enumerate(menus(unit, rule)):
                _, paid, _ = spend_day(menu, day.invoices, 10)
                fees = sum(o.band.fee for o in paid if o)
                aligned = int(basket == day.group)
                draws[day.person][2 + j * 4 + aligned * 2 + day.group] += float(
                    day.weight * fees / BALANCES[day.group]
                )
    return summarize_respondents(list(draws.values()), policies)


def analyze(folder):
    prior = json.loads((DATA / "ct-checkout-sizes.json").read_bytes())
    rows, counts = [], []
    for year in YEARS:
        records, people, audit = diary(folder / f"diary{year}.zip", year, True)
        days = group_days(records)
        weights = [sum(group) for group in zip(*people.values())]
        hist = Counter(len(day.invoices) for day in days)
        hist[0] = audit["days_0"] + audit["days_1"] - len(days)
        counts.append(
            dict(
                year=year,
                purchases=len(records),
                respondents=len(people),
                days_by_purchases=dict(sorted(hist.items())),
            )
        )
        for unit in (UNIT, UNIT // 2, UNIT // 10):
            for rule in ("single", "hidden", "maximum"):
                vals, parity = scenarios(days, weights, unit, rule, 10, (0, 50, 100))
                for a, m in vals.items():
                    # Cross-check the fresh arm against the earlier independent
                    # per-purchase calculation whenever its cohort is present.
                    match = [
                        r
                        for r in prior["scenarios"]
                        if r["year"] == year
                        and r["strict"] == 1
                        and r["scale"] == "balance"
                        and r["unit_pico"] == unit
                        and r["cap_pct"] == 10
                        and r["rule"] == rule
                        and r["alignment_pct"] == int(a)
                    ]
                    if match:
                        (reference,) = match
                        for tag in ("lower", "higher"):
                            assert (
                                m[tag + "_fresh_share"]
                                == reference[tag + "_paid_share"]
                            )
                rows.append(
                    dict(
                        year=year,
                        unit_pico=unit,
                        rule=rule,
                        cap_pct=10,
                        assignments=vals,
                        parity=parity,
                    )
                )
        if year == 2025:
            resampled = resample_days(days, people)
            for b in resampled:
                (row,) = [
                    r
                    for r in rows
                    if (r["year"], r["unit_pico"], r["rule"])
                    == (year, b["unit_pico"], b["rule"])
                ]
                assert abs(
                    D(row["assignments"]["50"]["burden_ratio"]) - D(b["burden_ratio"])
                ) < D("1e-8")
                assert (row["parity"]["direction"] != "none") == b["parity_in_sample"]
    return dict(cohorts=counts, scenarios=rows, respondent_resamples=resampled)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = json.dumps(analyze(args.sources), indent=2, sort_keys=True) + "\n"
    if args.check:
        if RESULT.read_text() != data:
            raise SystemExit("shopping day replay differs from committed results")
    else:
        print(data, end="")
