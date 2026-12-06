"""Measure fee visibility and relative burdens across four ordinary wallet inventories."""

import argparse
from collections import Counter, defaultdict
import csv
import json
from fractions import Fraction as F

from fee_return_budget import DATA, decimal, render_csv

SOURCE = DATA / "ct-wallet-fee-limit-quotes.csv"
OUTPUT = DATA / "ct-receipt-mix-privacy.csv"
BTH = 10**12
BALANCES = (100, 1000)
QUANTA = (
    ("0.25", BTH // 4),
    ("0.5", BTH // 2),
    ("1", BTH),
    ("2", 2 * BTH),
    ("4", 4 * BTH),
    ("8", 8 * BTH),
)


def predict(signal, train, nearest):
    """Fit only from completed training payments, with equal group priors."""
    learned = train[0].keys() | train[1].keys()
    if nearest and signal not in learned:
        # First preserve input count, then compare absolute fee distance.
        def distance(other):
            return abs(other[0] - signal[0]), abs(other[1] - signal[1])

        best = min(map(distance, learned))
        neighbors = [v for v in learned if distance(v) == best]
    else:
        neighbors = [signal]
    mass = [F(sum(counts[v] for v in neighbors), counts.total()) for counts in train]
    return int(mass[1] > mass[0])


def reprice(inputs, fee):
    """Hold inputs fixed and reduce the public origin charge under alternative charges."""
    size = max(2, inputs) * (BTH // 4)
    origin = fee - size
    assert origin >= 0 and origin % 4 == 0
    return (
        (inputs, size + origin // 4),
        *((inputs, size + (origin // quantum) * quantum) for _, quantum in QUANTA),
        (inputs, size),
    )


def equal_credit(small, large):
    """Minimum common credit to equalize net fees per opening BTH, bounded by both bills."""
    ratio = F(BALANCES[1], BALANCES[0])
    minimum = max(F(0), (ratio * small - large) / (ratio - 1))
    return minimum if minimum <= min(small, large) else None


def analyze(cells, award_fraction):
    correct = [[0, 0], [0, 0]]
    counts = [0, 0]
    fees = [0, 0]
    common = identical = 0
    for parity in (0, 1):
        training = [Counter(), Counter()]
        test = []
        for key, pair in cells.items():
            # Interleaved seeds provide two non-overlapping training/test folds.
            if key[-1] % 2 == parity:
                for group, symbol in enumerate(pair):
                    if symbol is not None:
                        training[group][symbol] += 1
            else:
                test.append(pair)
        if not all(training):
            raise ValueError(
                "Both balances need completed payments in each training fold"
            )
        for pair in test:
            if all(v is not None for v in pair):
                common += 1
                identical += pair[0] == pair[1]
                for i, (_, fee) in enumerate(pair):
                    fees[i] += fee
            for i, symbol in enumerate(pair):
                if symbol is None:
                    continue
                counts[i] += 1
                for nearest in (False, True):
                    correct[nearest][i] += predict(symbol, training, nearest) == i
    assert common and all(counts)
    scores = [
        sum(F(v, n) for v, n in zip(row, counts, strict=True)) / 2 for row in correct
    ]
    burdens = [
        F(10_000 * fee, common * wealth * BTH)
        for fee, wealth in zip(fees, BALANCES, strict=True)
    ]
    per_purchase = [F(v, common * BTH) for v in fees]
    credit = equal_credit(*per_purchase)
    portion = 2 * credit / sum(per_purchase) if credit is not None else None
    return dict(
        offers_per_balance=len(cells),
        small_completed=counts[0],
        large_completed=counts[1],
        common_paid=common,
        identical_signals_on_common=identical,
        exact_balanced_accuracy=decimal(scores[0]),
        nearest_balanced_accuracy=decimal(scores[1]),
        common_mean_small_fee_bth=decimal(F(fees[0], common * BTH)),
        common_mean_large_fee_bth=decimal(F(fees[1], common * BTH)),
        common_small_fee_bps_of_opening=decimal(burdens[0]),
        common_large_fee_bps_of_opening=decimal(burdens[1]),
        minimum_equal_credit_bth=decimal(credit),
        fraction_of_common_fees_needed=decimal(portion),
        within_matched_awards=int(portion is not None and portion <= award_fraction),
    )


def study():
    trace = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    award_fraction = F(trace["awards_pico"], trace["fees_pico"])
    data = {}
    with SOURCE.open() as src:
        for row in csv.DictReader(src):
            amount = int(row["amount_pico"])
            if 10 * int(row["cap_pico"]) != amount:
                continue
            key = (
                int(row["extra_payments_per_block"]),
                row["inventory"],
                amount,
                int(row["seed"]),
            )
            bucket = data.setdefault(key, {})
            group = BALANCES.index(int(row["wealth_bth"]))
            assert group not in bucket
            original = int(row["original_inputs"]), int(row["original_fee_pico"])
            capped = int(row["candidate_inputs"]), int(row["candidate_fee_pico"])
            assert original[0] > 0 and (not capped[0] or 10 * capped[1] <= amount)
            if original[0] == 1:
                wealth = BALANCES[group] * BTH
                faces = {
                    wealth,
                    wealth // 10,
                    10 * BTH,
                    8 * BTH // 10,
                    wealth - 8 * BTH,
                }
                assert amount + original[1] not in faces
            bucket[group] = (
                original,
                capped if capped[0] else None,
                *reprice(*original),
            )
    assert len(data) == 320 and all(len(pair) == 2 for pair in data.values())
    grouped = defaultdict(dict)
    for (traffic, inventory, amount, seed), observed in data.items():
        for j, (price, policy) in enumerate(
            (
                ("installed", "none"),
                ("installed", "ten_percent"),
                ("quarter_origin_fixed_rings", "none"),
                *((f"origin_rounded_down_{name}_bth", "none") for name, _ in QUANTA),
                ("size_only_fixed_rings", "none"),
            )
        ):
            pair = tuple(observed[g][j] for g in range(2))
            for population in (inventory, "equal_mix"):
                grouped[traffic, population, price, policy][inventory, amount, seed] = (
                    pair
                )
    return [
        dict(
            extra_payments_per_block=traffic,
            population=pop,
            price=price,
            limit=policy,
            **analyze(cells, award_fraction),
        )
        for (traffic, pop, price, policy), cells in sorted(grouped.items())
    ]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    content = render_csv(study())
    if args.write:
        OUTPUT.write_text(content)
    elif OUTPUT.read_text() != content:
        raise SystemExit("Published inventory results differ")
