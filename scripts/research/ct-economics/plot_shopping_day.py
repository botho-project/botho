"""Plot modeled purchase coverage and fee burden for the two-receipt shopping day."""

import json
import sys
import matplotlib

matplotlib.use("Agg")
from matplotlib import pyplot as plt
from matplotlib.ticker import PercentFormatter
from shopping_day import RESULT


def main():
    rows = {
        r["unit_pico"]: r
        for r in json.loads(RESULT.read_bytes())["scenarios"]
        if r["year"] == 2025 and r["rule"] == "single"
    }
    fig, (access, burden) = plt.subplots(1, 2, figsize=(10, 4.2), layout="constrained")
    color = ("#385b85", "#af4b22")
    row = rows[25_000_000_000]["assignments"]["50"]
    for g, label, c in zip(
        ("lower", "higher"), ("100 BTH balance", "200 BTH balance"), color
    ):
        vals = [
            float(row[g + k]) * 100
            for k in ("_fresh_share", "_paid_share", "_planning_bound")
        ]
        access.plot(range(3), vals, marker="o", lw=2.3, color=c, label=label)
        for i, v in enumerate(vals):
            access.annotate(
                f"{v:.1f}%",
                (i, v),
                xytext=(0, 8 if g == "lower" else -14),
                textcoords="offset points",
                ha="center",
                color=c,
                fontsize=9,
            )
    access.set_title("Purchases within the 10% fee ceiling", loc="left", fontsize=12)
    access.set_ylabel("Covered purchases")
    access.set_xticks(
        range(3),
        [
            "Fresh receipts\nper purchase",
            "Same receipts\nfor the day",
            "Best possible\nfor the day",
        ],
    )
    access.set_xlim(-0.25, 2.25)
    access.set_ylim(0, 100)
    access.yaxis.set_major_formatter(PercentFormatter(100, 0))
    access.legend(frameon=False, loc="lower left", fontsize=9)
    access.set_xlabel("0.025 BTH unit, independent receipt assignment")

    for unit, c in zip((250_000_000_000, 25_000_000_000), ("#5f5875", "#277767")):
        cases = rows[unit]["assignments"]

        def rates(g):
            a, b = [float(cases[p][g + "_fee_per_balance_day"]) for p in ("0", "100")]
            return [((100 - x) * a + x * b) / 100 for x in range(101)]

        ratios = [a / b for a, b in zip(rates("lower"), rates("higher"))]
        burden.plot(
            range(101), ratios, color=c, lw=2.3, label=f"{unit / 10**12:g} BTH per unit"
        )
        burden.scatter(50, ratios[50], s=28, color=c)
        burden.annotate(
            f"{ratios[50]:.2f}×",
            (50, ratios[50]),
            xytext=(0, 10),
            ha="center",
            textcoords="offset points",
            color=c,
            fontsize=9,
        )
    burden.axhline(1, color="#647078", lw=1, ls="--")
    burden.set_title("Lower / higher fee burden per buyer-day", loc="left", fontsize=12)
    burden.set_ylabel("Ratio of fees per unit of opening balance")
    burden.set_xlabel("Chance the higher group holds the larger older receipt")
    burden.xaxis.set_major_formatter(PercentFormatter(100, 0))
    burden.set_xlim(0, 100)
    burden.set_ylim(0.8, 2.2)
    burden.legend(frameon=False, loc="upper left", fontsize=9)
    for ax in (access, burden):
        ax.spines[["top", "right"]].set_visible(False)
        ax.grid(axis="y", color="#dfe4e9", lw=0.7)
        ax.set_axisbelow(True)
    fig.savefig(sys.argv[1], dpi=160, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
