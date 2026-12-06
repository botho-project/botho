"""Plot single-receipt checkout access and the incidence of fees as change becomes available."""

import json
import sys
import matplotlib

matplotlib.use("Agg")
from matplotlib import pyplot as plt
from matplotlib.ticker import PercentFormatter
from change_reuse import RESULT


def main():
    rows = {
        r["wait"]: r
        for r in json.loads(RESULT.read_bytes())["scenarios"]
        if r["year"] == 2025
        and r["unit_pico"] == 25_000_000_000
        and r["newer_change_reward"]
    }
    fig, (access, burden) = plt.subplots(
        1, 2, figsize=(10.2, 4.15), layout="constrained"
    )
    order = ["closed", "both_720", "both_180", "dense"]
    for g, mark, color in [("lower", "o", "#365b85"), ("higher", "s", "#b25934")]:
        y = [
            100 * float(rows[k]["assignments"]["50"][g + "_paid_share"]) for k in order
        ]
        access.plot(
            range(4),
            y,
            marker=mark,
            lw=2.3,
            color=color,
            label=("100" if g == "lower" else "200") + " BTH balance",
        )
        for x, v in enumerate(y):
            access.annotate(
                f"{v:.1f}%",
                (x, v),
                xytext=(0, 9 if g == "lower" else -16),
                textcoords="offset points",
                ha="center",
                color=color,
                fontsize=9,
            )
    access.set_title("Purchases within the fee ceiling", loc="left", fontsize=12)
    access.set_ylabel("Share of purchases")
    access.set_ylim(0, 100)
    access.set_xlim(-0.28, 3.28)
    access.set_xticks(range(4), ["Next day", "61 min", "16 min", "1 min"])
    access.set_xlabel("Earliest reported gap for using change")
    access.yaxis.set_major_formatter(PercentFormatter(100, 0))
    access.legend(frameon=False, loc="lower left")

    for k, c, label in [
        ("closed", "#776580", "Next day"),
        ("both_180", "#427da4", "16 min"),
        ("dense", "#268064", "1 min"),
    ]:
        p = rows[k]["assignments"]

        def fees(g):
            a, b = [float(p[x][g + "_fee_per_balance_day"]) for x in ("0", "100")]
            return [(a * (100 - i) + b * i) / 100 for i in range(101)]

        y = [low / high for low, high in zip(fees("lower"), fees("higher"))]
        burden.plot(range(101), y, color=c, lw=2, label=label)
        crossing = rows[k]["parity"].get("alignment_pct")
        if crossing:
            burden.scatter(float(crossing), 1, color=c, s=30, zorder=4)
    burden.axhline(1, ls="--", lw=1, color="#68727a")
    burden.set_title("Lower / higher fee burden", loc="left", fontsize=12)
    burden.set_ylabel("Ratio of fees per balance per buyer-day")
    burden.set_xlabel("Chance the higher group holds the larger older receipt")
    burden.set_xlim(0, 100)
    burden.xaxis.set_major_formatter(PercentFormatter(100, 0))
    burden.legend(frameon=False, loc="upper left")
    for ax in (access, burden):
        ax.spines[["top", "right"]].set_visible(False)
        ax.grid(axis="y", color="#e2e6eb", lw=0.7)
        ax.set_axisbelow(True)
    fig.savefig(sys.argv[1], dpi=160, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
