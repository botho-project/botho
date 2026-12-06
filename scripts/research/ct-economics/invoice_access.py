"""Compare one-invoice access, exact-drain splits and the public fees on identical payment rings."""

import argparse
import csv
import json
import math
from collections import Counter
from pathlib import Path
from typing import NamedTuple

BTH = 10**12
UNIT = BTH // 4
CENT = BTH // 100
RULES = ("hidden", "bucket", "declared", "equal", "maximum", "per_input")
OUTPUTS = ("equal_tags", "proportional", "older_only", "newer_only", "background")


def quantize(charge):
    step = 1 << max(0, charge.bit_length() - 2)
    return ((charge + step - 1) // step) * step


def capital(value, factor):
    # Five years at 200 bps and zero holding accrual at this checkpoint.
    return value * (min(6000, max(1000, factor)) - 1000) // 50_000


def checked(path, rings):
    with path.open() as stream:
        rows = {}
        for raw in csv.DictReader(stream):
            r = {
                k: v if k in ("output_policy", "rule") else int(v) if v else None
                for k, v in raw.items()
            }
            rule, a, b = r["rule"], r["old_pico"], r["new_pico"]
            key = a, r["output_policy"], rule
            assert key not in rows and r["output_policy"] in OUTPUTS and b == 50 * BTH
            total = a + b

            def due(v, f):
                return max(0, capital(v, f) - capital(v, r["output_factor"]))

            if rule == "per_input":
                gross = due(a, r["old_factor"]) + due(b, r["new_factor"])
                assert r["aggregate"] is None and r["output_total_fee"] is None
            else:
                gross = due(total, r["aggregate"])
                # The output basis must clear at an allowed fee. Check every endpoint.
                possible = {0, 1} | {
                    mantissa << shift
                    for shift in range(total.bit_length())
                    for mantissa in (2, 3)
                }
                fees = [
                    2 * UNIT + s
                    for s in possible
                    if 2 * UNIT + s < total
                    and quantize(due(total - 2 * UNIT - s, r["aggregate"])) == s
                ]
                assert fees == (
                    [] if r["output_total_fee"] is None else [r["output_total_fee"]]
                )
            assert r["input_total_fee"] == 2 * UNIT + quantize(gross)
            rows[key] = r
    all_values = {r["notePico"] for r in rings["rings"]} | set(
        map(int, rings["sharedPaymentRingValueCounts"])
    )
    expected = {(v, p, rule) for v in all_values for p in OUTPUTS for rule in RULES}
    expected.update((50 * BTH, p, "curve_proxy") for p in OUTPUTS)
    assert set(rows) == expected
    for v in all_values:
        for p in OUTPUTS:
            for field in ("aggregate", "input_total_fee", "output_total_fee"):
                assert rows[v, p, "hidden"][field] == rows[v, p, "declared"][field]
    return rows


class Band(NamedTuple):
    low: int
    high: int
    fee: int


def ordinary(r):
    value, change, drain = r["notePico"], r["withChangeFeePico"], r["drainFeePico"]
    assert change == drain + UNIT
    return single_bands(value, change, drain)


def single_bands(value, change, drain):
    return [
        Band(1, value - change - 1, change),
        Band(value - drain, value - drain, drain),
    ]


def prices(a, b):
    first, second = ordinary(a), ordinary(b)
    both = [
        Band(p.low + q.low, p.high + q.high, p.fee + q.fee)
        for p in first
        for q in second
    ]
    return first + second, both


def best(bands, amount, cap=None):
    return min(
        (
            fee
            for lo, hi, fee in bands
            if lo <= amount <= hi and (cap is None or fee <= cap)
        ),
        default=None,
    )


def bth(x):
    return "—" if x is None else f"{x / BTH:.6f}"


def headline(old, new, rows):
    for r in old:
        a = r["notePico"]
        amount = 50 * BTH
        single, both = prices(r, new)
        fields = [best(single, amount), best(both, amount)]
        for rule in ("hidden", "bucket", "equal", "maximum"):
            f = rows[a, "equal_tags", rule]["input_total_fee"]
            fields.append(f if amount + f <= a + new["notePico"] else None)
        yield f"| {bth(a)} | " + " | ".join(bth(v) for v in fields) + " |"


def coverage(old, new, rows):
    for r in old:
        a = r["notePico"]
        balance = a + new["notePico"]
        invoices = balance // CENT
        single, both = prices(r, new)
        fee = rows[a, "equal_tags", "hidden"]["input_total_fee"]
        for cap in (None, 65 * CENT):
            counts = Counter()
            for cents in range(1, invoices + 1):
                amount = cents * CENT
                one = best(single, amount, cap) is not None
                two = best(both, amount, cap) is not None
                mixed = amount + fee <= balance and (cap is None or fee <= cap)
                counts["one"] += one
                counts["two"] += one or two
                counts["new"] += one or mixed
                counts["extra"] += mixed and not (one or two)
            label = "None" if cap is None else "0.65 BTH"
            yield (
                f"| {bth(a)} | {label} | {invoices:,} | {counts['one']:,} | {counts['two']:,} | "
                f"{counts['new']:,} | {counts['extra']:,} |"
            )


def entropy(counts):
    total = sum(counts.values())
    return -sum(w / total * math.log2(w / total) for w in counts.values()) or 0.0


def visibility(rings, rows):
    prior = {int(v): w for v, w in rings["sharedPaymentRingValueCounts"].items()}
    assert sum(prior.values()) == 20
    by_value = {r["notePico"]: r for r in rings["rings"]}
    assert (
        len(
            {
                tuple((p["id"], p["index"]) for p in by_value[v]["members"])
                for v in prior
                if v in by_value
            }
        )
        == 1
    )
    for policy, rule in [
        ("equal_tags", r) for r in ("hidden", "bucket", "declared", "equal", "maximum")
    ] + [
        ("proportional", "hidden"),
        ("older_only", "hidden"),
        ("newer_only", "hidden"),
        ("background", "hidden"),
    ]:

        def observed(invoice, cap=None):
            money, public, values = Counter(), Counter(), Counter()
            for v, w in prior.items():
                row = rows[v, policy, rule]
                fee = row["input_total_fee"]
                if invoice + fee > v + 50 * BTH or (cap is not None and fee > cap):
                    continue
                extra = None
                if rule == "bucket":
                    extra = v.bit_length() - 1
                elif rule == "declared":
                    divisor = math.gcd(v, 50 * BTH)
                    extra = (v // divisor, 50 * BTH // divisor)
                values[v] += w
                money[fee] += w
                public[fee, row["old_ppm"], row["new_ppm"], extra] += w
            return money, public, values

        money, public, _ = observed(45 * BTH)
        assert sum(money.values()) == 20
        control = f"| {policy} | {rule} | {len(money)} | {entropy(money):.3f} | {entropy(public):.3f} |"
        cells = []
        for cap in (None, 65 * CENT):
            _, disclosed, values = observed(50 * BTH, cap)
            funded = sum(disclosed.values())
            cells.extend(
                [
                    f"{funded}/20",
                    f"{max(0.0, entropy(values) - entropy(disclosed)):.3f}"
                    if funded
                    else "—",
                ]
            )
        yield control, f"| {policy} | {rule} | " + " | ".join(cells) + " |"


def policy_table(rows):
    for policy in OUTPUTS:
        fields = [
            rows[v, policy, "hidden"]["input_total_fee"]
            for v in (BTH, 24 * BTH, 25_293_841_569_792, 48_293_841_569_792, 50 * BTH)
        ]
        yield f"| {policy} | " + " | ".join(map(bth, fields)) + " |"


def run(fixture, prices_path):
    rings = json.loads(fixture.read_text())
    rows = checked(prices_path, rings)
    old = sorted(
        (r for r in rings["rings"] if r["epoch"] == 0), key=lambda r: r["notePico"]
    )
    (new,) = [r for r in rings["rings"] if r["epoch"] == 1]
    control, required = zip(*visibility(rings, rows))
    return [
        "\n".join(table)
        for table in (
            headline(old, new, rows),
            coverage(old, new, rows),
            policy_table(rows),
            control,
            required,
        )
    ]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rings", type=Path)
    parser.add_argument("prices", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    for table in run(args.rings, args.prices):
        print(table, end="\n\n")
        if args.check_report and table not in args.check_report.read_text():
            raise SystemExit(
                "Published invoice table differs from the measured rings and price replay"
            )
