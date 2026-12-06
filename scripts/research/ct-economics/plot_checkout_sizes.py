"""Draw the purchase-coverage comparison from the aggregate checkout results."""

import argparse
import json
import matplotlib

matplotlib.use("Agg")
from matplotlib import pyplot as plt
from matplotlib.ticker import PercentFormatter
from checkout_size_report import RESULTS


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output")
    args = parser.parse_args()
    rows = json.loads(RESULTS.read_bytes())["scenarios"]
    rows = {
        (r["unit_pico"], r["rule"]): r
        for r in rows
        if r["year"] == 2025
        and r["strict"]
        and r["alignment_pct"] == 50
        and r["scale"] == "balance"
        and r["cap_pct"] == 10
    }
    units = (250_000_000_000, 125_000_000_000, 25_000_000_000)
    fig, axes = plt.subplots(1, 2, figsize=(8.6, 4.3), sharey=True)
    for ax, group, label in zip(
        axes,
        ("lower", "higher"),
        ("100 BTH opening balance", "200 BTH opening balance"),
    ):
        for rule, name, color, marker in (
            ("single", "Single receipt", "#25436b", "o"),
            ("hidden", "Single or hidden-weight mixed", "#b45528", "s"),
        ):
            y = [float(rows[u, rule][group + "_paid_share"]) for u in units]
            ax.plot(range(3), y, color=color, marker=marker, lw=2.3, ms=6, label=name)
        ax.set_title(label, loc="left", fontsize=12)
        ax.set_xticks(range(3), ["0.25", "0.125", "0.025"])
        ax.set_xlim(-0.18, 2.18)
        ax.set_ylim(0, 1)
        ax.set_xlabel("Size charge per unit (BTH)")
        ax.spines[["top", "right"]].set_visible(False)
        ax.yaxis.set_major_formatter(PercentFormatter(1, 0))
        ax.grid(axis="y", color="#dfe4e9", linewidth=0.7)
    axes[0].set_ylabel("Purchases within a 10% fee ceiling")
    axes[0].legend(frameon=False, loc="upper left", fontsize=8.5)
    fig.tight_layout(pad=1.4)
    fig.savefig(args.output, dpi=160, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
