"""Replay the first two merchant invoices of each day using one principal and its actual change."""

import argparse
from bisect import bisect_left, bisect_right
from collections import Counter
from functools import cache
from itertools import product
import json
from math import comb, fsum
from pathlib import Path

from change_reuse import price
from checkout_sizes import BTH, DATA, UNIT, YEARS
from fee_return_budget import render_csv
from invoice_access import capital, quantize
from matched_return_use import EVIDENCE, windows
from mixed_change import wealth_factor
from return_invoice_privacy import held_out
from ring_checkout import diary_samples

OUTCOMES = DATA / "ct-second-checkout.csv"
PRIVACY = DATA / "ct-second-checkout-privacy.csv"
CADENCES = (3, 5, 10, 20, 40)
# Approval::new permits the eight inclusion heights following the displayed parent.
REVIEW_SLOTS = 8
# Number of future two-output payments of this closed origin at each height after checkout.
TRAFFIC = {
    "quiet": (),
    "early_10": tuple(range(1, 11)),
    "spaced_10": tuple(range(10, 101, 10)),
    "early_20": tuple(h for h in range(1, 11) for _ in range(2)),
}
PRINCIPALS = (100 * BTH, 200 * BTH)


def inventory(evidence):
    sale_heights = [s["confirmedHeight"] for s in evidence["purchases"]]
    birth = max(sale_heights)
    assert birth == evidence["snapshot"]["height"]
    payments = sorted(
        [h for h, count in evidence["paymentOutputCounts"] for _ in range(count)]
        + [h for h in sale_heights for _ in range(2)]
    )
    return birth, evidence["lastRewardHeight"], payments


@cache
def payment_only(total, payments):
    """Uniform sample of 19 decoys without replacement, with the real change excluded."""
    if payments < 20:
        return 0.0
    if total == payments:
        return 1.0
    return comb(payments - 1, 19) / comb(total - 1, 19)


def ring_mix(birth, last_reward, payments, age):
    """Probabilities of a single funded window containing payments only or at least one reward."""
    if age < 10:
        return 0.0, 0.0
    payment_windows = []
    feasible = 0
    for low, high in windows(birth + age, birth):
        count = bisect_right(payments, high) - bisect_left(payments, low)
        rewards = max(0, min(high, last_reward) - max(low, 1) + 1)
        if count + rewards >= 20:
            feasible += 1
            payment_windows.append(payment_only(count + rewards, count))
    draws = 2 * (age // 20) + 1
    without_reward = fsum(payment_windows) / draws
    return without_reward, max(0.0, feasible / draws - without_reward)


INSTALLED_FLOORS = (UNIT, 2 * UNIT)


@cache
def tariffs():
    # Settlement verification of older change inputs was priced at two endpoints:
    # zero cache misses and all misses. The sponsoring input was in its active epoch.
    rows = json.loads((DATA / "ct-closed-issuance-incidence.json").read_bytes())[
        "scenarios"
    ]
    options = {"installed": (INSTALLED_FLOORS, 2 * UNIT)}
    for row in rows:
        if (
            row["schedule"] == "ledger_linux_low"
            and row["unit_pico"] == BTH // 400
            and row["miss_percent"] in (0, 100)
        ):
            p = row["floors_pico"]
            case = (p["single_exact"], p["older_change"]), p["single_change"]
            assert options.setdefault(f"linux_low_{row['miss_percent']}", case) == case
    assert len(options) == 3
    return options


def accepted(
    note,
    invoice,
    factor,
    output_factor,
    limit,
    floors=INSTALLED_FLOORS,
    *,
    surcharge_cap=None,
):
    quoted = price(
        note,
        invoice,
        floors[0],
        factor,
        output_factor,
        change_floor=floors[1],
        surcharge_cap=surcharge_cap,
    )
    if quoted and (not limit or 10 * quoted[0] <= invoice):
        return quoted
    return None


def ratio(total, denominator):
    return f"{total / denominator:.9f}" if denominator else ""


def review_fits(seconds_per_block, review_seconds):
    return review_seconds // seconds_per_block < REVIEW_SLOTS


def credit_budget(fees, delivery):
    # On two equally weighted wallets with a 2:1 balance ratio, equal credit C
    # reaches parity when (small - C)/100 <= (large - C)/200.
    small, large = fees
    credit = max(0.0, 2 * small - large)
    if credit > min(fees):
        return "", "", ""
    total = small + large
    extra = delivery if credit else 0
    return (
        f"{credit / BTH:.9f}",
        ratio(2 * credit, total),
        ratio(2 * credit + extra, total),
    )


def outcomes(days, gaps, factors, limit, reserve, delivery, floors=INSTALLED_FLOORS):
    native, payment = factors
    first_notes = [v // 2 for v in PRINCIPALS] if reserve else PRINCIPALS
    total_weight = covered_first = rings = paid_together = 0.0
    signals = [Counter(), Counter()]
    first_fees = [set(), set()]
    # Fees for both purchases, averaged only over invoices that both wallets complete.
    common_fees = [0.0, 0.0]
    first_count = 0
    for day in days:
        (t0, first), (t1, second) = day.timed[:2]
        weight = float(day.weight)
        total_weight += weight
        initial = [
            accepted(v, first, native, payment, limit, floors) for v in first_notes
        ]
        if not all(q and q[1] for q in initial):
            continue
        first_count += 1
        covered_first += weight
        mix = gaps[t1 - t0]
        rings += weight * sum(mix)
        for probability, factor in zip(mix, (payment, native), strict=True):
            if not probability:
                continue
            mass = weight * probability
            available = first_notes if reserve else [change for _, change in initial]
            quotes = [
                accepted(value, second, factor, payment, limit, floors)
                for value in available
            ]
            for i, quote in enumerate(quotes):
                if quote:
                    signals[i][quote[0]] += mass
                    first_fees[i].add(initial[i][0])
            if all(quotes):
                paid_together += mass
                for i, (before, after) in enumerate(zip(initial, quotes, strict=True)):
                    common_fees[i] += mass * (before[0] + after[0])
    assert all(len(s) <= 1 for s in first_fees)
    paid = [sum(s.values()) for s in signals]
    metrics = dict(
        purchase_days=len(days),
        first_fee_small_pico=next(iter(first_fees[0]), ""),
        first_fee_large_pico=next(iter(first_fees[1]), ""),
        both_first_with_change=first_count,
        first_share=ratio(covered_first, total_weight),
        second_ring_given_first=ratio(rings, covered_first),
        small_second_given_first=ratio(paid[0], covered_first),
        large_second_given_first=ratio(paid[1], covered_first),
        common_two_purchase_share=ratio(paid_together, total_weight),
        small_common_fee_bps=ratio(
            10000 * common_fees[0], paid_together * PRINCIPALS[0]
        ),
        large_common_fee_bps=ratio(
            10000 * common_fees[1], paid_together * PRINCIPALS[1]
        ),
    )
    credit, free_share, delivered_share = (
        credit_budget([fees / paid_together for fees in common_fees], delivery)
        if paid_together
        else ("", "", "")
    )
    metrics.update(
        equal_credit_per_wallet_bth=credit,
        credit_fraction_common_fees=free_share,
        credit_plus_delivery_fraction=delivered_share,
    )
    distributions = [
        {k: v / total for k, v in s.items()}
        for s, total in zip(signals, paid, strict=True)
    ]
    return metrics, distributions


def wallet_cases(evidence, samples):
    native = max(1500, wealth_factor(int(evidence["grossIssuancePico"])))
    payment = 1000 + (native - 1000) * 950_000 // 1_000_000
    faces = set(PRINCIPALS) | {v // 2 for v in PRINCIPALS}
    values = set(faces) | {s["changePico"] for s in evidence["purchases"]}
    for days, _ in samples:
        for day in days:
            if len(day.timed) >= 2:
                for value, (floors, _) in product(faces, tariffs().values()):
                    q = accepted(value, day.timed[0][1], native, payment, False, floors)
                    if q and q[1]:
                        values.add(q[1])
    return "".join(
        f"{v},{quantize(capital(v, native) - capital(v, payment))}\n"
        for v in sorted(values)
    )


def study(evidence, samples):
    birth, last_reward, history = inventory(evidence)
    native = max(1500, wealth_factor(int(evidence["grossIssuancePico"])))
    payment = 1000 + (native - 1000) * 950_000 // 1_000_000
    # The principal on this history always has a ring containing an old reward.
    for group, value in zip(("small", "large"), PRINCIPALS, strict=True):
        surcharge = next(
            r["surcharges"][0]
            for r in evidence["prices"]
            if r["group"] == group and r["age"] == 200
        )
        assert (
            accepted(value, 25 * BTH, native, payment, False)[0] == 2 * UNIT + surcharge
        )
    delivery = sum(
        evidence["publicFunding"][group + "-return"]["sponsorFeePico"]
        for group in ("small", "large")
    )
    cohorts = [[d for d in days if len(d.timed) >= 2] for days, _ in samples]
    minutes = {d.timed[1][0] - d.timed[0][0] for days in cohorts for d in days}
    rows, privacy = [], []
    # Two already-owned equal receipts at the two observed principal heights are a
    # separate counterfactual. With equal value the wallet spends the older one first.
    reserve_height = max(g["principal"]["height"] for g in evidence["wallets"].values())
    for traffic, reserve in [*((name, False) for name in TRAFFIC), ("quiet", True)]:
        supply = sorted(
            history + [birth + h for h in TRAFFIC[traffic] for _ in range(2)]
        )
        by_age = {}
        for seconds, review in product(CADENCES, (0, 45)):
            gaps = {}
            for minute in minutes:
                age = minute * 60 // seconds - review // seconds - 1
                if age not in by_age:
                    if reserve and age < 0:
                        by_age[age] = (0.0, 0.0)
                    elif reserve:
                        by_age[age] = ring_mix(
                            reserve_height,
                            last_reward,
                            supply,
                            birth + age - reserve_height,
                        )
                    else:
                        by_age[age] = ring_mix(birth, last_reward, supply, age)
                gaps[minute] = by_age[age]
            prices = (
                tariffs()
                if seconds in (5, 10) and review == 45
                else {"installed": tariffs()["installed"]}
            )
            for panel, limit, tariff in product((0, 1), (False, True), prices):
                floors, sponsor_floor = prices[tariff]
                key = dict(
                    tariff=tariff,
                    traffic=traffic,
                    holding="equal_halves" if reserve else "one_principal",
                    review_seconds=review,
                    seconds_per_block=seconds,
                    parents_during_review=review // seconds,
                    within_wallet_approval=int(review_fits(seconds, review)),
                    invoice_panel=("lower", "higher")[panel],
                    fee_limit="ten_percent" if limit else "none",
                )
                signals = []
                for year, days in zip(YEARS, cohorts, strict=True):
                    result, signal = outcomes(
                        [d for d in days if d.group == panel],
                        gaps,
                        (native, payment),
                        limit,
                        reserve,
                        delivery + 2 * (sponsor_floor - 2 * UNIT),
                        floors,
                    )
                    executable = (
                        result["common_two_purchase_share"]
                        if review_fits(seconds, review)
                        else ratio(0, 1)
                    )
                    rows.append(
                        dict(
                            **key,
                            year=year,
                            **result,
                            common_share_within_approval=executable,
                        )
                    )
                    signals.append(signal)
                score = held_out(signals[:2], signals[2])
                # The first charge is fixed per opening receipt on this stock.
                # If both checkouts are observable together the group can already
                # be read from the first charge, even when the second fees coincide.
                first_signals = [
                    [
                        {row[k]: 1} if row[k] != "" else {}
                        for k in ("first_fee_small_pico", "first_fee_large_pico")
                    ]
                    for row in rows[-len(YEARS) :]
                ]
                linked = held_out(first_signals[:2], first_signals[2])

                privacy.append(
                    dict(
                        **key,
                        balanced_accuracy_2025=""
                        if score is None
                        else f"{float(score):.9f}",
                        linked_first_fee_accuracy_2025=""
                        if linked is None
                        else f"{float(linked):.9f}",
                        small_fee_levels=len(signals[2][0]),
                        large_fee_levels=len(signals[2][1]),
                    )
                )
    return rows, privacy


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    parser.add_argument(
        "--wallet-cases",
        type=Path,
        help="Write temporary comparison inputs for the Rust wallet check",
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    evidence = json.loads(EVIDENCE.read_bytes())
    samples = diary_samples(args.diaries)
    outputs = study(evidence, samples)
    if args.wallet_cases:
        args.wallet_cases.write_text(wallet_cases(evidence, samples))
    for path, rows in zip((OUTCOMES, PRIVACY), outputs, strict=True):
        body = render_csv(rows)
        if args.write:
            path.write_text(body)
        elif path.read_text() != body:
            raise SystemExit(f"{path.name} differs from the diary replay")
