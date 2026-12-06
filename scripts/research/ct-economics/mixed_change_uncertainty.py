"""Paired respondent resampling for the independent-ownership 2025 comparison."""

from collections import Counter
import random
from statistics import quantiles

from change_reuse import market
from checkout_sizes import BALANCES, fmt
from invoice_access import UNIT
from mixed_change import SUPPLY, trajectory

POLICIES = (
    ("single", "equal_tags"),
    ("hidden", "equal_tags"),
    ("hidden", "proportional"),
    ("maximum", "equal_tags"),
    ("wealth_curve", "equal_tags"),
    ("wealth_factors", "equal_tags"),
    ("hidden", "bands_8"),
    ("hidden", "bands_16"),
)
CONTRASTS = ((1, 0), (2, 1), (1, 3), (4, 5), (6, 0), (6, 1), (7, 6))


def resample(days, people):
    # Preserve both days and group membership if a respondent crosses the
    # checking-balance band overnight. The same draws apply to every policy.
    index = {person: i for i, person in enumerate(sorted(people))}
    matrix = []
    for person in sorted(people):
        matrix.append(
            [float(w) for w in people[person]]
            + [0.0, 0.0]
            + [0.0] * (4 * len(POLICIES))
        )
    older, newer, _, _ = market()
    for day in days:
        row = matrix[index[day.person]]
        g = day.group
        row[2 + g] += float(day.weight) * len(day.timed)
        for j, (rule, tags) in enumerate(POLICIES):
            for value in older:
                payments = trajectory(
                    day.timed, value, newer, UNIT // 10, rule, tags, SUPPLY["dense"]
                )
                weight = float(day.weight) / 2
                row[4 + 4 * j + g] += weight * sum(p is not None for p in payments)
                row[6 + 4 * j + g] += weight * sum(p.signal.fee for p in payments if p)

    def effects(sums):
        levels = []
        for j in range(len(POLICIES)):
            lower, higher, low_fees, high_fees = sums[4 + 4 * j : 8 + 4 * j]
            levels.append(
                (
                    lower / sums[2],
                    higher / sums[3],
                    (low_fees / (BALANCES[0] * sums[0]))
                    / (high_fees / (BALANCES[1] * sums[1])),
                )
            )
        return [
            [a - b for a, b in zip(levels[left], levels[right])]
            for left, right in CONTRASTS
        ]

    original = effects(list(map(sum, zip(*matrix))))
    rng = random.Random(20251206)
    draws = []
    for _ in range(999):
        copies = Counter(rng.randrange(len(matrix)) for _ in matrix)
        sums = [
            sum(n * matrix[i][k] for i, n in copies.items())
            for k in range(len(matrix[0]))
        ]
        draws.append(effects(sums))
    result = []
    for j, (left, right) in enumerate(CONTRASTS):
        estimates = {}
        for k, name in enumerate(("lower_coverage", "higher_coverage", "burden_ratio")):
            bins = quantiles([draw[j][k] for draw in draws], n=40, method="inclusive")
            estimates[name] = dict(
                point=fmt(original[j][k]), p025=fmt(bins[0]), p975=fmt(bins[-1])
            )
        result.append(dict(left=POLICIES[left], right=POLICIES[right], **estimates))
    return dict(
        year=2025, respondents=len(matrix), replicates=len(draws), contrasts=result
    )
