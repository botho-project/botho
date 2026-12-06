"""Compare two mixed-input pricing rules on the same reported holdings, invoices and rings."""

import argparse
from bisect import bisect_left
from collections import Counter, defaultdict
import csv
from dataclasses import dataclass, field
from functools import cache
from itertools import accumulate, pairwise, product
import json
from math import isclose
from pathlib import Path
from typing import NamedTuple

from change_reuse import market
from checkout_rebate_caps import PaymentFees
from checkout_sizes import BTH, DATA, YEARS
from fee_return_budget import render_csv
from invoice_access import Band, capital, quantize, single_bands
from liquid_wallets import receipt_pairs
from mixed_change import RETENTION, Signal, mixed_quote
from reported_balances import EVIDENCE, REBATES, annual_baskets
from reported_mixed_rebates import blend_bounds, rebate_screen
from second_checkout import accepted
from second_checkout_incidence import opening_terms
from return_invoice_privacy import held_out
from ring_checkout import SizeFloors
from ring_composition import counts, joint

OUTPUT = DATA / "ct-reported-mixed-inputs.csv"
COEXISTENCE = DATA / "ct-reported-mixed-coexistence.csv"
FEASIBILITY = DATA / "ct-reported-mixed-rebates.csv"
RULES = ("single", "wealth_curve", "wealth_factors", "hidden")
# The pooled rule and the proposed EpochOrigin factors are direct comparators.
# The separately curved effective-wealth control isolates the order of aggregation.
COMPARATOR = ("single", "hidden", "wealth_curve", "wealth_curve")
LIQUID_PERCENT = (10, 50, 100)


class Price(NamedTuple):
    origin_cap: int | None
    rebate_cap: int
    delivery_bth: float


def prices():
    # Carry forward the previously selected rebates, with no refitting to mixed checkouts.
    caps = {"lower": None, "cap_half_bth": BTH // 2, "cap_native_100": 412_316_860_416}
    with REBATES.open() as stream:
        rebates = {
            row["tariff"]: Price(
                caps[row["tariff"]],
                int(row["selected_ceiling_pico"]),
                float(row["five_bth_warm_delivery"]),
            )
            for row in csv.DictReader(stream)
            if row["population"] == "reported_common"
            and row["invoice_fee_limit"] == "ten_percent"
            and row["tariff"] in caps
        }
    assert rebates.keys() == caps.keys()
    for price in rebates.values():
        assert 14 * price.rebate_cap / BTH + price.delivery_bth < 5
    return {label: rebates[label] for label in caps}


def validator_floors():
    rows = json.loads((DATA / "ct-closed-issuance-incidence.json").read_bytes())
    values = {
        SizeFloors(**r["floors_pico"])
        for r in rows["scenarios"]
        if r["unit_pico"] == BTH // 400
        and r["miss_percent"] == 0
        and r["schedule"] == "ledger_linux_low"
    }
    (floors,) = values
    return floors


def bands(notes, state, floors, cap, quote=mixed_quote):
    """The first affordable single-origin route wins. Only its absence permits mixing."""
    _, _, destination, reward = market()
    factors = (destination[0], reward if state[1] == "reward" else destination[1])

    def capped(charge):
        return charge if cap is None else min(cap, charge)

    ordinary = []
    for index, value in enumerate(notes):
        if state[index] == "missing":
            continue
        charge = capped(
            quantize(
                capital(value, factors[index]) - capital(value, destination[index])
            )
        )
        for band in single_bands(
            value, floors.change_for(index) + charge, floors.single_exact + charge
        ):
            signal = Signal(
                band.fee, (RETENTION, 0)[index], 1, (int(state[index] == "reward"),)
            )
            ordinary.append((band, signal))

    schedules = [ordinary]
    for rule in RULES[1:]:
        options = ordinary.copy()
        if "missing" not in state:
            mixed = quote(*notes, *factors, 0, rule, "bands_8")
            fee = floors.two_inputs + capped(mixed.fee)
            signal = Signal(fee, mixed.older_ppm, 2, (int(state[1] == "reward"),))
            options.append((Band(1, sum(notes) - fee, fee), signal))
        schedules.append(options)
    return schedules


class InvoiceMenu:
    def __init__(self, weights):
        self.values = sorted(weights)
        self.cumulative = list(
            accumulate((weights[v] for v in self.values), initial=0.0)
        )

    def mass(self, low, stop):
        return (
            self.cumulative[bisect_left(self.values, stop)]
            - self.cumulative[bisect_left(self.values, low)]
        )


def priced_intervals(schedules):
    """Partition integer invoice amounts at every funding and 10%-fee boundary."""
    allowed = [
        [
            (max(b.low, 10 * b.fee), b.high + 1, s)
            for b, s in routes
            if max(b.low, 10 * b.fee) <= b.high
        ]
        for routes in schedules
    ]
    ends = sorted(
        {x for routes in allowed for low, stop, _ in routes for x in (low, stop)}
    )
    for low, stop in pairwise(ends):
        choices = tuple(
            next((s for a, b, s in routes if a <= low < b), None) for routes in allowed
        )
        if any(choices):
            yield low, stop, choices


def menus(panels, population):
    common = Counter()
    own = [defaultdict(Counter), defaultdict(Counter)]
    for group, panel in enumerate(panels):
        for b in panel:
            invoice = b.timed[0][1]
            common[invoice] += b.mass / 2
            own[group][b.opening][invoice] += b.mass
    common_menu = InvoiceMenu(common)
    for group, holdings in enumerate(own):
        for opening, weights in holdings.items():
            if population == "reported_own":
                yield group, opening, 1.0, InvoiceMenu(weights)
            else:
                yield group, opening, weights.total(), common_menu


@dataclass
class Outcomes:
    signals: Counter = field(default_factory=Counter)
    payments: PaymentFees = field(default_factory=PaymentFees)
    mixed: float = 0.0
    net: float = 0.0
    gross: float = 0.0
    fees: float = 0.0
    awards: float = 0.0
    only_here: float = 0.0
    shared_fee_diff: float = 0.0

    def record(self, signal, other, opening, weight, credit):
        self.signals[signal] += weight
        self.payments.record(signal.fee, weight, opening)
        self.mixed += weight * (signal.inputs == 2)
        self.only_here += weight * (other is None)
        if other is not None:
            self.shared_fee_diff += weight * (signal.fee - other.fee) / BTH
        rebate = min(signal.fee, credit)
        self.fees += weight * signal.fee / BTH
        self.awards += weight * rebate / BTH
        self.gross += weight * 10000 * signal.fee / opening
        self.net += weight * 10000 * (signal.fee - rebate) / opening

    def observed(self, full):
        result = Counter()
        for signal, mass in self.signals.items():
            result[signal if full else signal.fee] += mass
        total = result.total()
        return {key: mass / total for key, mass in result.items()}


def annual(panels, population, liquidity, floors, price, states, quote):
    cap, credit, _ = price
    outcomes = [[Outcomes(), Outcomes()] for _ in RULES]
    for g, opening, share, menu in menus(panels, population):
        for notes in receipt_pairs(opening * liquidity // 100):
            for state, chance in states.items():
                if chance == 0:
                    continue
                schedules = bands(notes, state, floors, cap, quote)
                for low, stop, choices in priced_intervals(schedules):
                    weight = menu.mass(low, stop) * share * chance / 2
                    if weight <= 0:
                        continue
                    for k, chosen in enumerate(choices):
                        other = choices[RULES.index(COMPARATOR[k])]
                        if chosen is not None:
                            if chosen.inputs == 2:
                                exact = sum(notes) - chosen.fee
                                # The two-input floor was measured on a payment with change.
                                assert not (
                                    low <= exact < stop
                                    and menu.mass(exact, exact + 1) > 0
                                )
                            outcomes[k][g].record(
                                chosen, other, opening, weight, credit
                            )
    for g in range(2):
        single, pooled, separate, weighted = [pair[g] for pair in outcomes]
        for augmented in (pooled, separate, weighted):
            assert isclose(
                augmented.signals.total() - augmented.mixed,
                single.signals.total(),
                abs_tol=1e-10,
            )
        assert isclose(
            pooled.signals.total() - weighted.signals.total(),
            pooled.only_here - weighted.only_here,
            abs_tol=1e-10,
        )
        assert isclose(pooled.shared_fee_diff, -weighted.shared_fee_diff, abs_tol=1e-10)
    return outcomes


def population_signal(one, two, two_share):
    counts = Counter()
    for wallet, share in ((one, 1 - two_share), (two, two_share)):
        for signal, mass in wallet.signals.items():
            counts[signal] += share * mass
    total = counts.total()
    return {symbol: mass / total for symbol, mass in counts.items()}


def first_checkout_control(panels, population, floors, price, factors):
    """Price the identical first invoices in the prior one-origin, mature-note population."""
    cap, credit, _ = price
    pair = [Outcomes(), Outcomes()]
    for g, opening, share, menu in menus(panels, population):
        for face in (opening, opening // 2):
            for amount, (before, after) in zip(
                menu.values, pairwise(menu.cumulative), strict=True
            ):
                result = accepted(
                    face,
                    amount,
                    *factors,
                    True,
                    (floors.single_exact, floors.older_change),
                    surcharge_cap=cap,
                )
                if result is not None:
                    symbol = Signal(result[0], RETENTION, 1, (1,))
                    pair[g].record(
                        symbol, symbol, opening, share * (after - before) / 2, credit
                    )
    return pair


def study(folder, cases=None):
    frequencies = joint(counts(), 180, 50)
    floors = validator_floors()
    cashflow = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    share = cashflow["awards_pico"] / cashflow["fees_pico"]

    @cache
    def quote(a, b, old, new, unit, rule, tags):
        result = mixed_quote(a, b, old, new, unit, rule, tags)
        if cases is not None:
            print(
                a,
                b,
                old,
                new,
                unit,
                rule,
                tags,
                result.older_ppm,
                result.fee,
                sep=",",
                file=cases,
            )
        return result

    tables = [], [], []
    for sample, require_pair in (
        ("all_merchant_days", False),
        ("two_purchase_days", True),
    ):
        panels = [annual_baskets(folder, y, require_pair=require_pair) for y in YEARS]
        for target, source in zip(
            tables, compare(panels, frequencies, floors, share, quote), strict=True
        ):
            target.extend(dict(sample=sample, **row) for row in source)
    return tables


def compare(panels, frequencies, floors, share, quote):
    rows, coexistence = [], []
    _, one_origin_factors = opening_terms(json.loads(EVIDENCE.read_bytes()))

    @cache
    def control(year_index, population, price):
        return first_checkout_control(
            panels[year_index], population, floors, price, one_origin_factors
        )

    histories = defaultdict(dict)
    for (price_name, price), liquidity, population in product(
        prices().items(), LIQUID_PERCENT, ("reported_common", "reported_own")
    ):
        history = [
            annual(p, population, liquidity, floors, price, frequencies, quote)
            for p in panels
        ]
        for i, rule in enumerate(RULES):
            accuracies = []
            for full in (False, True):
                distribution = [[o.observed(full) for o in year[i]] for year in history]
                accuracies.append(held_out(distribution[:-1], distribution[-1]))
            blend_scores = {}
            if rule != "single":
                # Pool offers before conditioning on completion; the observer receives no portfolio label.
                for fraction in (0.0, 0.25, 0.5):
                    distributions = [
                        [
                            population_signal(one, two, fraction)
                            for one, two in zip(
                                control(j, population, price), year[i], strict=True
                            )
                        ]
                        for j, year in enumerate(history)
                    ]
                    blend_scores[
                        f"public_accuracy_at_{int(fraction * 100)}pct_two_origin"
                    ] = held_out(distributions[:-1], distributions[-1])
            for y, year in zip(YEARS, history, strict=True):
                small, large = year[i]
                if rule != "single":
                    coexistence.append(
                        dict(
                            year=y,
                            population=population,
                            tariff=price_name,
                            rule=rule,
                            liquid_percent=liquidity,
                            **{
                                k: f"{v:.9f}" if y == YEARS[-1] else ""
                                for k, v in blend_scores.items()
                            },
                            **blend_bounds(
                                control(YEARS.index(y), population, price),
                                year[i],
                                share,
                                price.delivery_bth,
                            ),
                        )
                    )
                histories[price_name, rule][y, population, liquidity] = year[i]
                record = dict(
                    year=y,
                    population=population,
                    liquid_percent=liquidity,
                    tariff=price_name,
                    rule=rule,
                    survey_days=sum(map(len, panels[YEARS.index(y)])),
                    comparison_rule=COMPARATOR[i],
                    rebate_cap_pico=price.rebate_cap,
                )
                for name, outcome in zip(
                    ("small", "large"), (small, large), strict=True
                ):
                    for key, value in (
                        ("coverage", outcome.signals.total()),
                        ("mixed_per_offer", outcome.mixed),
                        ("covered_only_by_this_rule", outcome.only_here),
                        (
                            "fee_difference_on_common_completions_bth_per_offer",
                            outcome.shared_fee_diff,
                        ),
                        ("gross_bps", outcome.gross),
                        ("net_bps", outcome.net),
                    ):
                        record[f"{name}_{key}"] = f"{value:.9f}"
                margin = (
                    share * (small.fees + large.fees) - small.awards - large.awards
                ) / 2
                record["award_budget_left_bth_per_offer"] = f"{margin:.9f}"
                for key, score in zip(
                    ("fee_accuracy", "public_accuracy"), accuracies, strict=True
                ):
                    record[key] = (
                        f"{score:.9f}" if y == YEARS[-1] and score is not None else ""
                    )
                rows.append(record)
    return rows, list(rebate_screen(histories, share)), coexistence


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    parser.add_argument("--quote-cases", type=argparse.FileType("w"))
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--write", action="store_true")
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, table in zip(
        (OUTPUT, FEASIBILITY, COEXISTENCE),
        study(args.diaries, args.quote_cases),
        strict=True,
    ):
        result = render_csv(table)
        if args.write:
            path.write_text(result)
        elif path.read_text() != result:
            raise SystemExit(
                f"{path.name} differs from the reported-balance mixed-input replay"
            )
