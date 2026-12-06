"""Hold purchase demand and receipt origins fixed while varying spendable principal."""

import argparse
import json
from itertools import product
from pathlib import Path

from change_reuse import market, timed_days
from checkout_sizes import BALANCES, BTH, UNIT, YEARS, diary
from liquid_wallet_uncertainty import resample
from mixed_change import SUPPLY, mixed_quote, trajectory
from mixed_change_study import Portfolio, collect_quotes, observer, outcomes

POLICIES = (
    ("single", "equal_tags"),
    ("hidden", "equal_tags"),
    ("hidden", "bands_8"),
    ("hidden", "proportional"),
    ("wealth_curve", "bands_8"),
    ("wealth_factors", "bands_8"),
)
RESULT = (
    Path(__file__).resolve().parents[3]
    / "docs/research/generated/ct-liquid-wallets.json"
)


def baskets(balance, percent):
    return receipt_pairs(balance * BTH * percent // 100)


def receipt_pairs(total):
    older, newer, _, _ = market()
    for measured in older:
        # Keep the same two older-origin fractions in every wallet. Assign the
        # leftover picocredit to the newer origin so funding sums exactly.
        old = total * measured // (measured + newer)
        yield old, total - old


def study(folder, quote_pair=mixed_quote):
    samples = []
    for year in YEARS:
        records, people, _ = diary(folder / f"diary{year}.zip", year, True)
        days, _ = timed_days(records)
        samples.append((days, [sum(col) for col in zip(*people.values())]))

    rows = []
    paired_panels = {}
    for percent in (25, 50, 75, 100):
        for scaled in (False, True):
            wallets = [
                list(baskets(b if scaled else BALANCES[0], percent)) for b in BALANCES
            ]
            for unit, reward in product((UNIT // 10, UNIT), (False, True)):
                panels = {p: [] for p in POLICIES}
                for days, weights in samples:
                    year = {p: [Portfolio(), Portfolio()] for p in POLICIES}
                    for day in days:
                        group = day.group
                        weight = day.weight / (2 * weights[group])
                        for older, newer in wallets[group]:

                            def run(policy):
                                return trajectory(
                                    day.timed,
                                    older,
                                    newer,
                                    unit,
                                    *policy,
                                    SUPPLY["dense"],
                                    quote_pair,
                                    newer_ring_reward=reward,
                                )

                            ordinary = run(POLICIES[0])
                            for policy, groups in year.items():
                                ledger = (
                                    ordinary if policy == POLICIES[0] else run(policy)
                                )
                                groups[group].record(ledger, ordinary, weight)
                    for policy, groups in year.items():
                        panels[policy].append(groups)
                if percent == 50 and scaled and unit == UNIT // 10:
                    paired_panels[reward] = panels["hidden", "bands_8"]
                for (rule, tags), panel in panels.items():
                    rows.append(
                        dict(
                            lower_liquid_percent=percent,
                            proportional_wallets=scaled,
                            unit_pico=unit,
                            newer_ring_reward=reward,
                            rule=rule,
                            tags=tags,
                            years=[outcomes(g) for g in panel],
                            holdout=observer(panel),
                        )
                    )
    return dict(
        years=YEARS,
        samples=[sum(len(d.timed) for d in days) for days, _ in samples],
        scenarios=rows,
        paired_2025=resample(
            samples[-1][0],
            people,
            [list(baskets(b, 50)) for b in BALANCES],
            [paired_panels[False], paired_panels[True]],
        ),
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--quote-cases", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path)
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = (
        json.dumps(
            collect_quotes(study, args.folder, args.quote_cases),
            sort_keys=True,
            indent=2,
            allow_nan=False,
        )
        + "\n"
    )
    if args.check:
        if RESULT.read_text() != result:
            raise SystemExit("liquid-wallet simulation differs from recorded results")
    else:
        args.output.write_text(result)
