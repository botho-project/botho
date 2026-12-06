"""What can a funded customer pay after a small return reaches a second address?"""

import argparse
from bisect import bisect_left, bisect_right
from collections import Counter
from fractions import Fraction as F
from functools import cache
import json
from pathlib import Path

from fee_return_budget import DATA, decimal, render_csv
from checkout_sizes import BTH, YEARS
from ring_checkout import diary_samples

EVIDENCE = (
    DATA.parents[1]
    / "operations/testnet-stress-evidence/2026-12-06-ct-matched-returns.json"
)
BINS = DATA / "ct-return-invoice-bins.json"
CAPACITY = DATA / "ct-return-inventory-capacity.csv"
INVOICES = DATA / "ct-return-invoice-coverage.csv"
AGES = (100, 200, 400, 720, 1440)
ROUTES = (1, 2, 4)  # principal, return, both


def windows(tip, birth):
    age = tip - birth
    width = 2 * (age * 500 // 10_000)
    for offset in range(width + 1):
        low = max(10, age - offset)
        yield tip - (age - offset + width), tip - low


def availability(heights, tip, first, second):
    """Exact probabilities for two independent, uniformly offset wallet windows."""

    def count(lo, hi):
        return max(0, bisect_right(heights, hi) - bisect_left(heights, lo))

    masks = Counter()
    for a, b in windows(tip, first):
        n = count(a, b)
        for c, d in windows(tip, second):
            m = count(c, d)
            mask = int(n >= 20) + 2 * int(m >= 20)
            # Each single excludes its own real. A pair excludes both reals
            # in both windows and needs 38 distinct decoys overall.
            if (
                n - 1 - int(a <= second <= b) >= 19
                and m - 1 - int(c <= first <= d) >= 19
                and n + m - count(max(a, c), min(b, d)) - 2 >= 38
            ):
                mask |= 4
            masks[mask] += 1
    return masks


@cache
def schedules():
    # Closed single-input payments with change use the measured older-input
    # floor. The installed candidate uses 0.25 BTH * max(inputs, outputs).
    installed = ("installed", (BTH // 4, BTH // 2, BTH // 2))
    source = json.loads((DATA / "ct-closed-issuance-incidence.json").read_bytes())
    seen = {}
    for row in source["scenarios"]:
        if row["unit_pico"] != BTH // 400 or row["schedule"] != "ledger_linux_low":
            continue
        floors = row["floors_pico"]
        miss = row["miss_percent"]
        values = (floors["single_exact"], floors["older_change"], floors["two_inputs"])
        label = "linux_" + str(miss)
        assert seen.setdefault(label, values) == values
    assert len(seen) == 5
    return (installed, *sorted(seen.items()))


def menu(notes, origin, floors):
    exact, change, pair = floors
    return [
        (notes[0], exact + origin[0], change + origin[0]),
        (notes[1], exact + origin[1], change + origin[1]),
        (sum(notes), pair + origin[2], pair + origin[2]),
    ]


def eligible(amount, menu, limited):
    """Return a bit mask of routes that fund this exact invoice and fee limit."""
    mask = 0
    for bit, (face, exact, change) in zip(ROUTES, menu, strict=True):
        fee = (
            exact
            if face == amount + exact
            else change
            if face > amount + change
            else None
        )
        if fee is not None and (not limited or 10 * fee <= amount):
            mask |= bit
    return mask


def prices(evidence):
    return {(r["age"], r["group"]): r["surcharges"] for r in evidence["prices"]}


def scenarios(evidence):
    fees = prices(evidence)
    for group, wallet in evidence["wallets"].items():
        notes = [wallet[k]["amount"] for k in ("principal", "return")]
        for age in AGES:
            for name, floors in schedules():
                yield group, age, name, menu(notes, fees[age, group], floors)


def invoice_bins(evidence, folder):
    """Retain counts and survey weights by eligibility, without individual records."""
    samples = diary_samples(folder)
    unique_menus = {}
    for group, age, name, choices in scenarios(evidence):
        key = tuple(choices)
        unique_menus[key] = choices
    bins = []
    for choices in unique_menus.values():
        years = []
        for year, (days, _) in zip(YEARS, samples, strict=True):
            for donor in (0, 1):
                subset = [day for day in days if day.group == donor]
                uncapped, capped = Counter(), Counter()
                for day in subset:
                    amount = day.timed[0][1]
                    # The same eligibility bin can identify the public fee because
                    # no recorded invoice equals an exact drain in any menu.
                    assert all(amount != face - exact for face, exact, _ in choices)
                    uncapped[eligible(amount, choices, False)] += day.weight
                    capped[eligible(amount, choices, True)] += day.weight
                weights = [[str(c[i]) for i in range(8)] for c in (uncapped, capped)]
                years.append(
                    dict(year=year, panel=donor, offers=len(subset), weights=weights)
                )
        bins.append(dict(menu=choices, years=years))
    return bins


def capacities(choices, available):
    # The highest invoice that leaves change need not be the largest payable
    # invoice. An exact one-output drain can have a lower fee.
    change = drain = 0
    for bit, (face, exact_fee, change_fee) in zip(ROUTES, choices, strict=True):
        if available & bit:
            change = max(change, face - change_fee - 1)
            drain = max(drain, face - exact_fee, face - change_fee - 1)
    return change, drain


def coverage(weights, masks):
    totals = Counter()
    for possible, draws in masks.items():
        for offered, weight in enumerate(weights):
            routes = possible & offered
            mass = weight * draws
            if routes & 1:
                totals["baseline"] += mass
            elif routes & 2:
                totals["added_return_alone"] += mass
            elif routes & 4:
                totals["added_pair_required"] += mass
            if routes:
                totals["after"] += mass
            if routes & 6:
                totals["can_spend_return"] += mass
            if routes & 4:
                totals["can_spend_pair"] += mass
    totals["added"] = totals["added_return_alone"] + totals["added_pair_required"]
    assert totals["after"] == totals["baseline"] + totals["added"]
    denom = sum(weights) * masks.total()
    return {
        key: decimal(totals[key] / denom)
        for key in (
            "baseline",
            "after",
            "added",
            "added_return_alone",
            "added_pair_required",
            "can_spend_return",
            "can_spend_pair",
        )
    }


def check_customer_inventory(wallets, inventory):
    """Verify both observed scans contain precisely the intended principal and return."""
    for group, receipts in wallets.items():
        for view, kinds in (
            ("principal", ("principal",)),
            ("default", ("principal", "return")),
        ):
            scan = inventory[f"{group}-{view}"]
            expected = [dict(**receipts[kind], index=0) for kind in kinds]
            if (
                scan["nativeRewards"] != 0
                or scan["confidentialReceipts"] != len(expected)
                or scan["valuePico"] != sum(n["amount"] for n in expected)
                or scan["notes"] != expected
            ):
                raise ValueError(
                    f"Ownership scan differs from the {group} {view} receipt portfolio"
                )


def funding_heights(evidence):
    return sorted(
        [
            *range(evidence["firstRewardHeight"], evidence["lastRewardHeight"] + 1),
            *(h for h, n in evidence["paymentOutputCounts"] for _ in range(n)),
        ]
    )


def study(evidence, bins):
    check_customer_inventory(evidence["wallets"], evidence["ownedBeforePurchases"])
    heights = funding_heights(evidence)
    assert sum(n for _, n in evidence["paymentOutputCounts"]) < 20
    by_menu = {tuple(map(tuple, row["menu"])): row["years"] for row in bins}
    birth = max(w["return"]["height"] for w in evidence["wallets"].values())
    masses = {}
    inventory, coverage_rows = [], []
    for group, age, name, choices in scenarios(evidence):
        w = evidence["wallets"][group]
        if (group, age) not in masses:
            masses[group, age] = availability(
                heights, birth + age, w["principal"]["height"], w["return"]["height"]
            )
        masks = masses[group, age]
        vals = [0, 0]
        for mask, draws in masks.items():
            before = capacities(choices, mask & 1)
            after = capacities(choices, mask)
            for i in (0, 1):
                vals[i] += draws * (after[i] - before[i])
        key = dict(group=group, blocks_since_last_return=age, price=name)
        inventory.append(
            dict(
                **key,
                window_pairs=masks.total(),
                principal_possible=sum(v for k, v in masks.items() if k & 1),
                return_possible=sum(v for k, v in masks.items() if k & 2),
                pair_possible=sum(v for k, v in masks.items() if k & 4),
                single_change_fee_pico=choices[0][2],
                pair_change_fee_pico=choices[2][2],
                with_change_gain_bth=decimal(F(vals[0], masks.total() * BTH), 12),
                largest_invoice_gain_bth=decimal(F(vals[1], masks.total() * BTH), 12),
            )
        )
        for panel in by_menu[tuple(choices)]:
            for limit, weights in zip(
                ("none", "ten_percent"), panel["weights"], strict=True
            ):
                coverage_rows.append(
                    dict(
                        **key,
                        year=panel["year"],
                        panel=("lower", "higher")[panel["panel"]],
                        offers=panel["offers"],
                        limit=limit,
                        **coverage(list(map(F, weights)), masks),
                    )
                )
    return inventory, coverage_rows


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--diaries",
        type=Path,
        help="Recalculate the aggregate invoice bins from the three pinned archives",
    )
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = p.parse_args()
    evidence = json.loads(EVIDENCE.read_bytes())
    if args.diaries:
        bins = invoice_bins(evidence, args.diaries)
        rendered = json.dumps(bins, separators=(",", ":"), sort_keys=True) + "\n"
        if args.write:
            BINS.write_text(rendered)
        elif BINS.read_text() != rendered:
            raise SystemExit("Matched-invoice bins differ")
    else:
        bins = json.loads(BINS.read_bytes())
    for path, rows in zip((CAPACITY, INVOICES), study(evidence, bins), strict=True):
        rendered = render_csv(rows)
        if args.write:
            path.write_text(rendered)
        elif path.read_text() != rendered:
            raise SystemExit(f"{path.name} differs")
