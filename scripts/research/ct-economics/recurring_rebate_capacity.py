"""Bound two-payout capacity under different patterns of purchases within a wallet."""

from collections import Counter
from itertools import accumulate
from math import fsum

from checkout_sizes import BTH

GRID = BTH // 200  # Five thousandths of a BTH per rounding interval.


def credits(cohort, refund):
    distribution = Counter()
    for fee, weight in cohort.payments.counts.items():
        distribution[refund(fee)] += weight
    declined = 1 - fsum(distribution.values())
    assert declined >= -1e-10
    distribution[0] += max(0, declined)
    total = fsum(distribution.values())
    return {value: p / total for value, p in distribution.items() if p > 0}


def rounded_sum(distribution, offers, up):
    steps = Counter()
    for amount, p in distribution.items():
        steps[(amount + GRID - 1 if up else amount) // GRID] += p
    current = [1.0]
    for _ in range(offers):
        joint = [0.0] * (len(current) + max(steps))
        for step, p in steps.items():
            for i, w in enumerate(current):
                joint[i + step] += p * w
        current = joint
    return current


def group_laws(one, two, share, offers, refund):
    both = [credits(c, refund) for c in (one, two)]
    repeat = Counter()
    for d, mass in zip(both, (1 - share, share), strict=True):
        for amount, p in d.items():
            repeat[offers * amount] += mass * p
    rounded = []
    for up in (False, True):
        a, b = (rounded_sum(d, offers, up) for d in both)
        merged = [0.0] * max(len(a), len(b))
        for law, mass in ((a, 1 - share), (b, share)):
            for i, p in enumerate(law):
                merged[i] += mass * p
        assert abs(fsum(merged) - 1) < 1e-10
        rounded.append(merged)
    positive = 1 - fsum(
        m * d.get(0, 0) ** offers for m, d in zip((1 - share, share), both, strict=True)
    )
    return repeat, rounded, positive


def tail(a, b, at_least):
    bins = (at_least + GRID - 1) // GRID
    # Construct each tail directly from high bins so tiny probabilities survive.
    tails = list(reversed(list(accumulate(reversed(b))))) + [0.0]
    return fsum(p * tails[max(0, min(len(b), bins - i))] for i, p in enumerate(a))


def paired_capacity(laws, seed, fees, fits):
    (small, round_s, positive_s), (large, round_l, positive_l) = laws
    repeat_due = (1 - small.get(0, 0)) * (1 - large.get(0, 0))
    iid_due = positive_s * positive_l
    assert repeat_due > 0 and iid_due > 0
    # The observed tariffs allow every single maximum claim to be paid with change.
    # An overflow event therefore implies both households have a positive claim.
    assert max(small) + fees[1] < seed and max(large) + fees[1] < seed
    exact = fsum(
        ps * pl
        for small_amount, ps in small.items()
        for large_amount, pl in large.items()
        if small_amount and large_amount and not fits(small_amount, large_amount)
    )
    lower = tail(round_s[0], round_l[0], seed - fees[0])
    upper = tail(round_s[1], round_l[1], seed - fees[1])
    assert -1e-12 <= lower <= upper + 1e-12 and upper <= iid_due + 1e-12
    return dict(
        independent_both_due=round(iid_due, 9),
        independent_overflow_lower=round(lower / iid_due, 12),
        independent_overflow_upper=round(upper / iid_due, 12),
        repeated_both_due=round(repeat_due, 9),
        repeated_overflow=round(exact / repeat_due, 9),
    )
