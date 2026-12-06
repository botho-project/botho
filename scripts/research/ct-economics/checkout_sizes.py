"""Price diary purchases on the two certified origin portfolios, resetting after each quote."""

import json
import math
import zipfile
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from datetime import date
from decimal import Decimal, ROUND_HALF_UP, getcontext
from functools import cache
from pathlib import Path
from typing import NamedTuple

from invoice_access import BTH, UNIT, Band, checked, ordinary
from payment_surveys import csv_rows, number, verify

ROOT = Path(__file__).resolve().parents[3]
DATA = ROOT / "docs/research/generated"
RINGS = (
    ROOT / "docs/operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json"
)
getcontext().prec = 50
D = Decimal
BALANCES = (100, 200)
YEARS = (2023, 2024, 2025)


class Purchase(NamedTuple):
    group: int
    dollars: Decimal
    checking: Decimal
    weight: Decimal
    person: str
    day: str
    sequence: str
    local_time: str = ""


def diary(path, year, strict):
    verify(path)
    with zipfile.ZipFile(path) as archive:

        def rows(level):
            (name,) = [
                n for n in archive.namelist() if level in n and n.endswith(".csv")
            ]
            return csv_rows(archive, name)

        days = {}
        for day in rows("daylevel"):
            key = day["id"], day["diary_day"]
            assert key not in days
            days[key] = day
        payments = defaultdict(list)
        for row in rows("tranlevel"):
            if row["payment"] == "1":
                payments[row["id"], row["diary_day"]].append(row)

    counts = Counter()
    purchases = []
    respondent_days = defaultdict(lambda: [D(0), D(0)])
    for (person, index), day in days.items():
        if index not in ("2", "3") or not day["date"].startswith(f"{year}-10-"):
            continue
        prior = days.get((person, str(int(index) - 1)))
        if (
            not prior
            or (
                date.fromisoformat(day["date"]) - date.fromisoformat(prior["date"])
            ).days
            != 1
        ):
            continue
        checking = number(prior["chk_bal"])
        weight = number(day["dow_weight"])
        if (
            checking is None
            or not 1000 <= checking < 4000
            or weight is None
            or weight <= 0
        ):
            continue
        counts["eligible_days"] += 1
        records = payments[person, index]
        if len(records) != number(day["numberofpayments"]):
            counts["count_mismatch"] += 1
            continue
        if len({(r["date"], r["tran"]) for r in records}) != len(records):
            counts["ambiguous_key"] += 1
            continue
        if strict and (
            prior["login_date"] != prior["date"]
            or any(r["date"] != day["date"] for r in records)
        ):
            counts["timing_excluded"] += 1
            continue
        group = int(checking >= 2000)
        counts[f"days_{group}"] += 1
        respondent_days[person][group] += weight
        for r in records:
            if r["bill"] != "0" or r["merch"] not in (
                "1",
                "2",
                "3",
                "4",
                "5",
                "6",
                "7",
            ):
                continue
            amount = number(r["amnt"])
            if amount is None or amount <= 0:
                counts["missing_price"] += 1
                continue
            purchases.append(
                Purchase(
                    group,
                    amount,
                    checking,
                    weight,
                    person,
                    index,
                    r["tran"],
                    r.get("paylocaltime", ""),
                )
            )
            counts[f"purchases_{group}"] += 1
    assert counts["eligible_days"] == sum(
        counts[k]
        for k in (
            "count_mismatch",
            "ambiguous_key",
            "timing_excluded",
            "days_0",
            "days_1",
        )
    )
    return purchases, respondent_days, counts


class Offer(NamedTuple):
    band: Band
    origin: str


@cache
def menus(unit, rule):
    fixture = json.loads(RINGS.read_bytes())
    rows = checked(DATA / "ct-mixed-invoice-prices.csv", fixture)
    (newer,) = [r for r in fixture["rings"] if r["epoch"] == 1]
    choices = []
    for v in (BTH, 48_293_841_569_792):
        (older,) = [
            r for r in fixture["rings"] if r["epoch"] == 0 and r["notePico"] == v
        ]
        single = []
        for r, label in ((older, "older"), (newer, "newer")):
            with_change, drain = ordinary(r)
            # Recompute both endpoints because the output count changes at exact drain.
            change_fee = with_change.fee - 2 * (UNIT - unit)
            drain_fee = drain.fee - (UNIT - unit)
            value = r["notePico"]
            single += [
                Offer(Band(1, value - change_fee - 1, change_fee), label),
                Offer(Band(value - drain_fee, value - drain_fee, drain_fee), label),
            ]
        if rule != "single":
            fee = rows[v, "equal_tags", rule]["input_total_fee"] - 2 * (UNIT - unit)
            mixed = Offer(Band(1, v + newer["notePico"] - fee, fee), "mixed")
            single.append(mixed)
        choices.append(single)
    return choices


def quote(menu, principal, cap):
    # Prefer the cheapest ordinary one-approval payment. Try the hypothetical
    # two-input atomic payment only when neither single note satisfies the cap.
    eligible = [
        o
        for o in menu
        if o.band.low <= principal <= o.band.high
        and (cap is None or o.band.fee * 100 <= principal * cap)
    ]
    return min(eligible, key=lambda o: (o.origin == "mixed", o.band.fee), default=None)


@dataclass
class Totals:
    attempts: Decimal = D(0)
    principal: Decimal = D(0)
    paid: Decimal = D(0)
    settled_value: Decimal = D(0)
    fees: Decimal = D(0)
    mixed: Decimal = D(0)
    visible: Counter = field(default_factory=Counter)

    def add(self, amount, weight, offer):
        self.attempts += weight
        self.principal += weight * amount
        if offer:
            self.paid += weight
            self.settled_value += weight * amount
            self.fees += weight * offer.band.fee
            self.mixed += weight * (offer.origin == "mixed")
            self.visible[offer.origin, offer.band.fee] += weight


def fmt(x):
    return f"{x:.9f}"


def principal(p, scale):
    # Both receipt portfolios face the same invoice. Round only the final amount.
    raw = (
        p.dollars * (BALANCES[p.group] * BTH) / p.checking
        if scale == "balance"
        else p.dollars * BTH / 15
    )
    amount = int(raw.to_integral_value(rounding=ROUND_HALF_UP))
    assert amount > 0
    return amount


def outcomes(records, unit, cap, rule, alignment, scale):
    menu = menus(unit, rule)
    totals = [Totals(), Totals()]
    for p in records:
        group, weight, amount = p.group, p.weight, principal(p, scale)
        large = alignment if group else 100 - alignment
        for offers, share in zip(menu, (100 - large, large)):
            if share:
                totals[group].add(
                    amount, weight * share / 100, quote(offers, amount, cap)
                )

    return totals


def metrics(totals, day_weights):
    # Equal buyer-days from each group. A frequent shopper contributes more
    # visible checkouts. Unseen declined purchases contribute no observation.
    rates = [
        {k: w / dw for k, w in t.visible.items()} for t, dw in zip(totals, day_weights)
    ]
    frequency = [sum(r.values()) for r in rates]
    before = max(frequency) / sum(frequency)
    after = sum(
        max(r.get(k, 0) for r in rates) for k in rates[0].keys() | rates[1].keys()
    ) / sum(frequency)
    assert before <= after + D("1e-24") and after <= 1 + D("1e-24")
    total = sum(frequency)
    bits = sum(
        float(w / total)
        * math.log2(float(w * total / (frequency[g] * sum(r.get(k, 0) for r in rates))))
        for g, rate in enumerate(rates)
        for k, w in rate.items()
        if w
    )
    values = {}
    for tag, t, dw, balance in zip(("lower", "higher"), totals, day_weights, BALANCES):
        assert sum(t.visible.values()) == t.paid and 0 < t.paid <= t.attempts
        for key, result in (
            ("paid_share", t.paid / t.attempts),
            ("value_share", t.settled_value / t.principal),
            ("fee_per_principal", t.fees / t.settled_value),
            ("fee_per_balance_day", t.fees / (dw * balance * BTH)),
            ("mixed_share_attempts", t.mixed / t.attempts),
        ):
            values[f"{tag}_{key}"] = fmt(result)
    return dict(
        **values,
        payments_per_100_days=fmt(50 * sum(frequency)),
        input_rings_per_100_days=fmt(
            50 * sum((t.paid + t.mixed) / dw for t, dw in zip(totals, day_weights))
        ),
        gross_fee_bth_per_100_days=fmt(
            50 * sum(t.fees / (dw * BTH) for t, dw in zip(totals, day_weights))
        ),
        prior_guess=fmt(before),
        visible_guess=fmt(after),
        visible_bits=fmt(bits),
    )


def parity(records, weights, unit, cap, rule):
    # The gross fee difference per balance and buyer-day is affine in the
    # large-receipt assignment. Keep full precision until printing the crossing.
    def gap(alignment):
        a, b = outcomes(records, unit, cap, rule, alignment, "balance")
        return a.fees / (weights[0] * BALANCES[0]) - b.fees / (weights[1] * BALANCES[1])

    g0, g1 = gap(0), gap(100)
    if g0 > 0 and g1 > 0:
        return dict(parity="none")
    if g0 <= 0 and g1 <= 0:
        return dict(parity="all")
    crossing = 100 * g0 / (g0 - g1)
    crossing = crossing.quantize(D("0.000000000001"))
    assert abs(gap(crossing)) < D("1e-12") * max(abs(g0), abs(g1))
    m = metrics(outcomes(records, unit, cap, rule, crossing, "balance"), weights)
    return dict(
        parity="at_most" if g0 <= 0 else "at_least",
        alignment_pct=fmt(crossing),
        prior_guess=m["prior_guess"],
        visible_guess=m["visible_guess"],
        visible_bits=m["visible_bits"],
    )
