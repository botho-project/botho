"""Price balance-blind fee returns against the observed award budget."""

import argparse
import csv
from collections import defaultdict
from decimal import Decimal
from fractions import Fraction
import gzip
from io import StringIO
from math import comb
import json

from award_adoption import DATA, FIXTURE, load_trace
from award_owners import OWNERS, RESULT
from fee_return_cashflow import cashflow, historical_budgets

INCIDENCE = {
    "verification": "ct-verification-incidence.json",
    "cache": "ct-closed-issuance-incidence.json",
}
CSV = DATA / "ct-fee-return-budget.csv"
SETTINGS = DATA / "ct-fee-return-settings.csv"
TRACE = DATA / "ct-fee-return-cashflow.json"
REPORT = DATA.parent / "ct-fee-return-budget.md"


def decimal(value, digits=9):
    if value is None:
        return ""
    return f"{Decimal(value.numerator) / Decimal(value.denominator):.{digits}f}"


def required_budget(small_fees, small_weight):
    """Both groups pay one in total. Small wallets hold half as much each."""
    gap = 3 * small_fees - 1
    if gap <= 0:
        return Fraction(0)
    improvement = 3 * small_weight - 1
    return gap / improvement if improvement > 0 else None


def replacement(small_fees, small_weight, household_budget, network_budget):
    """Fraction of all awards redirected. Existing smaller-wallet labels are random within route."""
    gap = 3 * small_fees - 1
    initial = household_budget / 2
    full = network_budget * (3 * small_weight - 1)
    if initial >= gap:
        return Fraction(0)
    return (gap - initial) / (full - initial) if full >= gap else None


def restrict_interval(interval, start, end):
    """Keep shares x in the interval for which (1-x) * start + x * end >= 0."""
    lo, hi = interval
    if start == end:
        return (lo, hi) if start >= 0 else (Fraction(1), Fraction(0))
    cross = -start / (end - start)
    if end > start:
        lo = max(lo, cross)
    else:
        hi = min(hi, cross)
    return lo, hi


def feasible_interval(s, q, network, worst):
    # Three separate extrema cover every assignment because the retained
    # fraction of historical awards is always nonnegative.
    gap, most_small, most_large = worst
    interval = restrict_interval(
        (Fraction(0), Fraction(1)),
        gap - (3 * s - 1),
        network * (3 * q - 1) - (3 * s - 1),
    )
    interval = restrict_interval(interval, s - most_small, s - network * q)
    return restrict_interval(interval, 1 - s - most_large, 1 - s - network * (1 - q))


def count_accuracy(train, holdout, attempts):
    """Balanced accuracy given a linked payout disclosing only the successful count."""
    totals = [Fraction(0), Fraction(0)]
    for paid in range(attempts + 1):

        def likelihood(rate):
            return rate**paid * (1 - rate) ** (attempts - paid)

        # The binomial coefficient cancels between labels at training time.
        guess = int(likelihood(train[1]) > likelihood(train[0]))
        totals[guess] += comb(attempts, paid) * likelihood(holdout[guess])
    return sum(totals) / 2


def claim_counts(years):
    first, second, holdout = [list(map(Fraction, row["coverage"])) for row in years]
    train = [(a + b) / 2 for a, b in zip(first, second, strict=True)]
    return {
        f"claim_count_{n}_balanced_2025": decimal(count_accuracy(train, holdout, n))
        for n in (1, 7, 30)
    }


def fixed_settings(groups):
    settings = []
    for (rule, policy, schedule, unit), samples in sorted(groups.items()):
        dimensions = {
            (r["invoices"], r["year"], r["miss_percent"]) for _, _, r in samples
        }
        assert len(dimensions) == len(samples) == 30
        lo = max(s[0] for s in samples)
        hi = min(s[1] for s in samples)
        current = [r for *_, r in samples if r["year"] == 2025]
        settings.append(
            dict(
                rule=rule,
                policy=policy,
                schedule=schedule,
                unit_pico=unit,
                feasible=int(lo <= hi),
                min_award_fraction_to_replace=decimal(lo) if lo <= hi else "",
                max_award_fraction_to_replace=decimal(hi) if lo <= hi else "",
                worst_fee_tag_balanced_2025=max(
                    r["fee_tag_balanced_2025"] for r in current
                ),
                worst_claim_count_30_balanced_2025=max(
                    r["claim_count_30_balanced_2025"] for r in current
                ),
                worst_coverage_2025=min(
                    min(r["coverage_small"], r["coverage_large"]) for r in current
                ),
            )
        )
    return settings


def comparisons(network, budgets, worst):
    rows = []
    groups = defaultdict(list)
    for source, filename in INCIDENCE.items():
        dataset = json.loads((DATA / filename).read_bytes())
        assert dataset["years"] == [2023, 2024, 2025]
        for case in dataset["scenarios"]:
            count_scores = claim_counts(case["years"])
            for year, annual in zip(dataset["years"], case["years"], strict=True):
                small, large = [
                    sum(map(Fraction, fees.values()))
                    for fees in annual["fee_bps_of_opening_per_day"]
                ]
                s = small / (small + 2 * large)
                csmall, clarge = map(Fraction, annual["coverage"])
                # Both groups are offered identical invoices with identical attendance weights.
                for policy, q in (
                    ("wallet", Fraction(1, 2)),
                    ("purchase", csmall / (csmall + clarge)),
                    ("fees", s),
                ):
                    needed = required_budget(s, q)
                    row = dict(
                        source=source,
                        invoices=case["invoices"],
                        rule=case["rule"],
                        schedule=case["schedule"],
                        unit_pico=case["unit_pico"],
                        miss_percent=case.get("miss_percent", ""),
                        year=year,
                        policy=policy,
                        coverage_small=decimal(csmall),
                        coverage_large=decimal(clarge),
                        fee_tag_balanced_2025=case["fee_tag_recall"]["balanced"],
                        small_gross_share=decimal(s),
                        small_return_share=decimal(q),
                        gross_fraction_needed=decimal(needed),
                        fits_network=int(needed is not None and needed <= network),
                    )
                    for metric, score in count_scores.items():
                        row[metric] = ""
                        if year == 2025 and policy == "purchase":
                            row[metric] = score
                        if year == 2025 and policy == "wallet":
                            row[metric] = decimal(Fraction(1, 2))
                    for grants, household in budgets.items():
                        row[f"fits_{grants}_household_of_32"] = sum(
                            needed is not None and needed <= h for h in household
                        )
                        # Replacement changes monotonically over this interval because
                        # initial contribution is h/2 and the end point is fixed.
                        for endpoint, h in (
                            ("least", max(household)),
                            ("most", min(household)),
                        ):
                            row[f"{grants}_award_fraction_to_replace_{endpoint}"] = (
                                decimal(replacement(s, q, h, network))
                            )
                    rows.append(row)
                    if source == "cache":
                        key = case["rule"], policy, case["schedule"], case["unit_pico"]
                        groups[key].append(
                            (*feasible_interval(s, q, network, worst), row)
                        )
    return rows, fixed_settings(groups)


def study():
    with gzip.open(OWNERS, "rt") as src:
        trace = cashflow(load_trace(FIXTURE), json.load(src))
    network, budgets, worst = historical_budgets(trace, json.loads(RESULT.read_bytes()))
    trace["historical_wallet_fraction_of_all_fees"] = {
        k: [decimal(min(v)), decimal(max(v))] for k, v in budgets.items()
    }
    rows, settings = comparisons(network, budgets, worst)
    return trace, rows, settings


def render_csv(rows):
    out = StringIO()
    writer = csv.DictWriter(out, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    return out.getvalue()


def summary_table(rows):
    lines = [
        "| Pricing study | Annual comparisons | Equal per wallet, fits all-network award budget | Equal per purchase, fits all-network award budget | Proportional to fees paid, fits all-network award budget |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for source, label in (
        ("verification", "Certified verification prices"),
        ("cache", "Closed-epoch cache prices"),
    ):
        sample = [r for r in rows if r["source"] == source]
        totals = [
            sum(r["fits_network"] for r in sample if r["policy"] == policy)
            for policy in ("wallet", "purchase", "fees")
        ]
        lines.append(
            f"| {label} | {len(sample) // 3} | {totals[0]} | {totals[1]} | {totals[2]} |"
        )
    return "\n".join(lines)


def reference_table(rows):
    table = [
        "| Fresh lookups | Purchases paid, 100 / 200 BTH | Fee/tag balanced accuracy | Count alone, 30 attempts | Equal per wallet | Equal per purchase | Awards replaced, per purchase |",
        "| ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]

    def pct(x):
        return f"{100 * Decimal(x):.2f}%"

    for miss in (0, 25, 100):
        case = {
            r["policy"]: r
            for r in rows
            if r["source"] == "cache"
            and r["year"] == 2025
            and r["rule"] == "wealth_factors"
            and r["unit_pico"] == 25_000_000_000
            and r["schedule"] == "ledger_linux_high"
            and r["invoices"] == "lower"
            and r["miss_percent"] == miss
        }
        r = case["purchase"]
        shift = "–".join(
            pct(r[f"native_award_fraction_to_replace_{end}"])
            for end in ("least", "most")
        )
        table.append(
            f"| {miss}% | {pct(r['coverage_small'])} / {pct(r['coverage_large'])} | "
            f"{pct(r['fee_tag_balanced_2025'])} | {pct(r['claim_count_30_balanced_2025'])} | "
            f"{pct(case['wallet']['gross_fraction_needed'])} | "
            f"{pct(r['gross_fraction_needed'])} | {shift} |"
        )
    return "\n".join(table)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--write", action="store_true")
    modes.add_argument("--check", action="store_true")
    args = parser.parse_args()
    trace, rows, settings = study()
    outputs = {
        CSV: render_csv(rows),
        SETTINGS: render_csv(settings),
        TRACE: json.dumps(trace, indent=2) + "\n",
    }
    for path, content in outputs.items():
        if args.write:
            path.write_text(content)
        elif path.read_text() != content:
            raise SystemExit(f"Published {path.name} differs")
    table = reference_table(rows)
    if args.check:
        report = REPORT.read_text()
        for expected in (table, summary_table(rows)):
            if "\n" + expected + "\n" not in report:
                raise SystemExit("Published fee-return table differs")
    print(table)


if __name__ == "__main__":
    main()
