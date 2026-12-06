"""Compare modeled mixed-input rules on the same days, with a held-out diary year."""

import argparse
import csv
import json
from collections import Counter
from dataclasses import dataclass, field
from functools import cache
from pathlib import Path

from change_reuse import market, timed_days
from checkout_sizes import BALANCES, D, DATA, RINGS, YEARS, diary, fmt
from invoice_access import BTH, UNIT
from mixed_change import BANDS, RETENTION, RULES, SUPPLY, mixed_quote, trajectory
from mixed_change_uncertainty import resample

RESULT = DATA / "ct-mixed-change.json"


@dataclass
class Portfolio:
    counts: Counter = field(default_factory=Counter)
    signals: Counter = field(default_factory=Counter)

    def record(self, ledger, ordinary, weight):
        mixed_before = False
        for paid, previous in zip(ledger, ordinary, strict=True):
            self.counts["attempts"] += weight
            if paid:
                signal = paid.signal
                self.counts["paid"] += weight
                self.counts["fees"] += weight * signal.fee
                self.counts["mixed"] += weight * (signal.inputs == 2)
                self.counts["returned"] += weight * mixed_before
                self.counts["gain"] += weight * (previous is None)
                self.counts["net_mixed"] += weight * paid.net_mixed_value
                self.counts["absolute_shift"] += weight * abs(paid.old_shift_pico_ppm)
                self.signals[signal] += weight
                mixed_before |= signal.inputs == 2
            elif previous:
                self.counts["loss"] += weight


def portfolios(days, rule, tags, unit, supply, quote_pair):
    cells = [[Portfolio(), Portfolio()] for _ in BALANCES]
    for day, by_basket in days:
        for b, (older, ordinary) in enumerate(by_basket):
            ledger = (
                ordinary
                if rule == "single"
                else trajectory(
                    day.timed, older, market()[1], unit, rule, tags, supply, quote_pair
                )
            )
            cells[day.group][b].record(ledger, ordinary, day.weight)
    return cells


def blend(cells, weights, x):
    # x is the higher group's probability of holding the large older receipt.
    groups = []
    for g, (small, large) in enumerate(cells):
        p = x if g else 1 - x

        def combine(left, right):
            return {
                k: ((1 - p) * left[k] + p * right[k]) / weights[g]
                for k in left.keys() | right.keys()
            }

        groups.append(
            Portfolio(
                Counter(combine(small.counts, large.counts)),
                Counter(combine(small.signals, large.signals)),
            )
        )
    return groups


def burden_gap(groups):
    return (
        groups[0].counts["fees"] / BALANCES[0] - groups[1].counts["fees"] / BALANCES[1]
    )


def interval(gaps):
    lo, hi = D(0), D(1)
    for a, b in gaps:
        if min(a, b) > 0:
            return None
        if a > 0:
            lo = max(lo, a / (a - b))
        elif b > 0:
            hi = min(hi, a / (a - b))
    return (lo, hi) if lo <= hi else None


def outcomes(groups):
    pair = [g.counts for g in groups]
    retained = RETENTION * sum(c["net_mixed"] for c in pair)
    return {
        "coverage": [fmt(c["paid"] / c["attempts"]) for c in pair],
        "gained": [fmt(c["gain"] / c["attempts"]) for c in pair],
        "displaced": [fmt(c["loss"] / c["attempts"]) for c in pair],
        "mixed": [fmt(c["mixed"] / c["attempts"]) for c in pair],
        "paid_from_mixed_change": [fmt(c["returned"] / c["attempts"]) for c in pair],
        "gross_fee_per_100_days": fmt(50 * sum(c["fees"] for c in pair) / BTH),
        "reassigned_share_of_mixed_tags": fmt(
            sum(c["absolute_shift"] for c in pair) / retained
        )
        if retained
        else None,
        "burden_ratio": fmt(
            (pair[0]["fees"] / BALANCES[0]) / (pair[1]["fees"] / BALANCES[1])
        ),
    }


def train_observer(years):
    """Freeze all group guesses on the first two years, evaluate on the third."""
    train = [Counter(), Counter()]
    for year in years:
        for g, group in enumerate(year):
            train[g].update(group.signals)
    default = int(train[1].total() > train[0].total())
    train_tags = [Counter(), Counter()]
    for g, observations in enumerate(train):
        for signal, n in observations.items():
            train_tags[g][signal.fee, signal.old_ppm] += n

    def guess(freq, key, fallback):
        a, b = freq[0][key], freq[1][key]
        return fallback if a == b else int(b > a)

    def predict(signal):
        tag_guess = guess(train_tags, (signal.fee, signal.old_ppm), default)
        return (
            tag_guess,
            guess(train, signal, tag_guess),
            train[0][signal] + train[1][signal] == 0,
        )

    return default, predict


def observer(panel):
    default, predict = train_observer(panel[:-1])
    test = panel[-1]
    paid = sum(g.signals.total() for g in test)
    prior = test[default].signals.total() / paid
    score = Counter()
    for g, group in enumerate(test):
        for signal, n in group.signals.items():
            tag_guess, full_guess, unseen = predict(signal)
            score["fee_tags"] += n * (tag_guess == g)
            score["full"] += n * (full_guess == g)
            score["unseen_full"] += n * unseen
    return dict(
        prior=fmt(prior), **{k: fmt(v / paid) for k, v in sorted(score.items())}
    )


def compare(cells, weights):
    gaps = [
        [burden_gap(blend(c, w, x)) for x in (D(0), D(1))]
        for c, w in zip(cells, weights)
    ]
    training = interval(gaps[:2])

    def at(x):
        panel = [blend(c, w, x) for c, w in zip(cells, weights)]
        return dict(
            large_to_higher=fmt(x),
            years=[outcomes(groups) for groups in panel],
            holdout=observer(panel),
        )

    independent = at(D("0.5"))
    # Use the closest admissible ownership to independent assignment. Only
    # the 2023 and 2024 fee data select it. The 2025 diagnosis is held out.
    point = min(max(D("0.5"), training[0]), training[1]) if training else None
    return dict(
        independent=independent,
        training_interval=list(map(fmt, training)) if training else None,
        training_choice=at(point) if point is not None else None,
    )


def scenarios():
    for unit in (UNIT, UNIT // 2, UNIT // 10):
        for name in SUPPLY:
            if unit != UNIT // 10 and name not in ("dense", "closed"):
                continue
            if name in ("dense", "closed"):
                yield unit, name, "single", "equal_tags"
            for tags in ("equal_tags", "proportional"):
                for rule in RULES:
                    yield unit, name, rule, tags
            if name == "dense" or unit == UNIT // 10:
                for tags in BANDS:
                    yield unit, name, "hidden", tags


def receipt_sensitivity(days, weights, quote_pair):
    """Hold the older receipt distribution identical in both 2025 groups."""
    older, newer, _, _ = market()
    counts = json.loads(RINGS.read_bytes())["sharedPaymentRingValueCounts"]
    observed = Counter({int(v): n for v, n in counts.items()})
    grid = Counter(older[0] + (older[1] - older[0]) * i // 8 for i in range(9))
    distributions = {"measured_ring": observed, "even_grid": grid}
    supply, unit = SUPPLY["dense"], UNIT // 10
    totals = {}
    for rule, tags in [
        ("single", "equal_tags"),
        *(("hidden", t) for t in ("equal_tags", *BANDS, "proportional")),
    ]:
        combined = {key: [Counter(), Counter()] for key in distributions}
        for value in observed.keys() | grid.keys():
            groups = [Portfolio(), Portfolio()]
            for day in days:
                ordinary = trajectory(
                    day.timed, value, newer, unit, "single", tags, supply
                )
                ledger = (
                    ordinary
                    if rule == "single"
                    else trajectory(
                        day.timed, value, newer, unit, rule, tags, supply, quote_pair
                    )
                )
                groups[day.group].record(ledger, ordinary, day.weight)
            for key, distribution in distributions.items():
                for g, group in enumerate(groups):
                    mass = D(distribution[value]) / distribution.total() / weights[g]
                    combined[key][g].update(
                        {k: mass * v for k, v in group.counts.items()}
                    )
        totals[rule + "_" + tags] = {
            k: outcomes([Portfolio(counts=c) for c in pair])
            for k, pair in combined.items()
        }
    return dict(year=YEARS[-1], older_receipt_counts=distributions, outcomes=totals)


def study(folder, quote_pair=mixed_quote):
    older, newer, _, _ = market()
    years = []
    weights = []
    for year in YEARS:
        payments, people, _ = diary(folder / f"diary{year}.zip", year, True)
        days, _ = timed_days(payments)
        years.append(days)
        weights.append([sum(col) for col in zip(*people.values())])
    references = {}
    rows = []
    for unit, name, rule, tags in scenarios():
        supply = SUPPLY[name]
        key = unit, supply.ordinary_age
        if key not in references:
            references[key] = [
                [
                    (
                        day,
                        [
                            (
                                v,
                                trajectory(
                                    day.timed, v, newer, unit, "single", tags, supply
                                ),
                            )
                            for v in older
                        ],
                    )
                    for day in days
                ]
                for days in years
            ]
        cells = [
            portfolios(days, rule, tags, unit, supply, quote_pair)
            for days in references[key]
        ]
        rows.append(
            dict(
                unit_pico=unit,
                supply=name,
                rule=rule,
                tags=tags,
                **compare(cells, weights),
            )
        )
    return dict(
        years=YEARS,
        scenarios=rows,
        paired_resamples=resample(years[-1], people),
        receipt_sensitivity=receipt_sensitivity(years[-1], weights[-1], quote_pair),
    )


def collect_quotes(build, folder, path):
    if path:
        with path.open("w", newline="") as stream:
            writer = csv.writer(stream)

            @cache
            def capture(a, b, old_factor, new_factor, unit, rule, tags):
                inputs = (a, b, old_factor, new_factor, unit, rule, tags)
                q = mixed_quote(*inputs)
                writer.writerow((*inputs, q.older_ppm, q.fee, *q.disclosure))
                return q

            return build(folder, capture)
    return build(folder)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path)
    parser.add_argument("--check", action="store_true")
    parser.add_argument(
        "--quote-cases",
        type=Path,
        help="write local inputs for the Rust arithmetic replay",
    )
    args = parser.parse_args()
    report = collect_quotes(study, args.sources, args.quote_cases)
    result = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.check:
        if result != RESULT.read_text():
            raise SystemExit("mixed-change results differ")
    else:
        print(result, end="")
