"""Price the same two-purchase menus against reported opening-balance distributions."""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from decimal import ROUND_HALF_UP
from itertools import product
import json
from math import isclose
from pathlib import Path
from typing import NamedTuple

from change_reuse import timed_days
from checkout_rebate_caps import DeliveryCosts, PaymentFees, evaluate
from checkout_sizes import BTH, DATA, YEARS, diary
from fee_return_budget import render_csv
from invoice_access import capital, quantize
from matched_return_use import EVIDENCE
from return_invoice_privacy import held_out
from second_checkout import PRINCIPALS, inventory, tariffs
from second_checkout_incidence import day_quotes, funding_windows, opening_terms

OUTPUT = DATA / "ct-reported-balances.csv"
REBATES = DATA / "ct-reported-balance-rebates.csv"
POPULATIONS = ("fixed_common", "reported_common", "reported_own")


class Basket(NamedTuple):
    opening: int
    timed: tuple
    mass: float
    person: str | None = None


def annual_baskets(folder, year, *, require_pair=True):
    records, _, _ = diary(folder / f"diary{year}.zip", year, True)
    by_day = defaultdict(list)
    for payment in records:
        by_day[payment.person, payment.day].append(payment)
    panels = [[], []]
    for records in by_day.values():
        if require_pair and len(records) < 2:
            continue
        (day,), _ = timed_days(records, scale="fixed")
        # Use the earlier $15/BTH sensitivity for balances and invoices alike.
        # Round the total to the nearest two picocredits so equal halves conserve value.
        opening = 2 * int(
            (records[0].checking * BTH / 30).to_integral_value(rounding=ROUND_HALF_UP)
        )
        first_min = day.timed[0][0]
        timed = tuple((minute - first_min, amount) for minute, amount in day.timed[:2])
        panels[day.group].append(
            Basket(
                opening,
                timed,
                float(day.weight),
                day.person,
            )
        )
    for group, panel in enumerate(panels):
        total = sum(b.mass for b in panel)
        panels[group] = [b._replace(mass=b.mass / total) for b in panel]
    return panels


def common_marginals(panels):
    menus = Counter()
    balances = [Counter(), Counter()]
    for group, panel in enumerate(panels):
        for basket in panel:
            menus[basket.timed] += basket.mass / 2
            balances[group][basket.opening] += basket.mass
    return menus, balances


def offers(population, group, panels, menus, balances):
    if population == "reported_own":
        yield from panels[group]
        return
    holdings = (
        balances[group] if population == "reported_common" else {PRINCIPALS[group]: 1}
    )
    for opening, stock_weight in holdings.items():
        for timed, menu_weight in menus.items():
            yield Basket(opening, timed, stock_weight * menu_weight)


@dataclass
class Bills:
    mass: float = 0.0
    fees: float = 0.0
    paid: float = 0.0
    fee_bps: float = 0.0
    one_bth_credit_bps: float = 0.0
    pairs: Counter = field(default_factory=Counter)
    payments: PaymentFees = field(default_factory=PaymentFees)

    def record(self, opening, mass, first, second):
        self.mass += mass
        paid = int(first is not None)
        fees = first or 0
        if first is not None:
            self.payments.record(first, mass, opening)
        for probability, fee in second:
            self.payments.record(fee, mass * probability, opening)
            paid += probability
            fees += probability * fee
            if first is not None:
                self.pairs[first, fee] += mass * probability
        self.paid += mass * paid
        self.fees += mass * fees / BTH
        self.fee_bps += mass * 10000 * fees / opening
        self.one_bth_credit_bps += mass * 10000 * BTH * paid / opening

    def signal(self, linked, omit=None):
        counts = Counter()
        pairs = self.pairs if omit is None else self.pairs - omit.pairs
        for pair, mass in pairs.items():
            counts[pair if linked else pair[0]] += mass
        total = counts.total()
        return {key: mass / total for key, mass in counts.items()}


def annual(
    panels, population, market, floors, cap, limit, faces=None, respondents=None
):
    birth, mix, heights, factors = market
    menus, balances = common_marginals(panels)
    result = [Bills(), Bills()]
    for group, bills in enumerate(result):
        for opening, timed, mass, person in offers(
            population, group, panels, menus, balances
        ):
            for reserve in (False, True):
                first, second = day_quotes(
                    timed,
                    opening,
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
                bills.record(opening, mass / 2, first, second)
                if respondents is not None:
                    respondents[group][person].record(opening, mass / 2, first, second)
                if faces is not None:
                    note = opening // 2 if reserve else opening
                    faces.add(note)
                    if first is not None and not reserve:
                        change = note - timed[0][1] - first
                        if change:
                            faces.add(change)
        counts = bills.payments.counts
        assert isclose(bills.mass, 1) and isclose(counts.total(), bills.paid)
        assert isclose(sum(fee * n / BTH for fee, n in counts.items()), bills.fees)
        assert isclose(bills.payments.rebate(0)[1], bills.fee_bps)
    return result


def training_price(years):
    # Every cohort and each training year have equal weight before conditioning on payment.
    fees = sum(b.fees for pair in years for b in pair)
    paid = sum(b.paid for pair in years for b in pair)
    return round(BTH * fees / paid)


def equalizing_credit(small, large):
    """A single BTH credit per completed purchase, with nonnegative mean net fee rates."""
    gap = small.fee_bps - large.fee_bps
    if gap <= 0:
        return 0.0
    difference = small.one_bth_credit_bps - large.one_bth_credit_bps
    if difference <= 0:
        return None
    credit = gap / difference
    for bills in (small, large):
        if credit * bills.one_bth_credit_bps > bills.fee_bps + 1e-8:
            return None
    return credit


def decimal(value):
    return "" if value is None else f"{value:.9f}"


def omission_ranges(years, respondents):
    """Remove all of one respondent's held-out days in both checking-balance panels."""
    training = [[b.signal(True) for b in pair] for pair in years[:-1]]
    gaps, scores = [], []
    for person in respondents[0].keys() | respondents[1].keys():
        rates, distributions = [], []
        for bills, members in zip(years[-1], respondents, strict=True):
            omitted = members.get(person, Bills())
            rates.append(
                (bills.fee_bps - omitted.fee_bps) / (bills.mass - omitted.mass)
            )
            distributions.append(bills.signal(True, omit=omitted))
        gaps.append(rates[0] - rates[1])
        scores.append(held_out(training, distributions))
    return min(gaps), max(gaps), min(scores), max(scores)


def rows_for(population, tariff, limit, flat, cap, years, respondents, award_share):
    scores = []
    for linked in (False, True):
        signals = [[b.signal(linked) for b in pair] for pair in years]
        scores.append(held_out(signals[:-1], signals[-1]))
    for year, pair in zip(YEARS, years, strict=True):
        fees = sum(b.fees for b in pair)
        paid = sum(b.paid for b in pair)
        credit = equalizing_credit(*pair)
        row = dict(
            population=population,
            tariff=tariff,
            year=year,
            invoice_fee_limit="ten_percent" if limit else "none",
            flat_fee_pico=flat if tariff == "trained_flat" else "",
            max_origin_charge_pico=cap if cap is not None else "",
            fee_bth_per_offered_day=decimal(fees / 2),
            credit_bth_per_purchase=decimal(credit),
            credit_fraction_of_gross_fees=decimal(
                credit * paid / fees if credit is not None and fees else None
            ),
            award_margin_bth_per_offered_day=decimal(
                (award_share * fees - credit * paid) / 2 if credit is not None else None
            ),
        )
        for group, bills in zip(("small", "large"), pair, strict=True):
            row[group + "_purchases_per_day"] = decimal(bills.paid)
            row[group + "_two_purchase_share"] = decimal(bills.pairs.total())
            row[group + "_fee_bps_per_day"] = decimal(bills.fee_bps)
        for label, score in zip(("first", "linked"), scores, strict=True):
            row[label + "_balanced_accuracy"] = (
                decimal(score) if year == YEARS[-1] else ""
            )
        ranges = (None,) * 4
        if year == YEARS[-1] and respondents is not None:
            ranges = omission_ranges(years, respondents)
        for name, value in zip(
            (
                "min_fee_gap_bps",
                "max_fee_gap_bps",
                "min_linked_accuracy",
                "max_linked_accuracy",
            ),
            ranges,
            strict=True,
        ):
            row["omit_one_" + name] = decimal(value)
        yield row


def study(folder, wallet_cases=None):
    evidence = json.loads(EVIDENCE.read_bytes())
    birth, last, old = inventory(evidence)
    heights, factors = opening_terms(evidence)
    market = birth, funding_windows("early_10", birth, last, old), heights, factors
    panels = [annual_baskets(folder, year) for year in YEARS]
    lower = tariffs()["linux_low_0"][0]
    cashflow = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    award_share = cashflow["awards_pico"] / cashflow["fees_pico"]
    faces = set() if wallet_cases else None
    training = [
        annual(p, "reported_common", market, lower, None, False, faces)
        for p in panels[:-1]
    ]
    flat = training_price(training)
    schedules = {
        "installed": (tariffs()["installed"][0], None),
        "lower": (lower, None),
        "cap_half_bth": (lower, BTH // 2),
        "cap_quarter_bth": (lower, BTH // 4),
        "trained_flat": ((flat, flat), 0),
    }
    # These two existing fee levels fall between the round-number ceilings.
    # Landing exactly on a level can combine payments that a nearby cap separates.
    native, payment = factors
    for amount in (60, 100):
        face = amount * BTH
        schedules[f"cap_native_{amount}"] = (
            lower,
            quantize(capital(face, native) - capital(face, payment)),
        )
    rows, cases = [], {}
    for population, (name, (floors, cap)), limit in product(
        POPULATIONS, schedules.items(), (False, True)
    ):
        years = []
        respondents = (
            [defaultdict(Bills), defaultdict(Bills)]
            if population == "reported_own"
            else None
        )
        for i, panel in enumerate(panels):
            if (
                population == "reported_common"
                and name == "lower"
                and not limit
                and i < len(training)
            ):
                years.append(training[i])
            else:
                years.append(
                    annual(
                        panel,
                        population,
                        market,
                        floors,
                        cap,
                        limit,
                        faces,
                        respondents if i == len(panels) - 1 else None,
                    )
                )
        rows.extend(
            rows_for(
                population, name, limit, flat, cap, years, respondents, award_share
            )
        )
        cases[population, name, limit] = years
    if wallet_cases:
        with wallet_cases.open("w") as stream:
            for face in sorted(faces):
                surcharge = quantize(capital(face, native) - capital(face, payment))
                stream.write(f"{face},{surcharge}\n")
    source_fee = evidence["publicFunding"]["small-return"]["sponsorFeePico"]
    active_surcharge = source_fee - tariffs()["installed"][1]
    small_surcharge = quantize(capital(5 * BTH, native) - capital(5 * BTH, payment))
    # The separate fifteen-parent payment spent a 5 BTH receipt and returned change.
    assert tariffs()["installed"][0][1] + small_surcharge == 525_769_803_776
    sponsor_fees = {}
    for name, (floors, cap) in schedules.items():
        if name == "trained_flat":
            sponsor_fees[name] = DeliveryCosts(flat / BTH, flat / BTH, flat / BTH)
            continue
        large_charge = active_surcharge if cap is None else min(active_surcharge, cap)
        five_charge = small_surcharge if cap is None else min(small_surcharge, cap)
        active_floor = tariffs()["installed" if name == "installed" else "linux_low_0"][
            1
        ]
        cold_floor = (
            floors[1] if name == "installed" else tariffs()["linux_low_100"][0][1]
        )
        sponsor_fees[name] = DeliveryCosts(
            (active_floor + large_charge) / BTH,
            (floors[1] + five_charge) / BTH,
            (cold_floor + five_charge) / BTH,
        )
    return rows, evaluate(cases, award_share, sponsor_fees)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    parser.add_argument(
        "--wallet-cases",
        type=Path,
        help="Temporary inputs for the Rust wallet fee regression",
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, rows in zip(
        (OUTPUT, REBATES), study(args.diaries, args.wallet_cases), strict=True
    ):
        data = render_csv(rows)
        if args.write:
            path.write_text(data)
        elif path.read_text() != data:
            raise SystemExit(f"{path.name} differs from the reported-balance replay")
