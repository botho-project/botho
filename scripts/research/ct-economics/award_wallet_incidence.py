"""Test matched-invoice fee parity against wallet-level award allocations."""

import argparse
from fractions import Fraction
import gzip
from itertools import accumulate
import json

from award_owners import (
    DATA,
    FIXTURE,
    OWNERS,
    RESULT,
    SEEDS,
    Ledger,
    cohort,
    load_trace,
)
from award_table import span

OUT = DATA / "ct-award-wallet-incidence.json"
SIZE = 32


def award_amounts(ledger, routing):
    groups = []
    for row in routing["runs"]:
        if row["confidential_wallets"] != SIZE:
            continue
        private = cohort(SIZE, row["seed"])
        receipts = ledger.run(private, row["confidential_grants"])[0]
        amounts = {}
        for key, wallets in (
            ("adopters", private),
            ("others", set(range(64)) - private),
        ):
            ranked = sorted(receipts[w].total() for w in wallets)
            assert (
                sum(ranked) == sum(row[key]["awards"].values()) and len(ranked) == SIZE
            )
            amounts[key] = ranked
        groups.append(
            dict(grants=row["confidential_grants"], seed=row["seed"], **amounts)
        )
    assert len(groups) == 2 * len(SEEDS)
    return groups


def allocations(private, native):
    """For k private smaller wallets, sum the least, mean and most they can receive."""
    n = len(private)
    assert n > 0 and n == len(native)
    private_prefix, native_prefix = [
        list(accumulate(group, initial=0)) for group in (private, native)
    ]
    private_total, native_total = private_prefix[-1], native_prefix[-1]
    pool = private_total + native_total
    result = []
    for k in range(n + 1):
        least = private_prefix[k] + native_prefix[n - k]
        most = pool - private_prefix[n - k] - native_prefix[k]
        mean = Fraction(k * private_total + (n - k) * native_total, n)
        assert least <= mean <= most
        result.append((least, mean, most))
    return pool, result


def compare(outcomes, scale, gross_gap):
    passed = {key: [0] * len(outcomes[0][1]) for key in ("least", "mean", "most")}
    maxima = {key: [] for key in passed}
    for pool, amounts in outcomes:
        # 2(S - X) <= L - (P - X) at net fee parity for balances of 1 and 2.
        required = (scale * gross_gap + pool) / 3
        for j, key in enumerate(passed):
            valid = [k for k, row in enumerate(amounts) if row[j] >= required]
            maxima[key].append(max(valid, default=-1))
            for k in valid:
                passed[key][k] += 1
    return dict(
        parity_seeds_by_private_smaller_count=passed,
        maximum_private_smaller_across_seeds={
            key: [min(values), max(values)] for key, values in maxima.items()
        },
    )


def study(ledger, routing, diaries):
    groups = award_amounts(ledger, routing)
    by_grants = {
        grants: [
            allocations(g["adopters"], g["others"])
            for g in groups
            if g["grants"] == grants
        ]
        for grants in (False, True)
    }
    fees = routing["native_wallet_fees"]
    bases = {"all_fees": fees + routing["external_funding_fees"], "wallet_fees": fees}
    comparisons = []
    for scenario in diaries["results"]:
        for year, outcomes in zip(diaries["years"], scenario["years"], strict=True):
            small, large = [
                sum(map(Fraction, row.values()))
                for row in outcomes["fee_bps_of_opening_per_day"]
            ]
            gap = 2 * (small - large) / (small + 2 * large)
            for grants, replays in by_grants.items():
                for name, total in bases.items():
                    comparisons.append(
                        dict(
                            invoices=scenario["invoices"],
                            rule=scenario["rule"],
                            unit_pico=scenario["unit_pico"],
                            year=year,
                            confidential_grants=grants,
                            fee_base=name,
                            **compare(replays, total, gap),
                        )
                    )
    return dict(
        opening_balances_bth=[100, 200],
        wallets_per_group=SIZE,
        gross_fee_bases_pico=bases,
        ranked_awards_pico=groups,
        comparisons=comparisons,
    )


def range_string(values):
    if min(values) < 0:
        return "none" if max(values) < 0 else f"none to {max(values)}"
    return span(values)


def incidence_table(data):
    lines = [
        "| 2025 invoice source | Fee calculation | With external funding, maximum confidential senders among 32 smaller wallets, native grants (expected / best) | Same maximum, confidential grants (expected / best) |",
        "| --- | --- | ---: | ---: |",
    ]
    refs = [
        r
        for r in data["comparisons"]
        if r["year"] == 2025
        and r["unit_pico"] == 25_000_000_000
        and r["fee_base"] == "wallet_fees"
    ]
    for invoices in ("lower", "higher"):
        for rule, label in (
            ("wealth_curve", "Average wealth first"),
            ("wealth_factors", "Average fee factors"),
        ):
            columns = []
            for grants in (False, True):
                (row,) = [
                    r
                    for r in refs
                    if r["invoices"] == invoices
                    and r["rule"] == rule
                    and r["confidential_grants"] == grants
                ]
                vals = row["maximum_private_smaller_across_seeds"]
                columns.append(
                    range_string(vals["mean"]) + " / " + range_string(vals["most"])
                )
            lines.append(
                f"| {invoices.capitalize()} | {label} | {columns[0]} | {columns[1]} |"
            )
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    with gzip.open(OWNERS, "rt") as src:
        ledger = Ledger(json.load(src), load_trace(FIXTURE))
    results = study(
        ledger,
        json.loads(RESULT.read_bytes()),
        json.loads((DATA / "ct-ring-same-invoices.json").read_bytes()),
    )
    serialized = json.dumps(results, indent=2, sort_keys=True) + "\n"
    if args.write:
        OUT.write_text(serialized)
    else:
        if OUT.read_text() != serialized:
            raise SystemExit("Matched-invoice award allocation results differ")
        report = (DATA.parent / "ct-award-wallet-routing.md").read_text()
        if "\n" + incidence_table(results) + "\n" not in report:
            raise SystemExit("Published matched-invoice routing table differs")


if __name__ == "__main__":
    main()
