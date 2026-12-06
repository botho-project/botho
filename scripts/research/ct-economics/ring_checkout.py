"""Price the first recorded merchant purchase of a day with sampled ring availability."""

import argparse
import json
from pathlib import Path

from change_reuse import market, price, timed_days
from checkout_sizes import BALANCES, BTH, D, UNIT, YEARS, diary, fmt
from liquid_wallets import baskets
from mixed_change import RETENTION, Signal, mixed_quote
from mixed_change_study import Portfolio, observer
from ring_checkout_uncertainty import resample
from ring_composition import (
    AGES,
    LAG,
    SHARES,
    STATES,
    counts,
    eligible_births,
    availability_steps,
    joint,
    supplier_receipts,
)

RESULT = (
    Path(__file__).resolve().parents[3]
    / "docs/research/generated/ct-ring-checkout.json"
)


def checkout(invoice, notes, unit, state, rule):
    _, _, factors, reward = market()
    ring = (factors[0], reward if state[1] == "reward" else factors[1])
    for i, value in enumerate(notes):
        if state[i] != "missing":
            offered = price(value, invoice, unit, ring[i], factors[i])
            if offered and 10 * offered[0] <= invoice:
                fee, change = offered
                assert fee + invoice + change == value
                return Signal(
                    fee, RETENTION if i == 0 else 0, 1, (int(state[i] == "reward"),)
                )
    if rule != "single" and "missing" not in state:
        q = mixed_quote(*notes, *ring, unit, rule, "bands_8")
        if q.fee + invoice <= sum(notes) and 10 * q.fee <= invoice:
            return Signal(q.fee, q.older_ppm, 2, (int(state[1] == "reward"),))
    return None


def size_charge(paid, notes, invoice, unit):
    """Size floor on the actual route selected by checkout."""
    if paid.inputs == 1:
        index = 0 if paid.old_ppm == RETENTION else 1
        if notes[index] == invoice + paid.fee:
            return unit
    # A single input with change has two outputs. The two-input floor is
    # two units with or without change.
    return 2 * unit


def portfolio_cells(samples, unit, rule):
    # Price each invoice once in each concrete ring state. Mixing these cell
    # totals later gives the expectation under the joint draw, with no Monte Carlo.
    years = []
    for days, people in samples:
        weights = [sum(g) for g in zip(*people.values())]
        cells = {s: [Portfolio(), Portfolio()] for s in STATES}
        for day in days:
            g = day.group
            invoice = day.timed[0][1]
            weight = day.weight / (2 * weights[g])
            for notes in baskets(BALANCES[g], 50):
                for state in STATES:
                    paid = checkout(invoice, notes, unit, state, rule)
                    c = cells[state][g]
                    c.counts["attempts"] += weight
                    c.counts["intended_value"] += weight * invoice
                    if paid:
                        c.counts["paid"] += weight
                        c.counts["settled_value"] += weight * invoice
                        floor = size_charge(paid, notes, invoice, unit)
                        assert floor <= paid.fee
                        c.counts["size_fees"] += weight * floor
                        c.counts["fees"] += weight * paid.fee
                        c.counts["mix"] += weight * (paid.inputs == 2)
                        c.signals[paid] += weight
        years.append(cells)
    return years


def evaluate(cells, masses):
    panel = []
    stats = []
    for year in cells:
        groups = [Portfolio(), Portfolio()]
        for state, p in masses.items():
            for partial, total in zip(year[state], groups):
                weight = D(str(p))
                for field in ("counts", "signals"):
                    getattr(total, field).update(
                        {k: v * weight for k, v in getattr(partial, field).items()}
                    )
        low, high = [g.counts for g in groups]
        stats.append(
            dict(
                coverage=[fmt(g["paid"] / g["attempts"]) for g in (low, high)],
                invoice_value_covered=[
                    fmt(g["settled_value"] / g["intended_value"]) for g in (low, high)
                ],
                fee_share_of_settled_value=[
                    fmt(g["fees"] / g["settled_value"]) for g in (low, high)
                ],
                mixed_share_of_intended=[
                    fmt(g["mix"] / g["attempts"]) for g in (low, high)
                ],
                fee_bps_of_opening_per_day=[
                    dict(
                        size=fmt(10_000 * g["size_fees"] / (balance * BTH)),
                        origin=fmt(
                            10_000 * (g["fees"] - g["size_fees"]) / (balance * BTH)
                        ),
                    )
                    for g, balance in zip((low, high), BALANCES)
                ],
                gross_bth_per_100_days=fmt(50 * (low["fees"] + high["fees"]) / BTH),
                burden_ratio=fmt(
                    (low["fees"] / BALANCES[0]) / (high["fees"] / BALANCES[1])
                ),
            )
        )
        panel.append(groups)
    observed = observer(panel)
    masked = []
    for groups in panel:
        stripped = [Portfolio(), Portfolio()]
        for records, target in zip(groups, stripped):
            for signal, weight in records.signals.items():
                target.signals[signal._replace(disclosure=())] += weight
        masked.append(stripped)
    observed["without_reward_flag"] = observer(masked)["full"]
    return dict(years=stats, holdout=observed), panel


def diary_samples(folder):
    samples = []
    for year in YEARS:
        rows, people, _ = diary(folder / f"diary{year}.zip", year, True)
        days, _ = timed_days(rows)
        samples.append((days, people))
    return samples


def study(folder):
    values = counts()
    cases = []
    for age in AGES:
        for share in SHARES:
            mass = joint(values, age, share)
            cases.append((dict(newer_age=age, older_percent=share), mass))
    sensitivity = [
        (
            dict(newer_age=age, older_percent=50, lag=lag, outputs=outputs),
            joint(values, age, 50, lag=lag, outputs=outputs),
        )
        for age in (36, 180)
        for lag, outputs in ((LAG, 1), (60, 2), (720, 2))
    ]
    cases.extend(
        (dict(control=new), {("plain", new): 1.0}) for new in ("plain", "reward")
    )
    samples = diary_samples(folder)
    comparisons = {}
    results = []
    alternatives = []
    for unit in (UNIT // 10, UNIT):
        for rule in ("single", "hidden", "wealth_curve", "wealth_factors"):
            cells = portfolio_cells(samples, unit, rule)
            for case, mass in cases:
                measures, panel = evaluate(cells, mass)
                results.append(dict(**case, unit_pico=unit, rule=rule, **measures))
                if unit == UNIT // 10 and case.get("older_percent") == 50:
                    comparisons[rule, case["newer_age"]] = (rule, mass, panel)
            if unit == UNIT // 10 and rule == "hidden":
                for params, mass in sensitivity:
                    measures, _ = evaluate(cells, mass)
                    alternatives.append(
                        dict(
                            **params, states=[fmt(mass[s]) for s in STATES], **measures
                        )
                    )
    return dict(
        years=YEARS,
        supplier_rehearsal=supplier_receipts(),
        newer_availability=availability_steps(values),
        first_purchases=[len(days) for days, _ in samples],
        paired_2025=resample(
            *samples[-1],
            [
                comparisons[key]
                for key in [
                    ("hidden", 12),
                    ("hidden", 180),
                    ("wealth_curve", 180),
                    ("wealth_factors", 180),
                ]
            ],
            checkout,
        ),
        lag=LAG,
        transfer_pairs=sum(
            values[b] * values[b - LAG] for b in eligible_births(values)
        ),
        rings=[dict(**c, states=[fmt(p.get(s, 0)) for s in STATES]) for c, p in cases],
        state_order=STATES,
        scenarios=results,
        sensitivity=alternatives,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path)
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = (
        json.dumps(study(args.folder), sort_keys=True, indent=2, allow_nan=False) + "\n"
    )
    if args.check:
        if result != RESULT.read_text():
            raise SystemExit("ring-conditioned checkout results differ")
    else:
        args.output.write_text(result)
