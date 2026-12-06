"""Fund two household rebate payouts and return the sponsor's residual to the treasury."""

import argparse
import json
from pathlib import Path

from fee_return_budget import render_csv
from invoice_access import capital, quantize
from recurring_rebate_capacity import group_laws, paired_capacity
from reported_balances import tariffs
from reported_fee_refunds import OUTPUT as TABLES, cases, costs, refund_policy
from reported_mixed_inputs import (
    BTH,
    DATA,
    YEARS,
    annual_baskets,
    counts,
    joint,
    prices,
    validator_floors,
)

EVIDENCE = (
    DATA.parents[1]
    / "operations/testnet-stress-evidence/2026-12-06-ct-recurring-rebates.json"
)
OUTPUT = DATA / "ct-recurring-rebates.csv"
CAPACITY = DATA / "ct-recurring-rebate-capacity.csv"
SEED = 5 * BTH
REWARD = 50 * BTH
OFFERS = 14


def origin_charge(row, face, quotes):
    base = row["nativeFactor"] - 1000
    destination = 1000 + base * 950_000 // 1_000_000
    source = 1000 + base * row["maxWeight"] // 1_000_000
    # The rehearsal falls in the zero-accrual bootstrap interval.
    charge = quantize(capital(face, source) - capital(face, destination))
    if quotes is not None:
        quotes.add(
            (
                row["parentHeight"],
                row["origin"],
                row["grossPico"],
                row["oldest"],
                row["maxWeight"],
                face,
                charge,
            )
        )
    return charge


def route(terms, amounts, cap, floors, closed_floor, active, quotes=None):
    """One reward per seed. A complete active cycle returns all unused value in one output."""

    def fee(label, face, floor):
        return floor + min(cap, origin_charge(terms[label], face, quotes))

    a, b = amounts
    if active:
        funding = fee("current-funding", REWARD, floors.single_change)
        first = fee("current-first", SEED, floors.single_change)
        remaining = SEED - a - first
        if remaining <= 0:
            return None
        second = fee("current-second", remaining, floors.single_change)
        remaining -= b + second
        if remaining <= 0:
            return None
        sweep = fee("current-sweep", remaining, floors.single_exact)
        returned = remaining - sweep
        if returned <= 0:
            return None
        locked = 0
        treasury_debit = REWARD - (REWARD - SEED - funding) - returned
    else:
        # Reserve two pre-boundary seeds, one per payout. Both sets of change
        # need same-origin activity before this quiet sponsor can recycle them.
        funding = 2 * fee("old-funding", REWARD, floors.single_change)
        first = second = fee("old-first", SEED, closed_floor)
        if any(amount + first >= SEED for amount in amounts):
            return None
        sweep = returned = 0
        locked = 2 * SEED - a - b - first - second
        treasury_debit = 2 * SEED + funding
    fees = funding + first + second + sweep
    assert treasury_debit == a + b + fees + locked
    return dict(
        funding=funding,
        delivery=first + second,
        sweep=sweep,
        fees=fees,
        returned=returned,
        locked=locked,
        debit=treasury_debit,
    )


def invoice_pair(pair, refund):
    return tuple(
        round(OFFERS * sum(n * refund(f) for f, n in c.payments.counts.items()))
        for c in pair
    )


def cycle_fee_bounds(terms, cap, floors):
    lower = 2 * floors.single_change + floors.single_exact
    upper = lower
    for label in ("current-first", "current-second", "current-sweep"):
        row = terms[label]
        base = row["nativeFactor"] - 1000
        spread = base * row["maxWeight"] // 1_000_000 - base * 950_000 // 1_000_000
        # floor(x)-floor(y) <= ceil(x-y). Each input is bounded by the original seed.
        upper += min(cap, quantize((SEED * spread + 49_999) // 50_000))
    return lower, upper


def capacity_case(individual, year, menu, layout, refund, terms, price, floors, quotes):
    one, two = (
        individual[year, menu, "one"],
        individual[year, menu, layout],
    )
    laws = [
        group_laws(x, y, 0.25, OFFERS, refund) for x, y in zip(one, two, strict=True)
    ]

    def fits(small_amount, large_amount):
        return (
            route(
                terms,
                (small_amount, large_amount),
                price.origin_cap,
                floors,
                0,
                True,
                quotes,
            )
            is not None
        )

    return paired_capacity(
        laws,
        SEED,
        cycle_fee_bounds(terms, price.origin_cap, floors),
        fits,
    )


def study(diaries, evidence, quotes=None):
    terms = evidence["transactions"]
    for row in terms.values():
        face = row["amountPico"] + row["feePico"] + row["changePico"]
        size = (2 if row["changePico"] else 1) * (BTH // 4)
        assert size + origin_charge(row, face, quotes) == row["feePico"]
    panels = {y: annual_baskets(diaries, y, require_pair=False) for y in YEARS}
    states = joint(counts(), 180, 50)
    saved = json.loads(TABLES.read_bytes())
    cash = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    budget = cash["awards_pico"] / cash["fees_pico"]
    floors = validator_floors()
    cold = tariffs()["linux_low_100"][0][1]
    rows, capacity = [], []
    for tariff_name, price in prices().items():
        if price.origin_cap is None:
            continue
        portfolios = cases(panels, price, states)
        cohort = portfolios["quarter_two_origin"]
        for order in ("net", "both"):
            witness = saved[f"{tariff_name}/quarter_two_origin/{order}/delivery"][
                "witness"
            ]["rebate_pico"]
            refund = refund_policy(witness, order, price.delivery_bth)
            maximum = OFFERS * max(witness.values())
            for (year, menu, layout), pair in cohort.items():
                if year == 2025:
                    risk = capacity_case(
                        portfolios["each_portfolio"],
                        year,
                        menu,
                        layout,
                        refund,
                        terms,
                        price,
                        floors,
                        quotes,
                    )
                    capacity.append(
                        dict(
                            tariff=tariff_name,
                            order=order,
                            year=year,
                            menu=menu,
                            liquid_percent=int(layout.split("-")[-1]),
                            **risk,
                        )
                    )
                amounts = invoice_pair(pair, refund)
                if (tariff_name, order, year, menu, layout) == (
                    "cap_half_bth",
                    "net",
                    2025,
                    "reported_common",
                    "two-50",
                ):
                    assert amounts == (
                        terms["current-first"]["amountPico"],
                        terms["current-second"]["amountPico"],
                    )
                    assert amounts[0] == terms["old-first"]["amountPico"]
                gap, small_relief, _, gross_bth = costs(pair, refund, 0)
                gross = OFFERS * gross_bth * BTH
                for name, active, closed_floor in (
                    ("active_cycle", True, 0),
                    ("closed_cached", False, floors.older_change),
                    ("closed_fresh_scan", False, cold),
                ):
                    path = route(
                        terms,
                        amounts,
                        price.origin_cap,
                        floors,
                        closed_floor,
                        active,
                        quotes,
                    )
                    maximum_fits = (
                        route(
                            terms,
                            (maximum, maximum),
                            price.origin_cap,
                            floors,
                            closed_floor,
                            active,
                            quotes,
                        )
                        is not None
                    )
                    record = dict(
                        tariff=tariff_name,
                        order=order,
                        year=year,
                        menu=menu,
                        liquid_percent=int(layout.split("-")[-1]),
                        route=name,
                        small_payout_pico=amounts[0],
                        large_payout_pico=amounts[1],
                        maximum_single_payout_pico=maximum,
                        maximum_pair_fits=maximum_fits,
                        mean_pair_fits=path is not None,
                        gross_fees_bth=round(gross / BTH, 9),
                        award_share=round(budget, 9),
                        net_gap_bps=round(gap, 8),
                        small_99pct_gap_bps=round(gap + 0.01 * small_relief, 8),
                    )
                    record.update(
                        {
                            k + "_pico": path[k] if path else ""
                            for k in (
                                "funding",
                                "delivery",
                                "sweep",
                                "fees",
                                "returned",
                                "locked",
                                "debit",
                            )
                        }
                    )
                    expense = (sum(amounts) + path["fees"]) / gross if path else None
                    record.update(
                        expense_fraction=round(expense, 9) if path else "",
                        treasury_debit_fraction=round(path["debit"] / gross, 9)
                        if path
                        else "",
                        funded=expense is not None and expense <= budget,
                        funded_with_full_use=expense is not None
                        and expense <= budget
                        and gap <= 1e-8,
                        funded_with_small_99pct=expense is not None
                        and expense <= budget
                        and gap + 0.01 * small_relief <= 1e-8,
                    )
                    rows.append(record)
    return rows, capacity


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    parser.add_argument("--evidence", type=Path, default=EVIDENCE)
    parser.add_argument("--native-cases", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    quotes = set() if args.native_cases else None
    outcomes, capacity = study(
        args.diaries, json.loads(args.evidence.read_bytes()), quotes
    )
    csv, pressure = render_csv(outcomes), render_csv(capacity)
    if args.check:
        if csv != OUTPUT.read_text() or pressure != CAPACITY.read_text():
            raise SystemExit("Recurring rebate results differ")
    else:
        OUTPUT.write_text(csv)
        CAPACITY.write_text(pressure)
    if args.native_cases:
        args.native_cases.write_text(
            "".join(",".join(map(str, row)) + "\n" for row in sorted(quotes))
        )
