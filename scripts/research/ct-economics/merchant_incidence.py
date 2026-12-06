"""Reconcile buyer change, merchant proceeds and fee incidence after a confidential purchase."""

import argparse
import csv
import gzip
import json
import math
from collections import Counter, defaultdict
from pathlib import Path

from invoice_access import BTH, UNIT, OUTPUTS, capital, quantize

OPENING, LATER = 17885, 18110
SCOPES = ("same_tags", "new_reward", "old_reward")
DIRECTIONS = ("retain", "background")
TEXT = {"tag_policy", "input_rule", "ring_scope", "destination"}


def read(path):
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt", newline="") as f:
        return [
            {k: v if k in TEXT else int(v) for k, v in row.items()}
            for row in csv.DictReader(f)
        ]


def payment(value, factor, target):
    raw = max(0, capital(value, factor) - capital(value, target))
    fee = UNIT + quantize(raw)
    return (fee, value - fee, 0) if value > fee else (0, 0, value)


def validate(rows, checkout_path):
    with checkout_path.open() as f:
        checkout = {
            (int(r["old_pico"]), r["output_policy"], r["rule"]): r
            for r in csv.DictReader(f)
        }
    assert len(checkout) == 155
    # Resolve both native maximum factors from the pure-background controls.
    bases = {
        h: {
            r["ring_scope"]: r["ring_factor"]
            for r in rows
            if r["height"] == h and r["tag_policy"] == "background"
        }
        for h in (OPENING, LATER)
    }
    index = {}
    for r in rows:
        a, p, rule, price, h, scope, dest = (
            r[k]
            for k in (
                "old_pico",
                "tag_policy",
                "input_rule",
                "invoice_pico",
                "height",
                "ring_scope",
                "destination",
            )
        )
        key = a, p, rule, price, h, scope, dest
        assert (
            key not in index and h in bases and scope in SCOPES and dest in DIRECTIONS
        )
        base = checkout[a, p, rule]
        total = a + 50 * BTH
        assert price in (45 * BTH, 50 * BTH, total - 65 * BTH // 100)
        fee = int(base["input_total_fee"])
        assert r["checkout_quote_pico"] == fee
        factors = bases[h]
        tag = (
            1000
            + (
                int(base["old_ppm"]) * (factors["old_reward"] - 1000)
                + int(base["new_ppm"]) * (factors["new_reward"] - 1000)
            )
            // 1_000_000
        )
        assert tag == r["note_factor"]
        ring = max(tag, factors[scope])
        target = tag if dest == "retain" else 1000
        assert (ring, target) == (r["ring_factor"], r["destination_factor"])
        funded = price + fee <= total
        assert bool(r["funded"]) == funded
        left = total - price - fee if funded else 0
        assert r["buyer_change"] == left
        for prefix, value in (("merchant", price if funded else 0), ("buyer", left)):
            f, n, s = (r[prefix + k] for k in ("_fee", "_net", "_stranded"))
            assert (f, n, s) == payment(value, ring, target)
            assert f + n + s == value
        if funded:
            assert total == sum(
                r[k]
                for k in (
                    "checkout_quote_pico",
                    "merchant_fee",
                    "merchant_net",
                    "merchant_stranded",
                    "buyer_fee",
                    "buyer_net",
                    "buyer_stranded",
                )
            )
        index[key] = r
    assert len(index) == len(checkout) * 3 * 2 * len(SCOPES) * len(DIRECTIONS)
    assert (
        bases[LATER]["old_reward"] == bases[OPENING]["old_reward"]
        and bases[LATER]["new_reward"] > bases[OPENING]["new_reward"]
    )
    return index


def bth(n):
    return f"{n / BTH:.6f}"


def cost(r):
    return r["checkout_quote_pico"] + r["merchant_fee"] + r["buyer_fee"]


def incidence(index):
    for p in OUTPUTS:
        r = index[BTH, p, "hidden", 45 * BTH, LATER, "same_tags", "background"]
        assert r["funded"] and r["buyer_stranded"] == r["merchant_stranded"] == 0
        yield (
            f"| {p} | "
            + " | ".join(
                bth(n)
                for n in (
                    r["checkout_quote_pico"],
                    r["merchant_fee"],
                    r["buyer_fee"],
                    cost(r),
                    r["merchant_net"],
                )
            )
            + " |"
        )


def supplier_fee(r, amount):
    """One input with an exact no-change price or a strictly positive change output."""
    if not r["funded"] or r["merchant_stranded"]:
        return None
    fee = r["merchant_fee"]
    if r["invoice_pico"] == amount + fee:
        return fee
    fee += UNIT
    return fee if r["invoice_pico"] > amount + fee else None


def supply(index, prior):
    for p in OUTPUTS:
        cells = []
        for cap in (None, 65 * BTH // 100):
            placed = Counter()
            for a, w in prior.items():
                for dest in DIRECTIONS:
                    r = index[a, p, "hidden", 50 * BTH, LATER, "same_tags", dest]
                    if not r["funded"] or (
                        cap is not None and r["checkout_quote_pico"] > cap
                    ):
                        continue
                    placed["funded", dest] += w
                    fee = supplier_fee(r, 48 * BTH)
                    if fee is not None and (cap is None or fee <= cap):
                        placed["onward", dest] += w
            assert placed["funded", "retain"] == placed["funded", "background"]
            cells.extend(
                f"{n}/20"
                for n in (
                    placed["funded", "retain"],
                    placed["onward", "retain"],
                    placed["onward", "background"],
                )
            )
        yield "| " + p + " | " + " | ".join(cells) + " |"


def drift(index):
    for p in OUTPUTS:
        cell = []
        for h, scope, dest in [
            (OPENING, "same_tags", "background"),
            (LATER, "same_tags", "background"),
            (LATER, "same_tags", "retain"),
            (LATER, "new_reward", "retain"),
            (LATER, "old_reward", "retain"),
        ]:
            r = index[BTH, p, "hidden", 45 * BTH, h, scope, dest]
            cell.append(bth(r["merchant_fee"]))
        yield "| " + p + " | " + " | ".join(cell) + " |"


def exact_invoice(bill, ring, destination):
    # A one-output invoice equals the bill plus the size unit and one allowed
    # rounded surcharge. Try every two-significant-bit endpoint in a u64.
    endpoints = {0, 1} | {m << i for i in range(63) for m in (2, 3)}
    return min(
        bill + UNIT + s
        for s in endpoints
        if bill + UNIT + s < 2**64
        and payment(bill + UNIT + s, ring, destination)[1] == bill
    )


def seller_prices(index):
    for policy in OUTPUTS:
        cells = []
        for older in (BTH, 48_293_841_569_792):
            row = index[
                older, policy, "hidden", 45 * BTH, LATER, "same_tags", "background"
            ]
            total = older + 50 * BTH
            for bill in (45 * BTH, 48 * BTH):
                price = exact_invoice(bill, row["ring_factor"], 1000)
                affordable = price + row["checkout_quote_pico"] <= total
                cells.append(
                    bth(price) if affordable else f"{bth(price)} (over balance)"
                )
        yield "| " + policy + " | " + " | ".join(cells) + " |"


def supplier_mix(index):
    bill = 45 * BTH
    costs = {}
    for policy in OUTPUTS:
        row = index[BTH, policy, "hidden", bill, LATER, "same_tags", "background"]
        paid = [
            exact_invoice(bill, row["ring_factor"], target) + row["checkout_quote_pico"]
            for target in (row["note_factor"], 1000)
        ]
        assert max(paid) < 51 * BTH and paid[0] <= paid[1]
        costs[policy] = paid
    direct, same = costs["background"]
    assert direct == same
    for policy, (retain, convert) in costs.items():
        crossover = (
            "All shares"
            if retain == convert
            else (f"{100 * (direct - retain) / (convert - retain):.2f}%")
        )
        if retain != convert:
            assert retain < direct < convert
        yield f"| {policy} | {bth(retain)} | {bth(convert)} | {crossover} |"
    # Two checkout inputs, one merchant input, one exact supplier output.
    flat = bill + 3 * UNIT
    yield f"| Flat size fee | {bth(flat)} | {bth(flat)} | Always lower |"


def burden(index):
    # Compare two starting portfolios for the same goods. If the larger
    # wallet receives no rebate, the smaller wallet needs at least this much
    # to bring its fee/balance ratio down to the larger wallet's ratio.
    older_notes = (BTH, 48_293_841_569_792)
    small, large = (50 * BTH + n for n in older_notes)
    bill = 45 * BTH
    for policy in (*OUTPUTS, "Flat size fee"):
        charges = []
        for older in older_notes:
            if policy == "Flat size fee":
                charges.append(3 * UNIT)
                continue
            row = index[older, policy, "hidden", bill, LATER, "same_tags", "background"]
            price = exact_invoice(bill, row["ring_factor"], 1000)
            debit = price + row["checkout_quote_pico"]
            assert debit < older + 50 * BTH
            charges.append(debit - bill)
        a, b = charges
        rebate = max(0, a - small * b // large)
        assert (a - rebate) * large <= b * small
        assert rebate == 0 or (a - rebate + 1) * large > b * small
        yield (
            f"| {policy} | {bth(a)} | {100 * a / small:.2f}% | {bth(b)} | "
            f"{100 * b / large:.2f}% | {bth(rebate)} |"
        )


def near_balance(index):
    for p in OUTPUTS:
        cells = []
        for a in (BTH, 48_293_841_569_792, 50 * BTH):
            r = index[
                a,
                p,
                "hidden",
                a + 50 * BTH - 65 * BTH // 100,
                LATER,
                "same_tags",
                "background",
            ]
            cells.append(bth(r["buyer_stranded"]) if r["funded"] else "—")
        yield "| " + p + " | " + " | ".join(cells) + " |"


def residual(prior, observable):
    groups = defaultdict(Counter)
    for value, n in prior.items():
        groups[observable(value)][value] = n
    total = sum(prior.values())
    return (
        -sum(
            n / total * math.log2(n / sum(g.values()))
            for g in groups.values()
            for n in g.values()
        )
        or 0.0
    )


def change_observation(index, prior, checkout_path):
    with checkout_path.open() as stream:
        tags = {
            (int(r["old_pico"]), r["output_policy"]): (
                int(r["old_ppm"]),
                int(r["new_ppm"]),
            )
            for r in csv.DictReader(stream)
        }
    for p in OUTPUTS:
        obs = {}
        for a in prior:
            r = index[a, p, "hidden", 45 * BTH, LATER, "same_tags", "background"]
            assert r["funded"] and r["buyer_fee"] > 0 and r["merchant_fee"] > 0
            initial = (r["checkout_quote_pico"], tags[a, p])
            obs[a] = (initial, r["merchant_fee"], r["buyer_fee"])
        values = [residual(prior, lambda v: obs[v][:k]) for k in (1, 2, 3)]
        yield "| " + p + " | " + " | ".join(f"{v:.3f}" for v in values) + " |"


def tables(csv_path, checkout_path, rings_path):
    index = validate(read(csv_path), checkout_path)
    prior = {
        int(v): n
        for v, n in json.loads(rings_path.read_bytes())[
            "sharedPaymentRingValueCounts"
        ].items()
    }
    assert sum(prior.values()) == 20
    return [
        "\n".join(rows)
        for rows in (
            incidence(index),
            supply(index, prior),
            drift(index),
            seller_prices(index),
            near_balance(index),
            change_observation(index, prior, checkout_path),
            supplier_mix(index),
            burden(index),
        )
    ]


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    for key in ("csv", "checkout", "rings"):
        ap.add_argument(key, type=Path)
    ap.add_argument("--check-report", type=Path)
    args = ap.parse_args()
    for table in tables(args.csv, args.checkout, args.rings):
        print(table, end="\n\n")
        if args.check_report and table not in args.check_report.read_text():
            raise SystemExit(
                "Published merchant incidence table differs from the paired quotes"
            )
