"""Resample whole respondents from the retained 2025 checkout diary sample."""

import math
import random
from collections import Counter


from checkout_sizes import BALANCES, UNIT, menus, principal, quote


def respondent_bootstrap(cases, days):
    # Column 0/1 is the day weight for each group. Four columns per policy
    # accumulate fee/balance at each of the two extreme basket assignments.
    policies = [
        (u, rule)
        for u in (UNIT, UNIT // 10)
        for rule in ("single", "hidden", "maximum")
    ]
    ids = sorted(days)
    index = {person: i for i, person in enumerate(ids)}
    matrix = []
    for p in ids:
        matrix.append([float(w) for w in days[p]] + [0.0] * (4 * len(policies)))
    for j, (u, rule) in enumerate(policies):
        choices = menus(u, rule)
        for p in cases:
            value = principal(p, "balance")
            group = p.group
            for basket, menu in enumerate(choices):
                offer = quote(menu, value, 10)
                if offer:
                    aligned = int(group == basket)
                    matrix[index[p.person]][2 + 4 * j + 2 * aligned + group] += float(
                        p.weight * offer.band.fee / BALANCES[group]
                    )

    return summarize_respondents(matrix, policies)


def summarize_respondents(matrix, policies):
    """Use the same respondent draws for the fresh and carried inventories."""

    def compare(sums, j):
        lower, higher = sums[:2]
        a, b, c, d = sums[2 + j * 4 : 6 + j * 4]
        return (a + c) * higher / ((b + d) * lower), min(
            a / lower - b / higher, c / lower - d / higher
        ) <= 0

    original = [math.fsum(col) for col in zip(*matrix)]
    rng = random.Random(20251206)
    ratios = [[] for _ in policies]
    possible = Counter()
    for _ in range(999):
        copies = Counter(rng.randrange(len(matrix)) for _ in matrix)
        sums = [
            sum(w * matrix[i][k] for i, w in copies.items())
            for k in range(len(original))
        ]
        for j in range(len(policies)):
            ratio, attainable = compare(sums, j)
            ratios[j].append(ratio)
            possible[j] += attainable

    def quantile(ordered, p):
        x = p * (len(ordered) - 1)
        lo = math.floor(x)
        return ordered[lo] + (x - lo) * (ordered[math.ceil(x)] - ordered[lo])

    result = []
    for j, (u, rule) in enumerate(policies):
        ordered = sorted(ratios[j])
        ratio, attained = compare(original, j)
        result.append(
            dict(
                unit_pico=u,
                rule=rule,
                burden_ratio=f"{ratio:.9f}",
                p025=f"{quantile(ordered, 0.025):.9f}",
                p975=f"{quantile(ordered, 0.975):.9f}",
                parity_in_sample=attained,
                replicates_with_parity=possible[j],
                replicates=len(ordered),
            )
        )
    return result
