"""Render the adoption table from integer award amounts and household thresholds."""

from itertools import groupby


def span(values, digits=0):
    lo, hi = min(values), max(values)
    ends = [f"{x:.{digits}f}" for x in (lo, hi)]
    return ends[0] if ends[0] == ends[1] else "–".join(ends)


def table(results):
    lines = [
        "| Payments routed confidentially | Paid BTH going to native payment families | Same share in final 720 blocks | Original mature payment outputs publicly linked to awards | Cases reaching parity out of 36, full run / final 720 blocks |",
        "|---:|---:|---:|---:|---:|",
    ]
    for pct, rows in groupby(results["runs"], key=lambda r: r["percent"]):
        group = list(rows)

        def paid_share(period):
            return span(
                [
                    100 * r[period].get("payment_pico", 0) / r[period]["payout"]
                    for r in group
                ],
                1,
            )

        links = span(
            [
                100 * r["linked_payment_outputs"] / r["original_payment_outputs_mature"]
                for r in group
            ],
            1,
        )
        possible = span([r["parity_total"]["possible"] for r in group])
        late = span([r["parity_last_720"]["possible"] for r in group])
        lines.append(
            f"| {pct}% | {paid_share('total')}% | {paid_share('last_720')}% | "
            f"{links}% | {possible} / {late} |"
        )
    return "\n".join(lines)


def reference_table(results):
    lines = [
        "| 2025 invoice source | Fee calculation | Invoices cleared by smaller wallet | Wallet-size guesses correct | Share of payment-family awards needed by smaller wallets, full run | Share needed, final 720 blocks |",
        "|---|---|---:|---:|---:|---:|",
    ]
    for case in results["reference_2025"]:
        rule = {
            "wealth_curve": "Average wealth first",
            "wealth_factors": "Average fee factors",
        }[case["rule"]]

        def shares(period):
            return span([float(x) * 100 for x in case[period]], 1)

        lines.append(
            f"| {case['invoices'].capitalize()} | {rule} | "
            f"{float(case['coverage'][0]) * 100:.1f}% | "
            f"{float(case['classifier']) * 100:.1f}% | "
            f"{shares('total')}% | {shares('last_720')}% |"
        )
    return "\n".join(lines)
