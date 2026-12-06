"""Best balance-group guessing accuracy over all fee-burden-compatible assignments."""

from fractions import Fraction as F
from checkout_sizes import BALANCES, D, fmt


def minimum_guess(endpoints, weights):
    """Endpoints give each group's totals at 0% and 100% large-receipt assignment."""
    gaps = []
    rates = []
    for totals in endpoints:
        burdens = [F(t.fees) / F(w * b) for t, w, b in zip(totals, weights, BALANCES)]
        gaps.append(burdens[0] - burdens[1])
        rates.append(
            [
                {k: F(v) / F(w) for k, v in t.visible.items()}
                for t, w in zip(totals, weights)
            ]
        )
    a, b = gaps
    if min(a, b) > 0:
        return None
    lo, hi = F(0), F(1)
    if a > 0:
        lo = a / (a - b)
    elif b > 0:
        hi = a / (a - b)

    categories = set().union(*(group for pair in rates for group in pair))
    # Each observed category contributes the greater of two affine group
    # frequencies. The baseline also has one possible majority switch.
    contrasts = []
    for k in categories:
        contrasts.append(tuple(pair[0].get(k, 0) - pair[1].get(k, 0) for pair in rates))
    contrasts.append(
        tuple(sum(pair[0].values()) - sum(pair[1].values()) for pair in rates)
    )
    candidates = {lo, hi}
    for start, end in contrasts:
        if start != end:
            switch = start / (start - end)
            if lo < switch < hi:
                candidates.add(switch)
    points = []
    for x in sorted(candidates):
        freq = [
            {
                k: (1 - x) * rates[0][g].get(k, 0) + x * rates[1][g].get(k, 0)
                for k in categories
            }
            for g in range(2)
        ]
        group = [sum(f.values()) for f in freq]
        total = sum(group)
        prior = max(group) / total
        after = sum(max(freq[0][k], freq[1][k]) for k in categories) / total
        points.append((x, prior, after, after - prior))

    # On each interval a ratio of affine functions with positive denominator
    # attains its extrema at an endpoint. Equal optima use the first assignment.
    def render(row):
        return {
            k: fmt(D(v.numerator) / D(v.denominator))
            for k, v in zip(
                ("alignment_pct", "prior_guess", "visible_guess", "advantage"),
                (100 * row[0], *row[1:]),
            )
        }

    return {
        "minimum_accuracy": render(min(points, key=lambda v: v[2])),
        "minimum_advantage": render(min(points, key=lambda v: v[3])),
    }
