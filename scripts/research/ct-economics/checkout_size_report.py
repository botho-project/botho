"""Reproduce retail checkout comparisons from checksum-pinned public diary files."""

import argparse
import json
from pathlib import Path

from checkout_resampling import respondent_bootstrap
from checkout_sizes import DATA, D, UNIT, YEARS, diary, fmt, metrics, outcomes, parity
from payment_surveys import weighted_median

REPORT = DATA.parent / "ct-checkout-sizes.md"
RESULTS = DATA / "ct-checkout-sizes.json"
LABEL = {
    "single": "Single receipt",
    "hidden": "Hidden amount weights",
    "maximum": "Highest input factor",
}


def analyze(folder):
    rows, cohorts, parity_rows = [], [], []
    for year in YEARS:
        for strict in (True, False) if year == 2025 else (True,):
            records, by_person, counts = diary(
                folder / f"diary{year}.zip", year, strict
            )
            weights = [sum(group) for group in zip(*by_person.values())]
            cohort = dict(
                year=year, strict=int(strict), respondents=len(by_person), **counts
            )
            for group, tag in enumerate(("lower", "higher")):
                subset = [p for p in records if p.group == group]
                cohort[tag + "_median_usd"] = fmt(
                    weighted_median([(p.dollars, p.weight) for p in subset])
                )
                cohort[tag + "_median_fraction"] = fmt(
                    weighted_median(
                        [(p.dollars / p.checking, p.weight) for p in subset]
                    )
                )
            cohorts.append(cohort)
            scenarios = [(UNIT, cap, "single", 50, "balance") for cap in (None, 10)]
            if year == 2025 and strict:
                scenarios.extend(
                    (u, c, r, a, "balance")
                    for u in (UNIT, UNIT // 2, UNIT // 10)
                    for c in (None, 5, 10)
                    for r in ("single", "hidden", "maximum")
                    for a in (0, 50, 100)
                )
                scenarios.extend(
                    (u, 10, "single", 50, "common") for u in (UNIT, UNIT // 10)
                )
            for unit, cap, rule, alignment, scale in dict.fromkeys(scenarios):
                rows.append(
                    dict(
                        year=year,
                        strict=int(strict),
                        scale=scale,
                        unit_pico=unit,
                        cap_pct=cap if cap is not None else "none",
                        rule=rule,
                        alignment_pct=alignment,
                        **metrics(
                            outcomes(records, unit, cap, rule, alignment, scale),
                            weights,
                        ),
                    )
                )
            if year == 2025 and strict:
                resampled = respondent_bootstrap(records, by_person)
                for unit in (UNIT, UNIT // 2, UNIT // 10):
                    for rule in ("single", "hidden", "maximum"):
                        for cap in (None, 5, 10):
                            parity_rows.append(
                                dict(
                                    unit_pico=unit,
                                    rule=rule,
                                    cap_pct=cap or "none",
                                    **parity(records, weights, unit, cap, rule),
                                )
                            )
    for b in resampled:
        (row,) = [
            r
            for r in rows
            if r["year"] == 2025
            and r["strict"] == 1
            and r["scale"] == "balance"
            and r["cap_pct"] == 10
            and r["alignment_pct"] == 50
            and r["unit_pico"] == b["unit_pico"]
            and r["rule"] == b["rule"]
        ]
        ratio = D(row["lower_fee_per_balance_day"]) / D(
            row["higher_fee_per_balance_day"]
        )
        assert abs(ratio - D(b["burden_ratio"])) < D("0.0001")
        (boundary,) = [
            r
            for r in parity_rows
            if r["unit_pico"] == b["unit_pico"]
            and r["rule"] == b["rule"]
            and r["cap_pct"] == 10
        ]
        assert (boundary["parity"] != "none") == b["parity_in_sample"]
    return dict(
        cohorts=cohorts, scenarios=rows, parity=parity_rows, resampling=resampled
    )


def tables(data):
    cohorts, rows = data["cohorts"], data["scenarios"]

    def pct(value):
        return f"{100 * float(value):.1f}%"

    def pair(r, suffix):
        return " / ".join(pct(r[k + suffix]) for k in ("lower_", "higher_"))

    def table(header, lines):
        return "\n".join(
            ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
            + ["| " + " | ".join(map(str, cells)) + " |" for cells in lines]
        )

    def primary(r):
        return (
            r["year"] == 2025
            and r["strict"]
            and r["scale"] == "balance"
            and r["cap_pct"] == 10
        )

    yield table(
        (
            "October sample",
            "Reconciled days retained",
            "People",
            "Purchases, lower / higher",
            "Median USD, lower / higher",
            "Median price / checking, lower / higher",
        ),
        [
            (
                f"{c['year']}, {'dated' if c['strict'] else 'diary-day match'}",
                c["days_0"] + c["days_1"],
                c["respondents"],
                f"{c['purchases_0']} / {c['purchases_1']}",
                " / ".join(
                    f"${float(c[k + '_median_usd']):.2f}" for k in ("lower", "higher")
                ),
                pair(c, "median_fraction"),
            )
            for c in cohorts
        ],
    )
    yield table(
        (
            "Size unit",
            "One-approval options",
            "Invoices covered, lower / higher",
            "Principal covered, lower / higher",
            "Fees / covered principal, lower / higher",
        ),
        [
            (
                f"{r['unit_pico'] / 10**12:g}",
                LABEL[r["rule"]],
                pair(r, "paid_share"),
                pair(r, "value_share"),
                pair(r, "fee_per_principal"),
            )
            for r in sorted(
                rows, key=lambda r: (-r["unit_pico"], list(LABEL).index(r["rule"]))
            )
            if primary(r) and r["alignment_pct"] == 50
        ],
    )
    parity = {
        (r["unit_pico"], r["rule"]): r for r in data["parity"] if r["cap_pct"] == 10
    }

    def bounds(row):
        if row["parity"] in ("all", "none"):
            return row["parity"].capitalize(), "—"
        sign = "≤" if row["parity"] == "at_most" else "≥"
        return (
            f"{sign} {float(row['alignment_pct']):.2f}%",
            f"{pct(row['prior_guess'])} / {pct(row['visible_guess'])}",
        )

    yield table(
        (
            "Size unit",
            "One-approval options",
            "Lower / higher gross fee burden at independent funding",
            "Alignment allowing parity",
            "Group guess at equality, before / after",
            "Resamples allowing parity",
        ),
        [
            (
                f"{b['unit_pico'] / 10**12:g}",
                LABEL[b["rule"]],
                f"{float(b['burden_ratio']):.2f}× ({float(b['p025']):.2f}–{float(b['p975']):.2f})",
                *bounds(parity[b["unit_pico"], b["rule"]]),
                f"{b['replicates_with_parity']}/{b['replicates']}",
            )
            for b in data["resampling"]
        ],
    )
    yield table(
        (
            "Single-receipt comparison, 0.25 BTH unit",
            "Invoices covered, lower / higher",
            "Fees / covered principal, lower / higher",
        ),
        [
            (
                f"{r['year']}, "
                + (
                    "common price scale"
                    if r["scale"] == "common"
                    else "dated"
                    if r["strict"]
                    else "diary-day match"
                )
                + (
                    ", no ceiling"
                    if r["cap_pct"] == "none"
                    else f", {r['cap_pct']}% ceiling"
                ),
                pair(r, "paid_share"),
                pair(r, "fee_per_principal"),
            )
            for r in rows
            if r["rule"] == "single"
            and r["alignment_pct"] == 50
            and r["unit_pico"] == UNIT
            and (
                r["cap_pct"] == 10
                or r["year"] == 2025
                and r["strict"]
                and r["scale"] == "balance"
            )
        ],
    )

    yield table(
        (
            "Size unit",
            "One-approval options",
            "Covered payments per 100 buyer-days",
            "Input rings per 100 buyer-days",
            "Gross fees per 100 buyer-days, BTH",
            "Gross BTH per input ring",
        ),
        [
            (
                f"{r['unit_pico'] / 10**12:g}",
                LABEL[r["rule"]],
                f"{float(r['payments_per_100_days']):.1f}",
                f"{float(r['input_rings_per_100_days']):.1f}",
                f"{float(r['gross_fee_bth_per_100_days']):.2f}",
                f"{float(r['gross_fee_bth_per_100_days']) / float(r['input_rings_per_100_days']):.3f}",
            )
            for r in sorted(
                rows, key=lambda r: (-r["unit_pico"], list(LABEL).index(r["rule"]))
            )
            if primary(r)
            and r["alignment_pct"] == 50
            and r["rule"] in ("single", "hidden")
        ],
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_dir", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = analyze(args.source_dir)
    raw = json.dumps(result, indent=2, sort_keys=True, allow_nan=False) + "\n"
    if args.check:
        if raw.encode() != RESULTS.read_bytes():
            raise SystemExit("Checkout results differ from the checked-in aggregate")
        for table in tables(result):
            if table not in REPORT.read_text():
                raise SystemExit("Published checkout table differs from the replay")
    else:
        print(raw, end="")


if __name__ == "__main__":
    main()
