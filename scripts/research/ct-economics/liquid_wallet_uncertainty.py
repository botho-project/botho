"""Paired, respondent-level uncertainty for the 2025 ring comparison."""

import random
from statistics import quantiles

from checkout_sizes import BALANCES, UNIT, fmt
from mixed_change import SUPPLY, trajectory
from mixed_change_study import train_observer


def resample(days, people, wallets, panels):
    # Both ring policies apply to the same households. Preserve people with
    # no purchases and days spanning the two checking-balance groups.
    rows = {
        person: list(map(float, weights)) + [0.0] * 12
        for person, weights in people.items()
    }
    for k, panel in enumerate(panels):
        default, predict = train_observer(panel[:-1])
        for day in days:
            g = day.group
            row = rows[day.person]
            for older, newer in wallets[g]:
                ledger = trajectory(
                    day.timed,
                    older,
                    newer,
                    UNIT // 10,
                    "hidden",
                    "bands_8",
                    SUPPLY["dense"],
                    newer_ring_reward=bool(k),
                )
                for paid in filter(None, ledger):
                    w = float(day.weight) / 2
                    start = 2 + 6 * k
                    row[start + g] += w * paid.signal.fee
                    row[start + 2 + g] += w
                    row[start + 4 + g] += w * (
                        (predict(paid.signal)[1] == g) - (default == g)
                    )

    def paired(sums):
        def metrics(offset):
            fees = sums[offset : offset + 2]
            counts = sums[offset + 2 : offset + 4]
            wins = sums[offset + 4 : offset + 6]
            burden = [fees[g] / (sums[g] * BALANCES[g]) for g in (0, 1)]
            covered = sum(counts[g] / sums[g] for g in (0, 1))
            gain = sum(wins[g] / sums[g] for g in (0, 1)) / covered
            return burden[0] / burden[1], gain

        a, b = metrics(2), metrics(8)
        return b[0] - a[0], b[1] - a[1]

    columns = list(rows.values())
    point = paired(list(map(sum, zip(*columns))))
    rng = random.Random(20261206)
    draws = [
        paired(list(map(sum, zip(*rng.choices(columns, k=len(columns))))))
        for _ in range(999)
    ]
    report = {}
    for i, name in enumerate(
        ("burden_ratio_difference", "classifier_advantage_difference")
    ):
        qs = quantiles([d[i] for d in draws], n=40, method="inclusive")
        report[name] = dict(point=fmt(point[i]), p025=fmt(qs[0]), p975=fmt(qs[-1]))
    return dict(respondents=len(columns), replicates=len(draws), **report)
