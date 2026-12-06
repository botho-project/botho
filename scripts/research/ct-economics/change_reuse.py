"""Price repeated single-receipt purchases using reported minutes and conserved change."""

import argparse
import json
import re
from collections import Counter, defaultdict
from functools import cache
from pathlib import Path
from typing import NamedTuple

from change_privacy import minimum_guess
from checkout_resampling import summarize_respondents
from checkout_sizes import (
    BALANCES,
    DATA,
    D,
    RINGS,
    YEARS,
    Offer,
    Totals,
    diary,
    fmt,
    metrics,
    principal,
)
from invoice_access import UNIT, Band, capital, checked, quantize

RESULT = DATA / "ct-change-reuse.json"
# Required parent age of each returned output. None keeps it locked through
# the day. A payment made against parent H creates its change at H+1.
WAITS = {
    "closed": (None, None),
    "dense": (10, 10),
    "both_180": (180, 180),
    "both_720": (720, 720),
    "older_delayed": (180, 10),
    "newer_delayed": (10, 180),
    "older_closed": (None, 180),
}


class Day(NamedTuple):
    person: str
    group: int
    weight: D
    timed: list[tuple[int, int]]


def timed_days(rows, scale="balance"):
    grouped = defaultdict(list)
    for p in rows:
        grouped[p.person, p.day].append(p)
    days, gaps = [], Counter()
    for records in grouped.values():
        records.sort(key=lambda p: int(p.sequence))
        assert len({(p.person, p.group, p.checking, p.weight) for p in records}) == 1
        timed = []
        for p in records:
            if not re.fullmatch(r"(?:[01]\d|2[0-3]):[0-5]\d", p.local_time):
                raise ValueError("uncalibrated local purchase time")
            hour, minute = map(int, p.local_time.split(":"))
            timed.append((60 * hour + minute, principal(p, scale)))
        for (first, _), (second, _) in zip(timed, timed[1:]):
            assert second >= first
            gaps[second - first] += 1
        days.append(Day(records[0].person, records[0].group, records[0].weight, timed))
    return days, gaps


@cache
def market():
    data = json.loads(RINGS.read_bytes())
    quotes = checked(DATA / "ct-mixed-invoice-prices.csv", data)
    old_values = sorted(
        {
            r["notePico"]
            for r in data["rings"]
            if r["epoch"] == 0 and r["maxWeight"] == 950000
        }
    )
    older = (old_values[0], old_values[-1])
    (new,) = [r for r in data["rings"] if r["epoch"] == 1]
    # Factors for a 95%-tagged payment and a 100%-tagged reward at the
    # published checkpoint. Every original quote must reproduce the wallet.
    receipt_factor = tuple(
        quotes[older[0], p, "hidden"]["output_factor"]
        for p in ("older_only", "newer_only")
    )
    reward_factor = quotes[older[0], "newer_only", "hidden"]["new_factor"]
    initial = (receipt_factor[0], reward_factor)
    for r in data["rings"]:
        if r["notePico"] in older and r["maxWeight"] == 950000 or r is new:
            g = r["epoch"]
            surcharge = quantize(
                capital(r["notePico"], initial[g])
                - capital(r["notePico"], receipt_factor[g])
            )
            assert (UNIT + surcharge, 2 * UNIT + surcharge) == (
                r["drainFeePico"],
                r["withChangeFeePico"],
            )
    return older, new["notePico"], receipt_factor, reward_factor


class Note(NamedTuple):
    value: int
    # The original notes and their rings are available at the first checkout.
    created: int | None


def price(
    value,
    amount,
    unit,
    ring_factor,
    output_factor,
    *,
    change_floor=None,
    surcharge_cap=None,
):
    if value <= 0 or amount <= 0:
        return None
    surcharge = quantize(capital(value, ring_factor) - capital(value, output_factor))
    if surcharge_cap is not None:
        surcharge = min(surcharge, surcharge_cap)
    exact = unit + surcharge
    if amount + exact == value:
        return exact, 0
    fee = (2 * unit if change_floor is None else change_floor) + surcharge
    change = value - amount - fee
    return (fee, change) if change > 0 else None


def available(note, parent, wait):
    return note is not None and (
        note.created is None or (wait is not None and parent - note.created >= wait)
    )


def single_checkout(
    notes, amount, unit, parent, waits, new_reward, initial_new_reward=True
):
    _, _, factors, reward = market()
    # The ordinary wallet searches origin epochs in ascending order.
    for g, note in enumerate(notes):
        if available(note, parent, waits[g]):
            returned = note.created is not None
            has_reward = new_reward if returned else initial_new_reward
            factor = reward if g == 1 and has_reward else factors[g]
            quote = price(note.value, amount, unit, factor, factors[g])
            if quote and 10 * quote[0] <= amount:
                return g, *quote, returned
    return None


def trajectory(timed, older_value, new_value, unit, waits, new_reward):
    notes = [Note(older_value, None), Note(new_value, None)]
    ledger = []
    for minute, amount in timed:
        parent = minute * 12
        paid = None
        if choice := single_checkout(notes, amount, unit, parent, waits, new_reward):
            g, fee, change, returned = choice
            paid = (g, fee, returned)
            notes[g] = Note(change, parent + 1) if change else None
        ledger.append((amount, paid))
    spent = sum(amount + p[1] for amount, p in ledger if p)
    assert spent + sum(n.value for n in notes if n) == older_value + new_value
    return ledger


def evaluate(samples, weights, alignment):
    totals = [Totals(), Totals()]
    change = [D(0), D(0)]
    for day, baskets in samples:
        g = day.group
        p_large = alignment / 100 if g else 1 - alignment / 100
        for prob, ledger in zip((1 - p_large, p_large), baskets):
            if not prob:
                continue
            mass = day.weight * prob
            for amount, p in ledger:
                offer = None
                if p:
                    origin, fee, returned = p
                    offer = Offer(Band(amount, amount, fee), ("older", "newer")[origin])
                    change[g] += mass * returned
                totals[g].add(amount, mass, offer)
    m = metrics(totals, weights)
    rates = [t.fees / (w * b) for t, w, b in zip(totals, weights, BALANCES)]
    m["burden_ratio"] = fmt(rates[0] / rates[1])
    for g, tag in enumerate(("lower", "higher")):
        m[tag + "_change_share_paid"] = fmt(change[g] / totals[g].paid)
    return m, rates[0] - rates[1], totals


def analyze(folder):
    cohorts, rows = [], []
    policies = [
        (u, r) for u in (UNIT, UNIT // 10) for r in ("closed", "dense", "older_closed")
    ]
    previous = json.loads((DATA / "ct-shopping-day.json").read_bytes())
    for year in YEARS:
        purchases, people, audit = diary(folder / f"diary{year}.zip", year, True)
        days, gaps = timed_days(purchases)
        weights = [sum(col) for col in zip(*people.values())]
        cohorts.append(
            dict(
                year=year,
                days=audit["days_0"] + audit["days_1"],
                respondents=len(people),
                purchases=len(purchases),
                successive_pairs=sum(gaps.values()),
                same_minute=gaps[0],
                under_16_minutes=sum(n for t, n in gaps.items() if t < 16),
                under_61_minutes=sum(n for t, n in gaps.items() if t < 61),
            )
        )
        draws = {
            p: [float(w) for w in people[p]] + [0.0] * (4 * len(policies))
            for p in sorted(people)
        }
        old, new, _, _ = market()
        for unit in (UNIT, UNIT // 2, UNIT // 10):
            for label, waits in WAITS.items():
                for reward in (True,) if label == "closed" else (True, False):
                    samples = [
                        (
                            day,
                            [
                                trajectory(day.timed, v, new, unit, waits, reward)
                                for v in old
                            ],
                        )
                        for day in days
                    ]
                    points = {k: evaluate(samples, weights, D(k)) for k in (0, 50, 100)}
                    lo, hi = points[0][1], points[100][1]
                    if lo > 0 and hi > 0:
                        parity = dict(direction="none")
                    elif lo <= 0 and hi <= 0:
                        parity = dict(direction="all")
                    else:
                        crossing = (100 * lo / (lo - hi)).quantize(D("0.000000000001"))
                        at, gap, _ = evaluate(samples, weights, crossing)
                        assert abs(gap) < max(abs(lo), abs(hi)) * D("1e-12")
                        parity = dict(
                            direction="at_most" if lo <= 0 else "at_least",
                            alignment_pct=fmt(crossing),
                            prior_guess=at["prior_guess"],
                            visible_guess=at["visible_guess"],
                        )
                    row = dict(
                        year=year,
                        unit_pico=unit,
                        wait=label,
                        newer_change_reward=reward,
                        assignments={k: m for k, (m, _, _) in points.items()},
                        parity=parity,
                        privacy_at_equal_or_lower_burden=minimum_guess(
                            [points[0][2], points[100][2]], weights
                        ),
                    )
                    rows.append(row)
                    if label == "closed":
                        (before,) = [
                            r
                            for r in previous["scenarios"]
                            if (r["year"], r["unit_pico"], r["rule"])
                            == (year, unit, "single")
                        ]
                        for k, (m, _, _) in points.items():
                            for key in (
                                "lower_paid_share",
                                "higher_paid_share",
                                "burden_ratio",
                                "visible_guess",
                            ):
                                assert m[key] == before["assignments"][str(k)][key], (
                                    year,
                                    unit,
                                    key,
                                )
                    if year == 2025 and reward and (unit, label) in policies:
                        j = policies.index((unit, label))
                        for day, baskets in samples:
                            for b, entries in enumerate(baskets):
                                fees = sum(p[1] for _, p in entries if p)
                                aligned = int(b == day.group)
                                draws[day.person][
                                    2 + 4 * j + 2 * aligned + day.group
                                ] += float(day.weight * fees / BALANCES[day.group])
        if year == 2025:
            uncertainty = summarize_respondents(list(draws.values()), policies)
            for b in uncertainty:
                (r,) = [
                    r
                    for r in rows
                    if (r["year"], r["unit_pico"], r["wait"], r["newer_change_reward"])
                    == (year, b["unit_pico"], b["rule"], True)
                ]
                assert abs(
                    D(r["assignments"][50]["burden_ratio"]) - D(b["burden_ratio"])
                ) < D("1e-8")
                assert (r["parity"]["direction"] != "none") == b["parity_in_sample"]
    return dict(cohorts=cohorts, scenarios=rows, respondent_resamples=uncertainty)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = json.dumps(analyze(args.sources), sort_keys=True, indent=2) + "\n"
    if args.check:
        if RESULT.read_text() != data:
            raise SystemExit("change-reuse results differ")
    else:
        print(data, end="")
