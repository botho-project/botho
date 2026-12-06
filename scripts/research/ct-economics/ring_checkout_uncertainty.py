"""Pair first-purchase comparisons by respondent, keeping training fixed."""

import random
from statistics import quantiles

from checkout_sizes import BALANCES, UNIT, fmt
from liquid_wallets import baskets
from mixed_change_study import train_observer


def resample(days, people, cases, checkout):
    # Each scenario accumulates the covered count, fees and excess correct
    # guesses over the frozen majority guess in each checking-balance group.
    rows = {
        person: [*map(float, w), 0.0, 0.0] + [0.0] * (6 * len(cases))
        for person, w in sorted(people.items())
    }
    for j, (rule, mass, panel) in enumerate(cases):
        default, predict = train_observer(panel[:-1])
        base = 4 + 6 * j
        for day in days:
            g = day.group
            row = rows[day.person]
            weight = float(day.weight)
            if j == 0:
                row[2 + g] += weight
            for notes in baskets(BALANCES[g], 50):
                for state, p in mass.items():
                    paid = checkout(day.timed[0][1], notes, UNIT // 10, state, rule)
                    if paid:
                        w = weight * p / 2
                        row[base + g] += w
                        row[base + 2 + g] += w * paid.fee
                        row[base + 4 + g] += w * (
                            (predict(paid)[1] == g) - (default == g)
                        )

    def effects(sums):
        levels = []
        for j in range(len(cases)):
            base = 4 + 6 * j
            lo, hi, f0, f1, w0, w1 = sums[base : base + 6]
            levels.append(
                (
                    lo / sums[2],
                    hi / sums[3],
                    (f0 / sums[0] / BALANCES[0]) / (f1 / sums[1] / BALANCES[1]),
                    (w0 / sums[0] + w1 / sums[1]) / (lo / sums[0] + hi / sums[1]),
                )
            )
        return [tuple(a - b for a, b in zip(levels[i + 1], levels[i])) for i in (0, 2)]

    values = list(rows.values())
    point = effects(list(map(sum, zip(*values))))
    rng = random.Random(20261207)
    draws = [
        effects(list(map(sum, zip(*rng.choices(values, k=len(values))))))
        for _ in range(999)
    ]
    intervals = []
    for j in range(2):
        case = {}
        for i, name in enumerate(
            (
                "lower_coverage",
                "higher_coverage",
                "burden_ratio",
                "classifier_advantage",
            )
        ):
            q = quantiles([d[j][i] for d in draws], n=40, method="inclusive")
            case[name] = dict(point=fmt(point[j][i]), p025=fmt(q[0]), p975=fmt(q[-1]))
        intervals.append(case)
    return dict(
        respondents=len(rows),
        replicates=len(draws),
        age180_minus_age12=intervals[0],
        average_factors_minus_curve_of_average=intervals[1],
    )
