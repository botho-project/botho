"""Charge each household for the checkouts it completes, including a second offer after a refusal."""

import argparse
import json
from collections import defaultdict
from functools import cache
from itertools import product
from pathlib import Path

from checkout_sizes import BTH, DATA, YEARS
from fee_return_budget import render_csv
from matched_return_use import EVIDENCE
from mixed_change import wealth_factor
from ring_checkout import diary_samples
from second_checkout import (
    PRINCIPALS,
    TRAFFIC,
    accepted,
    inventory,
    ratio,
    review_fits,
    ring_mix,
    tariffs,
)

OUTPUT = DATA / "ct-second-checkout-incidence.csv"


def per_purchase_credit(fees, paid):
    """Minimum common credit per completed purchase with nonnegative group-average net bills."""
    gap = 2 * fees[0] - fees[1]
    if gap <= 0:
        return 0.0
    advantage = 2 * paid[0] - paid[1]
    if advantage <= 0:
        return None
    credit = gap / advantage
    if any(credit * n > f + 1e-12 * max(1, f) for n, f in zip(paid, fees, strict=True)):
        return None
    return credit


def day_quotes(
    timed,
    principal,
    reserve,
    opening_height,
    reserve_height,
    birth,
    mix,
    factors,
    limit,
    floors,
    seconds_per_block=5,
    *,
    surcharge_cap=None,
):
    (t0, a), (t1, b) = timed[:2]
    native, payment = factors
    first_note = principal // 2 if reserve else principal
    initial = accepted(
        first_note, a, native, payment, limit, floors, surcharge_cap=surcharge_cap
    )
    # The first request is at a block boundary. The next block after review confirms it.
    second_parent = (
        birth + 60 * (t1 - t0) // seconds_per_block - 45 // seconds_per_block - 1
    )
    if initial:
        if second_parent < birth:
            return initial[0], []
        first_outputs = 2 if initial[1] else 1
        value, created = (
            (first_note, reserve_height) if reserve else (initial[1], birth)
        )
    else:
        first_outputs = 0
        value, created = first_note, opening_height
    second = []
    for prob, f in zip(
        mix(created, second_parent, first_outputs), (payment, native), strict=True
    ):
        quote = accepted(
            value, b, f, payment, limit, floors, surcharge_cap=surcharge_cap
        )
        if prob and quote:
            second.append((prob, quote[0]))
    return initial[0] if initial else None, second


def funding_windows(traffic, birth, last, old):
    # Replace the closing sale with this household's actual first checkout.
    # A refused invoice creates neither a merchant output nor change.
    assert old.count(birth) == 2
    other_receipts = [h for h in old if h != birth] + [
        birth + k for k in TRAFFIC[traffic] for _ in range(2)
    ]
    supply = [sorted(other_receipts + [birth] * n) for n in range(3)]

    @cache
    def mix(created, parent, first_outputs):
        return ring_mix(created, last, supply[first_outputs], parent - created)

    return mix


def opening_terms(evidence):
    origins = [
        evidence["wallets"][g]["principal"]["height"] for g in ("small", "large")
    ]
    native = max(1500, wealth_factor(int(evidence["grossIssuancePico"])))
    return origins, (native, 1000 + (native - 1000) * 950_000 // 1_000_000)


def study(evidence, samples):
    birth, last, old = inventory(evidence)
    origins, factors = opening_terms(evidence)
    rows = []
    for traffic, reserve in [*((k, False) for k in TRAFFIC), ("quiet", True)]:
        mix = funding_windows(traffic, birth, last, old)

        for tariff, (floors, _) in tariffs().items():
            for year, (days, _) in zip(YEARS, samples, strict=True):
                for panel, seconds in product((0, 1), (5, 10)):
                    cohort = [d for d in days if d.group == panel and len(d.timed) >= 2]
                    weight = sum(float(d.weight) for d in cohort)
                    for limit in (False, True):
                        fees = [0.0, 0.0]
                        paid = [0.0, 0.0]
                        recovered = [0.0, 0.0]
                        both = [0.0, 0.0]
                        by_person = defaultdict(lambda: [0.0, 0.0])
                        for d in cohort:
                            mass = float(d.weight) / weight
                            person = by_person[d.person]
                            person[0] += mass
                            for i, v in enumerate(PRINCIPALS):
                                first, second = day_quotes(
                                    d.timed,
                                    v,
                                    reserve,
                                    min(origins) if reserve else origins[i],
                                    max(origins),
                                    birth,
                                    mix,
                                    factors,
                                    limit,
                                    floors,
                                    seconds,
                                )
                                n2 = sum(p for p, _ in second)
                                fee = (first or 0) + sum(p * f for p, f in second)
                                paid[i] += mass * ((first is not None) + n2)
                                fees[i] += mass * fee
                                person[1] += (1 if i == 0 else -1) * (
                                    10000 * mass * fee / v
                                )
                                if first is None:
                                    recovered[i] += mass * n2
                                else:
                                    both[i] += mass * n2
                        credit = per_purchase_credit(fees, paid)
                        gap = sum(x[1] for x in by_person.values())
                        # Drop every eligible day of one person and renormalize.
                        leave_one_out = [
                            (gap - contribution) / (1 - mass)
                            for mass, contribution in by_person.values()
                        ]
                        result = dict(
                            traffic=traffic,
                            holding="equal_halves" if reserve else "one_principal",
                            tariff=tariff,
                            seconds_per_block=seconds,
                            within_wallet_approval=int(review_fits(seconds, 45)),
                            year=year,
                            invoice_panel=("lower", "higher")[panel],
                            limit="ten_percent" if limit else "none",
                            purchase_days=len(cohort),
                            respondents=len(by_person),
                            leave_one_out_min_fee_gap_bps=ratio(min(leave_one_out), 1),
                            leave_one_out_max_fee_gap_bps=ratio(max(leave_one_out), 1),
                        )
                        for i, label in enumerate(("small", "large")):
                            result.update(
                                {
                                    label + "_purchases_per_day": ratio(paid[i], 1),
                                    label + "_two_paid_share": ratio(both[i], 1),
                                    label + "_second_after_refusal_share": ratio(
                                        recovered[i], 1
                                    ),
                                    label + "_gross_fee_bps_per_day": ratio(
                                        10000 * fees[i], PRINCIPALS[i]
                                    ),
                                }
                            )
                        result.update(
                            minimum_credit_per_checkout_bth=""
                            if credit is None
                            else ratio(credit, BTH),
                            fraction_gross_fees_for_credit=""
                            if credit is None
                            else ratio(credit * sum(paid), sum(fees)),
                        )
                        rows.append(result)
        mix.cache_clear()
    return rows


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("diaries", type=Path)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    a = p.parse_args()
    body = render_csv(
        study(json.loads(EVIDENCE.read_bytes()), diary_samples(a.diaries))
    )
    if a.write:
        OUTPUT.write_text(body)
    elif OUTPUT.read_text() != body:
        raise SystemExit("The realized two-checkout incidence differs")
