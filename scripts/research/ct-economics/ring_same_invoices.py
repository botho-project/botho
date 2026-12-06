"""Give both wallet sizes the same diary invoices and attendance weights."""

import argparse
import json
from pathlib import Path

from checkout_sizes import BTH, DATA, YEARS
from ring_checkout import diary_samples, evaluate, portfolio_cells
from ring_composition import counts, joint

OUTPUT = DATA / "ct-ring-same-invoices.json"


def same_invoices(samples, donor):
    panels = []
    for days, people in samples:
        matched = [
            day._replace(group=wallet)
            for day in days
            if day.group == donor
            for wallet in (0, 1)
        ]
        weights = {
            person: (shares[donor], shares[donor])
            for person, shares in people.items()
            if shares[donor]
        }
        panels.append((matched, weights))
    return panels


def study(folder):
    samples = diary_samples(folder)
    masses = joint(counts(), 180, 50)
    reference = {
        (row["unit_pico"], row["rule"]): row["years"]
        for row in json.loads((DATA / "ct-ring-size-sweep.json").read_bytes())[
            "results"
        ]
    }
    rows = []
    for donor, name in enumerate(("lower", "higher")):
        matched = same_invoices(samples, donor)
        for unit in (0, BTH // 40, BTH // 4):
            for rule in ("wealth_curve", "wealth_factors"):
                metrics, panel = evaluate(portfolio_cells(matched, unit, rule), masses)
                for year, groups, original in zip(
                    metrics["years"], panel, reference[unit, rule]
                ):
                    for field in ("attempts", "intended_value"):
                        assert groups[0].counts[field] == groups[1].counts[field]
                    for field in (
                        "coverage",
                        "fee_share_of_settled_value",
                        "fee_bps_of_opening_per_day",
                        "invoice_value_covered",
                    ):
                        assert year[field][donor] == original[field][donor]
                rows.append(dict(invoices=name, unit_pico=unit, rule=rule, **metrics))
    return dict(years=YEARS, newer_age=180, older_percent=50, results=rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--output", type=Path)
    target.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = (
        json.dumps(study(args.folder), indent=2, sort_keys=True, allow_nan=False) + "\n"
    )
    if args.check:
        if result != OUTPUT.read_text():
            raise SystemExit("Matched-invoice results differ")
    else:
        args.output.write_text(result)
