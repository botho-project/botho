"""Charge each household for the checkouts it completes, including a second offer after a refusal."""

import argparse
import json
from collections import defaultdict
from functools import cache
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


def wallet_day(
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
):
    (t0, a), (t1, b) = timed[:2]
    native, payment = factors
    first_note = principal // 2 if reserve else principal
    initial = accepted(first_note, a, native, payment, limit, floors)
    # The first request is at a block boundary. Confirmation follows 45 s of review at 5 s per block.
    second_parent = birth + 12 * (t1 - t0) - 10
    if initial:
        first_paid, first_fee = 1.0, initial[0]
        if second_parent < birth:
            return first_paid, first_fee, 0.0, 0.0, 0.0
        first_outputs = 2 if initial[1] else 1
        value, created = (
            (first_note, reserve_height) if reserve else (initial[1], birth)
        )
    else:
        first_paid, first_fee = 0.0, 0
        first_outputs = 0
        value, created = first_note, opening_height
    second_paid = second_fee = 0.0
    for prob, f in zip(
        mix(created, second_parent, first_outputs), (payment, native), strict=True
    ):
        quote = accepted(value, b, f, payment, limit, floors)
        if prob and quote:
            second_paid += prob
            second_fee += prob * quote[0]
    return (
        first_paid,
        first_fee,
        second_paid,
        second_fee,
        second_paid if not initial else 0.0,
    )


def study(evidence, samples):
    birth, last, old = inventory(evidence)
    origins = [
        evidence["wallets"][g]["principal"]["height"] for g in ("small", "large")
    ]
    native = max(1500, wealth_factor(int(evidence["grossIssuancePico"])))
    factors = native, 1000 + (native - 1000) * 950_000 // 1_000_000
    rows = []
    for traffic, reserve in [*((k, False) for k in TRAFFIC), ("quiet", True)]:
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

        for tariff, (floors, _) in tariffs().items():
            for year, (days, _) in zip(YEARS, samples, strict=True):
                for panel in (0, 1):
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
                                n1, f1, n2, f2, back = wallet_day(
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
                                )
                                paid[i] += mass * (n1 + n2)
                                fees[i] += mass * (f1 + f2)
                                person[1] += (1 if i == 0 else -1) * (
                                    10000 * mass * (f1 + f2) / v
                                )
                                recovered[i] += mass * back
                                both[i] += mass * n1 * n2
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
