"""Ring availability and reward inclusion at receipt births in measured block traffic."""

import csv
import math
from collections import Counter
from functools import cache
from itertools import accumulate, product
from pathlib import Path

from checkout_sizes import DATA

TRAFFIC = DATA / "ct-native-traffic.csv"
AGES = (12, 36, 180, 720)
LAG = 240
SHARES = (10, 50, 90)
STATES = tuple(product(("missing", "plain"), ("missing", "plain", "reward")))


def counts(path=TRAFFIC):
    with Path(path).open() as stream:
        rows = list(csv.DictReader(stream))
    assert [int(r["height"]) for r in rows] == list(range(7773))
    values = [int(r["native_transactions"]) for r in rows]
    assert min(values) == 0 and sum(values) == 22411
    return values


def width(age):
    return 2 * (age // 20)


@cache
def window(others, rewards, percent, outputs=2):
    """P(missing), P(19 ordinary decoys), P(at least one reward decoy).

    Under the two-output model the sibling supplies one ordinary decoy.
    Each matching transfer adds its one or two outputs to the same origin.
    """
    assert others >= 0 and rewards >= 0 and 0 <= percent <= 100 and outputs in (1, 2)
    if percent == 0 or percent == 100:
        weights = [(others if percent else 0, 1.0)]
    else:
        # Compute binomial masses relative to their mode; endpoint powers
        # underflow for long windows. Normalize at the end.
        p = percent / 100
        mode = int((others + 1) * p)
        masses = [0.0] * (others + 1)
        masses[mode] = 1.0
        for k in range(mode, 0, -1):
            masses[k - 1] = masses[k] * k * (1 - p) / ((others - k + 1) * p)
        for k in range(mode, others):
            masses[k + 1] = masses[k] * (others - k) * p / ((k + 1) * (1 - p))
        weights = enumerate(masses)

    missing, plain, reward = [], [], []
    for k, mass in weights:
        ordinary = outputs * (k + 1) - 1
        total = rewards + ordinary
        if total < 19:
            missing.append(mass)
            continue
        all_plain = (
            0.0
            if ordinary < 19
            else (math.comb(ordinary, 19) / math.comb(total, 19) if rewards else 1.0)
        )
        plain.append(mass * all_plain)
        reward.append(mass * (1 - all_plain))
    out = tuple(map(math.fsum, (missing, plain, reward)))
    return tuple(v / sum(out) for v in out)


def per_birth(prefix, age, percent, active, outputs=2):
    # For every possible window start compute the categorical distribution.
    # Windows with no transfers have no possible real receipt. They cannot
    # contribute to an average for any birth with a positive transfer count.
    w = width(age)
    assert age >= 10 and age - w >= 10
    windows = []
    for start in range(len(prefix) - 1 - w):
        n = prefix[start + w + 1] - prefix[start]
        windows.append(
            window(n - 1, (w + 1 if active else 0), percent, outputs)
            if n
            else (0.0,) * 3
        )
    sums = [list(accumulate(series, initial=0.0)) for series in zip(*windows)]
    return {
        birth: tuple(
            max(0.0, (series[birth + 1] - series[birth - w]) / (w + 1))
            for series in sums
        )
        for birth in range(w, len(windows))
        if prefix[birth + 1] > prefix[birth]
    }


def eligible_births(values, lag=LAG):
    # Both receipt birth windows and every potential spend height must fit in
    # the same trace for all ages. Block zero precedes the modeled rewards.
    return range(1 + lag + width(max(AGES) + lag), len(values) - max(AGES))


def joint(values, age, older_percent, *, lag=LAG, outputs=2):
    prefix = list(accumulate(values, initial=0))
    assert width(age) + width(age + lag) < lag
    older = per_birth(prefix, age + lag, older_percent, False, outputs)
    newer = per_birth(prefix, age, 100 - older_percent, True, outputs)
    outcomes = Counter()
    pairs = 0
    for b in eligible_births(values, lag):
        n = values[b] * values[b - lag]
        if not n:
            continue
        pairs += n
        for i, old in enumerate(("missing", "plain")):
            for j, new in enumerate(("missing", "plain", "reward")):
                outcomes[old, new] += n * older[b - lag][i] * newer[b][j]
    assert pairs and abs(sum(outcomes.values()) / pairs - 1) < 1e-9
    return {state: outcomes[state] / pairs for state in STATES}


def supplier_receipts(path=DATA / "ct-supplier-ring-layout.csv"):
    """Enumerate each legal age window from the two archived supplier payments."""
    from fractions import Fraction

    with path.open() as stream:
        records = list(csv.DictReader(stream))
    birth = [int(r["height"]) for r in records]
    # An inclusive window is formed before removing the actual spend. A spent
    # output remains eligible as a decoy for someone else's later payment.
    report = {}
    for real in (r for r in records if r["receipt"]):
        heights = [17991, 18111]
        if real["receipt"] == "earlier_receipt":
            heights.append(18113)
        for tip in heights:
            b = int(real["height"])
            age = tip - b
            w = width(age)
            assert b - w >= min(birth) and b + w <= max(birth) and age - w >= 10
            mass = Counter()
            for offset in range(w + 1):
                lo = b + offset - w
                hi = b + offset
                pool = Counter(
                    r["kind"]
                    for r in records
                    if r != real
                    and r["epoch"] == real["epoch"]
                    and lo <= int(r["height"]) <= hi
                )
                total = sum(pool.values())
                if total < 19:
                    mass["missing"] += Fraction(1, w + 1)
                else:
                    for k in range(20):
                        ways = math.comb(pool["reward"], k) * math.comb(
                            pool["payment"], 19 - k
                        )
                        if ways:
                            mass[str(k)] += Fraction(
                                ways, (w + 1) * math.comb(total, 19)
                            )
            assert sum(mass.values()) == 1
            report.setdefault(real["receipt"], []).append(
                dict(
                    height=tip,
                    age=age,
                    probabilities={k: str(v) for k, v in sorted(mass.items())},
                )
            )
    actual = {}
    for field in ("automatic_ring", "explicit_ring"):
        members = [r for r in records if r[field] == "1"]
        assert len(members) == 20
        actual[field] = sum(r["kind"] == "reward" for r in members)
    return dict(reward_counts=actual, draws=report)


def availability_steps(values):
    """Younger receipt availability at each width change up to 19 public rewards."""
    prefix = list(accumulate(values, initial=0))
    pairs = {
        b: values[b] * values[b - LAG]
        for b in eligible_births(values)
        if values[b] and values[b - LAG]
    }
    total = sum(pairs.values())
    steps = []
    for age in [10, *range(20, 181, 20)]:
        for share in SHARES:
            newer = per_birth(prefix, age, 100 - share, True)
            mass = [
                math.fsum(n * newer[b][k] for b, n in pairs.items()) / total
                for k in range(3)
            ]
            steps.append(
                dict(
                    newer_age=age,
                    older_percent=share,
                    funded=f"{mass[1] + mass[2]:.9f}",
                    reward_given_funded=f"{mass[2] / (mass[1] + mass[2]):.9f}",
                )
            )
    return steps
