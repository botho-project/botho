"""Scheduled reuse of sponsor change at two successive dates in the recorded block traffic."""

import argparse
from itertools import accumulate
from math import fsum

from fee_return_budget import render_csv
from ring_composition import DATA, counts, width, window

OUTPUT = DATA / "ct-recurring-rebate-traffic.csv"


def scheduled_pair(traffic, age, percent):
    """Add sponsor payments to the recorded background. Every transfer has two outputs."""
    band = width(age)
    assert age >= 10 + band and age > 2 * band
    prefix = tuple(accumulate(traffic, initial=0))
    # At each start, count background transfers in the complete inclusive window.
    # The sponsor output and its sibling enter separately in window().
    feasible = [
        1 - window(prefix[i + band + 1] - prefix[i], 0, percent)[0]
        for i in range(len(traffic) - band)
    ]
    cumulative = tuple(accumulate(feasible, initial=0.0))

    def probability(birth):
        value = (cumulative[birth + 1] - cumulative[birth - band]) / (band + 1)
        return min(1.0, max(0.0, value))

    dates = range(band, len(traffic) - age - band)
    one = [probability(i) for i in dates]
    # Disjoint background windows have independent origin assignments, conditional
    # on their recorded counts. Both dates are drawn from the same traffic history.
    both = [p * probability(i + age) for p, i in zip(one, dates, strict=True)]
    weights = traffic[dates.start : dates.stop]
    return (
        fsum(one) / len(dates),
        fsum(both) / len(dates),
        fsum(p * w for p, w in zip(one, weights, strict=True)) / sum(weights),
        fsum(p * w for p, w in zip(both, weights, strict=True)) / sum(weights),
    )


def study():
    traffic = counts()
    rows = []
    for pct in range(101):
        one, both, weighted, weighted_both = scheduled_pair(traffic, 200, pct)
        rows.append(
            dict(
                matching_percent=pct,
                blocks_between_transfers=200,
                uniform_second=round(one, 9),
                uniform_second_and_sweep=round(both, 9),
                traffic_weighted_second=round(weighted, 9),
                traffic_weighted_second_and_sweep=round(weighted_both, 9),
            )
        )
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    csv = render_csv(study())
    if args.check:
        if csv != OUTPUT.read_text():
            raise SystemExit("Scheduled change reuse results differ")
    else:
        OUTPUT.write_text(csv)
