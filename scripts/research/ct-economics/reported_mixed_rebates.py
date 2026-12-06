"""Find rebate ceilings and wallet population shares compatible with the measured award budget."""

import csv

from checkout_rebate_caps import MILLIBTH, terms, train
from checkout_sizes import BTH, YEARS
from fee_return_budget import restrict_interval
from reported_balances import REBATES


def blend_bounds(control, alternative, award_share, delivery_bth):
    def costs(pair):
        small, large = pair
        return (
            large.net - small.net,
            (award_share * (small.fees + large.fees) - small.awards - large.awards) / 2,
        )

    (baseline_gap, baseline_margin), (mixed_gap, mixed_margin) = map(
        costs, (control, alternative)
    )
    funded = restrict_interval((0.0, 1.0), baseline_margin, mixed_margin)
    parity = restrict_interval((0.0, 1.0), baseline_gap, mixed_gap)
    both = restrict_interval(funded, baseline_gap, mixed_gap)
    # One existing mature 5 BTH receipt finances the capped rebates and
    # transfer after fourteen offers, regardless of how many were accepted.
    delivery = restrict_interval(
        (0.0, 1.0),
        baseline_margin - delivery_bth / 14,
        mixed_margin - delivery_bth / 14,
    )
    delivered = restrict_interval(delivery, baseline_gap, mixed_gap)
    usable = restrict_interval(
        delivery,
        baseline_gap - 0.01 * (control[0].gross - control[0].net),
        mixed_gap - 0.01 * (alternative[0].gross - alternative[0].net),
    )

    def fmt(n):
        return f"{float(n):.9f}"

    return dict(
        one_origin_small_coverage=fmt(control[0].signals.total()),
        one_origin_large_coverage=fmt(control[1].signals.total()),
        one_origin_small_minus_large_net_bps=fmt(-baseline_gap),
        two_origin_small_minus_large_net_bps=fmt(-mixed_gap),
        one_origin_budget_bth_per_offer=fmt(baseline_margin),
        two_origin_budget_bth_per_offer=fmt(mixed_margin),
        min_two_origin_share_parity=fmt(parity[0]) if parity[0] <= parity[1] else "",
        max_two_origin_share_parity=fmt(parity[1]) if parity[0] <= parity[1] else "",
        quoted_delivery_bth=fmt(delivery_bth),
        min_share_with_delivery=fmt(delivered[0])
        if delivered[0] <= delivered[1]
        else "",
        max_share_with_delivery=fmt(delivered[1])
        if delivered[0] <= delivered[1]
        else "",
        min_share_with_delivery_and_99pct_use=fmt(usable[0])
        if usable[0] <= usable[1]
        else "",
        max_share_with_delivery_and_99pct_use=fmt(usable[1])
        if usable[0] <= usable[1]
        else "",
        min_two_origin_share_funded=fmt(funded[0]) if funded[0] <= funded[1] else "",
        max_two_origin_share_funded=fmt(funded[1]) if funded[0] <= funded[1] else "",
        min_two_origin_share_both=fmt(both[0]) if both[0] <= both[1] else "",
        max_two_origin_share_both=fmt(both[1]) if both[0] <= both[1] else "",
    )


def continuous_bounds(pair, award_share):
    """First ceiling reaching net parity, and last ceiling affordable before delivery, in BTH."""
    # Refunds are min(fee, ceiling). Between successive observed fees every
    # net-rate gap and funding margin is linear. The net gap need not be monotone.
    points = sorted({0} | set(pair[0].payments.counts) | set(pair[1].payments.counts))
    first_parity = last_funded = None
    previous = None
    for ceiling in points:
        result = terms(pair, ceiling, award_share)
        gap = result["net_small_bps"] - result["net_large_bps"]
        budget = result["available_for_delivery_bth_per_day"]
        if first_parity is None and gap <= 0:
            first_parity = ceiling
            if previous is not None:
                low, old_gap, _ = previous
                first_parity = low + (ceiling - low) * old_gap / (old_gap - gap)
        if last_funded is None and budget < 0:
            low, _, old_budget = previous
            last_funded = low + (ceiling - low) * old_budget / (old_budget - budget)
        previous = ceiling, gap, budget
    # At a full refund both net rates are zero and rebates exceed the award share.
    assert first_parity is not None and last_funded is not None
    return first_parity / BTH, last_funded / BTH


def rebate_screen(histories, award_share):
    with REBATES.open() as stream:
        prior = {
            r["tariff"]: r["training_intervals_millibth"]
            for r in csv.DictReader(stream)
            if r["population"] == "reported_common"
            and r["invoice_fee_limit"] == "ten_percent"
        }
    for (tariff, rule), scenarios in histories.items():
        training = {key: pair for key, pair in scenarios.items() if key[0] < YEARS[-1]}
        old_intervals = [tuple(map(int, s.split("-"))) for s in prior[tariff].split()]
        old_min = min(lo for lo, _ in old_intervals)

        # Paying min(fee, cap) is monotone in the cap. A budget deficit here
        # also excludes every larger cap in the earlier training intervals.
        def margin(key):
            return terms(training[key], old_min * MILLIBTH, award_share)[
                "available_for_delivery_bth_per_day"
            ]

        worst = min(training, key=margin)
        bounds = {
            key: continuous_bounds(pair, award_share) for key, pair in training.items()
        }
        need = max(bounds, key=lambda key: bounds[key][0])
        afford = min(bounds, key=lambda key: bounds[key][1])
        new_intervals = train(training.values(), award_share)
        overlaps = [
            (max(a, c), min(b, d))
            for a, b in old_intervals
            for c, d in new_intervals
            if max(a, c) <= min(b, d)
        ]

        def intervals(runs):
            return " ".join(f"{lo}-{hi}" for lo, hi in runs)

        yield dict(
            tariff=tariff,
            rule=rule,
            previous_training_intervals_millibth=prior[tariff],
            current_training_intervals_millibth=intervals(new_intervals),
            combined_training_intervals_millibth=intervals(overlaps),
            current_training_cases=len(training),
            minimum_for_parity_bth=f"{bounds[need][0]:.9f}",
            parity_year=need[0],
            parity_population=need[1],
            parity_liquid_percent=need[2],
            maximum_for_budget_bth=f"{bounds[afford][1]:.9f}",
            budget_year=afford[0],
            budget_population=afford[1],
            budget_liquid_percent=afford[2],
            previous_min_cap_millibth=old_min,
            worst_budget_at_previous_min_bth_per_offer=f"{margin(worst):.9f}",
            worst_year=worst[0],
            worst_population=worst[1],
            worst_liquid_percent=worst[2],
        )
