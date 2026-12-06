"""Find the same-origin share needed for change using every start in the traffic trace."""

import argparse
from bisect import bisect_left, bisect_right
from collections import Counter
from functools import cache
from itertools import accumulate
import json
from math import comb, fsum

from fee_return_budget import render_csv
from matched_return_use import DATA, EVIDENCE, windows
from ring_composition import counts
from second_checkout import inventory

RESULT = DATA / "ct-second-checkout-traffic.csv"


def opportunities(birth, last_reward, payments, age, trace):
    """Histogram (future transfers, matches needed), over phases and wallet windows."""
    prefix = list(accumulate(trace + trace, initial=0))
    phases = len(trace)
    samples = Counter()
    for low, high in windows(birth + age, birth):
        historical = bisect_right(payments, high) - bisect_left(payments, low)
        historical += max(0, min(high, last_reward) - max(low, 1) + 1)
        required = max(0, (20 - historical + 1) // 2)
        length = max(0, high - birth)
        assert length <= phases
        if required == 0:
            samples[0, 0] += phases
        else:
            for start in range(phases):
                samples[prefix[start + length] - prefix[start], required] += 1
    return samples


@cache
def enough(transfers, required, share_bps):
    if required == 0:
        return 1.0
    if transfers < required or share_bps == 0:
        return 0.0
    if share_bps == 10_000:
        return 1.0
    p = share_bps / 10_000
    # At most nine matches are needed. Sum the shorter lower tail.
    below = fsum(
        comb(transfers, k) * p**k * (1 - p) ** (transfers - k) for k in range(required)
    )
    return max(0.0, 1 - below)


def chance(samples, share):
    return (
        fsum(n * enough(count, needed, share) for (count, needed), n in samples.items())
        / samples.total()
    )


def minimum_share(samples, target):
    if chance(samples, 10_000) < target:
        return None
    low, high = 0, 10_000
    while low < high:
        mid = (low + high) // 2
        if chance(samples, mid) >= target:
            high = mid
        else:
            low = mid + 1
    return low


def study():
    birth, last, payments = inventory(json.loads(EVIDENCE.read_bytes()))
    trace = counts()[3887:]
    assert len(trace) == 3886 and sum(trace) == 12420
    rows = []
    for age in (10, 60, 100, 200, 400, 720, 1440, 2040, 2880):
        samples = opportunities(birth, last, payments, age, trace)
        rows.append(
            dict(
                age_blocks=age,
                phases=len(trace),
                windows_per_phase=2 * (age // 20) + 1,
                **{
                    f"ring_at_{share}_bps": f"{chance(samples, share):.9f}"
                    for share in (0, 100, 1000, 5000, 10000)
                },
                minimum_share_bps_for_50pct=minimum_share(samples, 0.5),
                minimum_share_bps_for_90pct=minimum_share(samples, 0.9),
            )
        )
    return rows


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = p.parse_args()
    body = render_csv(study())
    if args.write:
        RESULT.write_text(body)
    elif RESULT.read_text() != body:
        raise SystemExit("The measured-traffic replay differs")
