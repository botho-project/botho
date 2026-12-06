"""Reprice the matched invoices using observed transaction sizes and verification times."""

import argparse
from collections import Counter
from fractions import Fraction
import json
from pathlib import Path
from statistics import median

from checkout_sizes import BALANCES, BTH, DATA, D, fmt
from change_reuse import market
from liquid_wallets import baskets
from mixed_change import mixed_quote
from mixed_change_study import train_observer
from ring_checkout import SizeFloors, checkout, diary_samples, evaluate, portfolio_cells
from ring_composition import counts, joint
from ring_same_invoices import same_invoices
from verification_report import (
    LEDGERS,
    MEASUREMENTS,
    incidence_table,
    ledger_table,
    measurement_table,
)

RESULT = DATA / "ct-verification-incidence.json"
SHAPES = [(1, 1), (1, 2), (2, 2)]
CENTRAL = BTH // 40


def resources(observed, quantity):
    def cost(row):
        if quantity == "bytes":
            return row["wire_bytes"]
        if quantity == "gates":
            return row["multipliers"]
        return int(median(row["nanos"][quantity]))

    values = [
        [cost(row) for row in observed if (row["inputs"], row["outputs"]) == shape]
        for shape in SHAPES
    ]
    # Hold the most common shape at its observed median size or duration.
    anchor = Fraction(median(values[1]))
    return anchor, values


def schedules(observed, unit):
    base = SizeFloors(unit, 2 * unit, 2 * unit)
    yield "count", base
    for quantity in ("bytes", "gates", "darwin", "linux"):
        anchor, values = resources(observed, quantity)
        for name, select in (("low", min), ("high", max)):

            def fee(x):
                return round(2 * unit * Fraction(x) / anchor)

            # Compare the sampled endpoints for exact single-input and two-input
            # payments, keeping the reference single-input payment with change fixed.
            yield (
                quantity + "_" + name,
                SizeFloors(fee(select(values[0])), 2 * unit, fee(select(values[2]))),
            )


def ledger_schedules(data, unit):
    payments = [r for a in data["arms"] for r in a["payments"]]
    for system in ("darwin", "linux"):
        # Each history supplies single-origin measurements. The observed
        # two-input extremes bracket a sensitivity test for hypothetical mixed proofs.
        def batch(r):
            return int(median(r["batch_ns"][system]))

        active = []
        closed = []
        for row in payments:
            if row["inputs"] == 1:
                target = (
                    closed
                    if row["epoch"] < (row["height"] - 1) // data["epoch_blocks"]
                    else active
                )
                target.append(batch(row))
        anchor = Fraction(median(active))
        older_floor = round(2 * unit * Fraction(median(closed)) / anchor)
        pair = [batch(r) for r in payments if r["inputs"] == 2]
        for label, choose in (("low", min), ("high", max)):
            two_floor = round(2 * unit * Fraction(choose(pair)) / anchor)
            # Matched control holds the two-input price fixed and removes the
            # closed-epoch premium from single-input payments with change.
            yield (
                "uniform_" + system + "_" + label,
                SizeFloors(unit, 2 * unit, two_floor),
            )
            yield (
                "ledger_" + system + "_" + label,
                SizeFloors(unit, 2 * unit, two_floor, older_floor),
            )


def workload(counts_by_group, observed):
    shape_counts = [D(0)] * 3
    for group in counts_by_group:
        c = group.counts
        assert not c["exact_two_input_payments"], "unmeasured two-input exact spend"
        shape_counts[0] += 50 * c["exact_single_payments"]
        shape_counts[1] += 50 * (c["paid"] - c["mix"] - c["exact_single_payments"])
        shape_counts[2] += 50 * c["mix"]
    out = {}
    for quantity in ("bytes", "darwin", "linux"):
        _, values = resources(observed, quantity)
        divisor = 1 if quantity == "bytes" else 1_000_000
        out[quantity] = [
            fmt(
                sum(n * f(samples) for n, samples in zip(shape_counts, values))
                / divisor
            )
            for f in (min, max)
        ]
    return dict(
        payments_by_shape=[fmt(n) for n in shape_counts],
        wire_bytes=out["bytes"],
        darwin_ms=out["darwin"],
        linux_ms=out["linux"],
        size_fees_bth=fmt(
            50 * sum(g.counts["size_fees"] for g in counts_by_group) / BTH
        ),
    )


def mixed_fee_limits(matched, rule, masses):
    """Distribution of the largest affordable two-input floor at the reference unit."""
    days, people = matched[-1]
    totals = [sum(g) for g in zip(*people.values())]
    attempts = [D(0), D(0)]
    eligible = [Counter(), Counter()]
    _, _, factors, reward = market()
    for day in days:
        g = day.group
        invoice = day.timed[0][1]
        weight = day.weight / (2 * totals[g])
        for notes in baskets(BALANCES[g], 50):
            attempts[g] += weight
            for state, mass in masses.items():
                if (
                    "missing" in state
                    or not mass
                    or checkout(invoice, notes, CENTRAL, state, "single")
                ):
                    continue
                ring = (factors[0], reward if state[1] == "reward" else factors[1])
                origin = mixed_quote(*notes, *ring, 0, rule, "bands_8").fee
                limit = min(invoice // 10, sum(notes) - invoice) - origin
                if limit >= 2 * CENTRAL:
                    eligible[g][limit] += weight * D(str(mass))
    result = []
    for acc, denom in zip(eligible, attempts, strict=True):
        if not acc:
            result.append(None)
            continue
        limits = sorted(acc)
        half = acc.total() / 2
        cumulative = D(0)
        for midpoint in limits:
            cumulative += acc[midpoint]
            if cumulative >= half:
                break
        result.append(
            dict(
                extra_share=fmt(acc.total() / denom),
                lowest=limits[0],
                weighted_median=midpoint,
                highest=limits[-1],
            )
        )
    return result


def fee_tag_recall(panel, holdout):
    # Keep training untouched and score each balance group on its own completed payments.
    _, predict = train_observer(panel[:-1])
    totals = []
    correct = []
    for group, cohort in enumerate(panel[-1]):
        totals.append(cohort.signals.total())
        correct.append(
            sum(
                n for signal, n in cohort.signals.items() if predict(signal)[0] == group
            )
        )
    assert fmt(sum(correct) / sum(totals)) == holdout["fee_tags"]
    recall = [n / total for n, total in zip(correct, totals, strict=True)]
    return dict(
        by_group=list(map(fmt, recall)), balanced=fmt(sum(recall) / len(recall))
    )


def award_bounds():
    awards = json.loads((DATA / "ct-award-wallet-incidence.json").read_bytes())
    total = awards["gross_fee_bases_pico"]["all_fees"]
    seeds = []
    for row in awards["ranked_awards_pico"]:
        if row["grants"]:
            continue
        groups = [row["adopters"], row["others"]]
        pool = sum(sum(g) for g in groups)
        upper = sum(sum(sorted(g)[-16:]) for g in groups)
        seeds.append((Fraction(pool, total), Fraction(upper, total)))
    assert len(seeds) == 32
    return seeds


def parity_at_equal_adoption(year, seeds):
    small, large = [
        sum(map(Fraction, r.values())) for r in year["fee_bps_of_opening_per_day"]
    ]
    small_share = small / (small + 2 * large)
    passed = dict(expected=0, best=0)
    for pool, upper in seeds:
        for label, award in (("expected", pool / 2), ("best", upper)):
            paid_s = small_share - award
            paid_l = 1 - small_share - (pool - award)
            passed[label] += int(2 * paid_s <= paid_l)
    return passed


def study(folder):
    observed = json.loads(MEASUREMENTS.read_bytes())["payments"]
    ledger_costs = json.loads(LEDGERS.read_bytes())
    diaries = diary_samples(folder)
    masses = joint(counts(), 180, 50)
    baseline = json.loads((DATA / "ct-ring-same-invoices.json").read_bytes())
    results = []
    limits = []
    seeds = award_bounds()
    for donor, source in enumerate(("lower", "higher")):
        matched = same_invoices(diaries, donor)
        for rule in ("wealth_curve", "wealth_factors"):
            limits.append(
                dict(
                    invoices=source,
                    rule=rule,
                    groups=mixed_fee_limits(matched, rule, masses),
                )
            )
        for unit in (CENTRAL // 10, CENTRAL):
            for rule in ("wealth_curve", "wealth_factors"):
                for name, floors in [
                    *schedules(observed, unit),
                    *ledger_schedules(ledger_costs, unit),
                ]:
                    metrics, panel = evaluate(
                        portfolio_cells(matched, unit, rule, floors=floors), masses
                    )
                    if unit == CENTRAL and name == "count":
                        (expected,) = [
                            r
                            for r in baseline["results"]
                            if (r["invoices"], r["unit_pico"], r["rule"])
                            == (source, unit, rule)
                        ]
                        assert (metrics["years"], metrics["holdout"]) == (
                            expected["years"],
                            expected["holdout"],
                        )
                    results.append(
                        dict(
                            invoices=source,
                            rule=rule,
                            unit_pico=unit,
                            schedule=name,
                            floors_pico=floors._asdict(),
                            fee_tag_recall=fee_tag_recall(panel, metrics["holdout"]),
                            work_per_100_buyer_days=[
                                workload(pair, observed) for pair in panel
                            ],
                            parity_equal_adoption=[
                                parity_at_equal_adoption(y, seeds)
                                for y in metrics["years"]
                            ],
                            **metrics,
                        )
                    )
    return dict(
        years=baseline["years"],
        shapes=SHAPES,
        scenarios=results,
        reference_mixed_limits=limits,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    results = study(args.diaries)
    serialized = json.dumps(results, indent=2, sort_keys=True) + "\n"
    if args.write:
        RESULT.write_text(serialized)
    else:
        if serialized != RESULT.read_text():
            raise SystemExit("Resource pricing comparison differs")
        report = (DATA.parent / "ct-verification-cost.md").read_text()
        for rendered in (
            incidence_table(results),
            measurement_table(json.loads(MEASUREMENTS.read_bytes())),
            ledger_table(json.loads(LEDGERS.read_bytes())),
        ):
            if "\n" + rendered + "\n" not in report:
                raise SystemExit("Published resource pricing table differs")


if __name__ == "__main__":
    main()
