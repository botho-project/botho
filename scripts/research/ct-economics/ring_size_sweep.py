"""Reprice the reference checkout, including route selection, at eight size charges."""

import argparse
import json
from pathlib import Path

from checkout_sizes import BTH, DATA, UNIT, YEARS
from ring_checkout import RESULT, diary_samples, evaluate, portfolio_cells
from ring_composition import counts, joint

OUTPUT = DATA / "ct-ring-size-sweep.json"


def sweep(folder):
    samples = diary_samples(folder)
    masses = joint(counts(), 180, 50)
    anchors = {
        (case["unit_pico"], case["rule"]): case
        for case in json.loads(RESULT.read_text())["scenarios"]
        if case.get("older_percent") == 50 and case.get("newer_age") == 180
    }
    rows = []
    for milli_bth in (0, 1, 5, 10, 25, 50, 100, 250):
        unit = milli_bth * BTH // 1000
        for rule in ("wealth_curve", "wealth_factors"):
            results, _ = evaluate(portfolio_cells(samples, unit, rule), masses)
            if unit in (UNIT // 10, UNIT):
                for field, value in results.items():
                    assert value == anchors[unit, rule][field]
            rows.append(dict(unit_pico=unit, rule=rule, **results))
    return dict(
        years=YEARS,
        newer_age=180,
        older_percent=50,
        fee_ceiling_share="0.10",
        results=rows,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path)
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = (
        json.dumps(sweep(args.folder), sort_keys=True, indent=2, allow_nan=False) + "\n"
    )
    if args.check:
        if result != OUTPUT.read_text():
            raise SystemExit("size charge sensitivity differs")
    else:
        args.output.write_text(result)
