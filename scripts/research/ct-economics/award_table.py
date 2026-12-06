"""Render the adoption table from integer award amounts and household thresholds."""

from itertools import groupby
from statistics import median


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


def wallet_table(results):
    lines = [
        "| Grant route | Confidential senders (of 64) | Net fees / gross fees, confidential senders | Net fees / gross fees, native senders | Ordinary payment outputs linked to awards | Recorded payments needing a different award input |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]

    def ratio(rows, group):
        if not rows[0][group]["gross_fees"]:
            return "—"
        return (
            span([100 * r[group]["net_fees"] / r[group]["gross_fees"] for r in rows], 1)
            + "%"
        )

    for (private, size), rows in groupby(
        results["runs"],
        key=lambda r: (r["confidential_grants"], r["confidential_wallets"]),
    ):
        rows = list(rows)
        links = [
            sum(
                r[g]["linked_roots"][k]
                for g in ("adopters", "others")
                for k in ("recipient", "sender_change")
            )
            for r in rows
        ]
        revised = [
            sum(
                r[g]["transactions_with_changed_award_inputs"]
                for g in ("adopters", "others")
            )
            for r in rows
        ]
        lines.append(
            f"| {'Confidential' if private else 'Native'} | {size} | {ratio(rows, 'adopters')} | "
            f"{ratio(rows, 'others')} | {span(links)} | {span(revised)} |"
        )
    return "\n".join(lines)


def wallet_switch_table(results):
    lines = [
        "| Grant route | Wallets paying more net after switching | Median increase in net fees (BTH) | Increase as % of own gross fees, median (range) | Median decrease in linked ordinary outputs owned by switcher |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for private, rows in groupby(
        results["individual_switches"], key=lambda r: r["confidential_grants"]
    ):
        rows = list(rows)
        differences = [
            sum(r["before"]["awards"].values()) - sum(r["after"]["awards"].values())
            for r in rows
        ]
        percentages = [
            100 * amount / r["gross_fees"]
            for amount, r in zip(differences, rows, strict=True)
        ]
        fewer_links = [
            r["before"]["linked_ordinary_roots"] - r["after"]["linked_ordinary_roots"]
            for r in rows
        ]
        lines.append(
            f"| {'Confidential' if private else 'Native'} | {sum(x > 0 for x in differences)} / {len(rows)} | "
            f"{median(differences) / 1e12:.5f} | {median(percentages):.1f}% ({span(percentages, 1)}%) | "
            f"{median(fewer_links):g} |"
        )
    return "\n".join(lines)
