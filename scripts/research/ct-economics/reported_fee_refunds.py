"""Bound the cost of net-rate parity when the rebate can depend on the public fee."""

import argparse
from bisect import bisect_left
from fractions import Fraction
from functools import cache
from itertools import pairwise, product
import json
from pathlib import Path
import subprocess
import tempfile

from fee_return_budget import restrict_interval
from reported_mixed_inputs import (
    BTH,
    DATA,
    EVIDENCE,
    LIQUID_PERCENT,
    RULES,
    YEARS,
    Outcomes,
    annual,
    annual_baskets,
    counts,
    first_checkout_control,
    joint,
    mixed_quote,
    opening_terms,
    prices,
    validator_floors,
)

OUTPUT = DATA / "ct-reported-fee-refunds.json"


def combine(one, two, fraction):
    merged = []
    for a, b in zip(one, two, strict=True):
        item = Outcomes()
        for wallet, share in ((a, 1 - fraction), (b, fraction)):
            item.fees += wallet.fees * share
            for attr in ("counts", "balance_weights"):
                target = getattr(item.payments, attr)
                target.update(
                    {f: w * share for f, w in getattr(wallet.payments, attr).items()}
                )
        merged.append(item)
    return merged


def cases(panels, tariff, states):
    floors = validator_floors()
    _, factors = opening_terms(json.loads(EVIDENCE.read_bytes()))
    separate, pooled = {}, {}
    quote = cache(mixed_quote)
    for y, pop in product(YEARS, ("reported_own", "reported_common")):
        one = first_checkout_control(panels[y], pop, floors, tariff, factors)
        separate[y, pop, "one"] = one
        for liquid in LIQUID_PERCENT:
            options = annual(panels[y], pop, liquid, floors, tariff, states, quote)
            two = options[RULES.index("hidden")]
            key = y, pop, f"two-{liquid}"
            separate[key] = two
            pooled[key] = combine(one, two, 0.25)
    return {"each_portfolio": separate, "quarter_two_origin": pooled}


def constraints(cases, levels, order, delivery):
    """Rows are dot(coefficients, refund fractions) + budget_indicator * t >= rhs."""
    rows = {}
    for (year, pop, layout), (small, large) in cases.items():
        name = f"{year}_{pop}_{layout}".replace("-", "_")
        gross = small.fees + large.fees
        gap = {
            i: (small.payments.balance_weights[f] - large.payments.balance_weights[f])
            * f
            / BTH
            for i, f in enumerate(levels)
        }
        pool = {
            i: -(small.payments.counts[f] + large.payments.counts[f])
            * f
            / (BTH * gross)
            for i, f in enumerate(levels)
        }
        rows["parity_" + name] = gap, 0, sum(gap.values())
        # Figures are per offered household. Small and large have equal weight.
        rows["budget_" + name] = pool, 1, 2 * delivery / (14 * gross)
    if delivery:
        # The ordinary one-input payout returns change. Leave at least one
        # picocredit after fourteen maximum refunds and the sponsor fee.
        maximum = (5 * BTH - round(delivery * BTH) - 1) // 14
        for i, fee in enumerate(levels):
            if fee > maximum:
                rows[f"note_capacity_{i}"] = {i: -1}, 0, -maximum / fee
    for i, (a, b) in enumerate(pairwise(levels)):
        ratio = a / b
        if order in ("refund", "both"):
            rows[f"refund_order_{i}"] = {i: -ratio, i + 1: 1}, 0, 0
        if order in ("net", "both"):
            rows[f"net_order_{i}"] = {i: ratio, i + 1: -1}, 0, ratio - 1
    return rows


def solve(rows, levels, order, delivery, folder):
    lp = ["Minimize", " cost: t", "Subject To"]
    for name, (v, budget, rhs) in rows.items():
        expr = " ".join(f"{x:+.16g} r{i}" for i, x in v.items() if x)
        lp.append(f" {name}: {expr} {'+ t' if budget else ''} >= {rhs:.16g}")
    lp.extend(
        ["Bounds", " t >= 0", *(f" 0 <= r{i} <= 1" for i in range(len(levels))), "End"]
    )
    (folder / "model.lp").write_text("\n".join(lp) + "\n")
    run = subprocess.run(
        [
            "glpsol",
            "--exact",
            "--lp",
            "model.lp",
            "--wglp",
            "indices",
            "--write",
            "solution",
        ],
        cwd=folder,
        capture_output=True,
        text=True,
    )
    if run.returncode:
        raise ValueError(run.stdout + run.stderr)
    ids = {}
    for line in (folder / "indices").read_text().splitlines():
        words = line.split()
        if words[:2] in (["n", "i"], ["n", "j"]):
            ids[words[1], words[2]] = words[3]
    text = (folder / "solution").read_text()
    if "Status:     OPTIMAL" not in text:
        raise ValueError(text.splitlines()[:7])
    payouts, duals = {}, {}
    for line in text.splitlines():
        w = line.split()
        if w[0] == "i" and float(w[4]) > 0:
            duals[ids["i", w[1]]] = w[4]
        elif w[0] == "j" and ids["j", w[1]] != "t":
            i = int(ids["j", w[1]][1:])
            payouts[str(levels[i])] = min(
                levels[i], max(0, round(Fraction(w[3]) * levels[i]))
            )
    if delivery:
        maximum = (5 * BTH - round(delivery * BTH) - 1) // 14
        payouts = {f: min(x, maximum) for f, x in payouts.items()}
    # Make the advertised ordering exact after exporting the numerical primal
    # solution in integer picocredits. The bound and realized gaps are rechecked.
    for a, b in pairwise(levels):
        if order in ("refund", "both"):
            payouts[str(b)] = max(payouts[str(b)], payouts[str(a)])
        if order in ("net", "both"):
            payouts[str(b)] = min(payouts[str(b)], payouts[str(a)] + b - a)
    return dict(rebate_pico=payouts, dual=duals)


def lower_bound(rows, multipliers, n):
    # Any nonnegative combination of the constraints gives a lower bound on
    # t once its budget coefficients sum to one. Each refund fraction is in
    # [0,1], so its largest possible contribution is the positive coefficient.
    weights = {k: Fraction(x) for k, x in multipliers.items()}
    assert all(x >= 0 for x in weights.values())
    divisor = sum(rows[k][1] * w for k, w in weights.items())
    assert divisor > 0
    total = Fraction()
    columns = [Fraction() for _ in range(n)]
    for name, weight in weights.items():
        coefficients, _, rhs = rows[name]
        weight /= divisor
        total += weight * Fraction(str(rhs))
        for i, v in coefficients.items():
            columns[i] += weight * Fraction(str(v))
    return float(total - sum(x for x in columns if x > 0))


def refund_policy(table, order, delivery):
    levels = sorted(int(f) for f in table)
    credits = [table[str(f)] for f in levels]
    assert all(0 <= c <= f for c, f in zip(credits, levels, strict=True))
    if delivery:
        assert 14 * max(credits) + round(delivery * BTH) < 5 * BTH
    for i, (a, b) in enumerate(pairwise(levels)):
        if order in ("refund", "both"):
            assert credits[i] <= credits[i + 1]
        if order in ("net", "both"):
            assert a - credits[i] <= b - credits[i + 1]

    def refund(f):
        j = bisect_left(levels, f)
        if j == len(levels):
            return credits[-1]
        lo, credit = (levels[j - 1], credits[j - 1]) if j else (0, 0)
        return credit + round(
            Fraction((credits[j] - credit) * (f - lo), levels[j] - lo)
        )

    return refund


def costs(pair, refund, delivery):
    net, rebates = [], []
    paid = 2 * delivery / 14
    for cohort in pair:
        w = cohort.payments.balance_weights
        net.append(sum(weight * (f - refund(f)) / BTH for f, weight in w.items()))
        rebates.append(sum(weight * refund(f) / BTH for f, weight in w.items()))
        paid += sum(
            weight * refund(f) / BTH for f, weight in cohort.payments.counts.items()
        )
    return net[0] - net[1], rebates[0], paid, sum(c.fees for c in pair)


def feasible_shares(separate, refund, delivery, share):
    # Fix the trained table, vary portfolio prevalence equally in both groups,
    # and intersect all six held-out cases. Both constraints are linear in it.
    ranges = [(0.0, 1.0), (0.0, 1.0)]
    for (year, menu, layout), pair in separate.items():
        if year != 2025 or layout == "one":
            continue
        one = costs(separate[year, menu, "one"], refund, delivery)
        two = costs(pair, refund, delivery)
        for i, loss in enumerate((0.0, 0.01)):
            interval = restrict_interval(
                ranges[i], one[3] * share - one[2], two[3] * share - two[2]
            )
            ranges[i] = restrict_interval(
                interval, -one[0] - loss * one[1], -two[0] - loss * two[1]
            )
    return {
        key: [round(float(lo), 8), round(float(hi), 8)] if lo <= hi else []
        for key, (lo, hi) in zip(("full_use", "smaller_99pct"), ranges, strict=True)
    }


def evaluate(cases, refund, levels, delivery, share):
    worst_gap = float("-inf")
    worst_cost = 0.0
    passed = 0
    unseen = set()
    for pair in cases.values():
        gap, _, paid, gross = costs(pair, refund, delivery)
        cost = paid / gross
        for cohort in pair:
            unseen.update(cohort.payments.counts.keys() - levels)
        worst_gap = max(worst_gap, gap)
        worst_cost = max(worst_cost, cost)
        passed += int(gap <= 1e-8 and cost <= share + 1e-10)
    return dict(
        cases=len(cases),
        both_pass=passed,
        worst_gap_bps=round(worst_gap, 8),
        worst_cost_fraction=round(worst_cost, 9),
        unseen_fee_levels=len(unseen),
    )


def study(diaries, witnesses=None):
    panels = {y: annual_baskets(diaries, y, require_pair=False) for y in YEARS}
    states = joint(counts(), 180, 50)
    cash = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
    share = cash["awards_pico"] / cash["fees_pico"]
    output = {}
    with tempfile.TemporaryDirectory() as tmp:
        for name, price in prices().items():
            portfolios = cases(panels, price, states)
            for population, all_cases in portfolios.items():
                train = {k: v for k, v in all_cases.items() if k[0] < 2025}
                hold = {k: v for k, v in all_cases.items() if k[0] == 2025}
                levels = sorted(
                    {
                        f
                        for pair in train.values()
                        for cohort in pair
                        for f in cohort.payments.counts
                    }
                )
                for order, delivered in product(
                    ("free", "net", "refund", "both"), (False, True)
                ):
                    delivery = price.delivery_bth if delivered else 0
                    key = "/".join(
                        (
                            name,
                            population,
                            order,
                            "delivery" if delivered else "at_checkout",
                        )
                    )
                    rows = constraints(train, levels, order, delivery)
                    witness = (
                        witnesses[key]["witness"]
                        if witnesses is not None
                        else solve(rows, levels, order, delivery, Path(tmp))
                    )
                    assert sorted(map(int, witness["rebate_pico"])) == levels
                    bound = lower_bound(rows, witness["dual"], len(levels))
                    refund = refund_policy(witness["rebate_pico"], order, delivery)
                    training = evaluate(train, refund, set(levels), delivery, share)
                    achieved = training["worst_cost_fraction"]
                    assert (
                        abs(achieved - bound) < 1e-7
                        and training["worst_gap_bps"] < 1e-7
                    )
                    output[key] = dict(
                        verified_lower_fraction=round(bound, 8),
                        training=training,
                        held_out=evaluate(hold, refund, set(levels), delivery, share),
                        held_out_two_origin_share=feasible_shares(
                            portfolios["each_portfolio"], refund, delivery, share
                        ),
                        witness=witness,
                    )
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("diaries", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--write", action="store_true", help="Fit the fee tables using GLPK glpsol"
    )
    mode.add_argument(
        "--check",
        action="store_true",
        help="Verify bounds and replay the recorded integer refunds using Python",
    )
    args = parser.parse_args()
    previous = json.loads(OUTPUT.read_bytes()) if args.check else None
    result = study(args.diaries, previous)
    if args.check:
        if result != previous:
            raise SystemExit("Fee-only refund results differ")
    else:
        OUTPUT.write_text(
            json.dumps(result, indent=2, sort_keys=True, allow_nan=False) + "\n"
        )
