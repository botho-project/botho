"""Plot the parity threshold for different frequencies of the same 45 BTH purchase."""

import argparse
from fractions import Fraction as F
import json

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.ticker import PercentFormatter

from diary_incidence import (
    ACTIVITY,
    PRIMARY,
    SURVEY,
    assignment,
    incidence,
    prices,
    scenario,
)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("output")
    args = ap.parse_args()
    data = json.loads(SURVEY.read_bytes())
    cost = prices()["background", "background"]
    fig, ax = plt.subplots(figsize=(8.4, 4.7))
    for label, color, activity in (
        ("1% of recorded payments qualify", "#007972", ACTIVITY[0]),
        ("All recorded payments qualify", "#ac4c1a", ACTIVITY[2]),
        ("Both buyers always shop", "#525a6b", None),
    ):
        rates, k = (
            scenario("2025", 1000, PRIMARY, activity, "double", data)
            if activity
            else ((F(1), F(1)), F(2))
        )
        rev, straight = (assignment(cost, rates, a) for a in (False, True))
        qs = [F(i, 200) for i in range(100, 201)]
        ratios = []
        for q in qs:
            a, b = (low * (1 - q) + high * q for low, high in zip(rev, straight))
            ratios.append(float(k * a / b))
        (line,) = ax.plot(
            [float(q) for q in qs],
            ratios,
            label=label,
            color=color,
            linestyle="-" if activity else "--",
            linewidth=2.3,
        )
        parity, _ = incidence(cost, rates, k)
        ax.plot(float(parity), 1, marker="o", color=line.get_color(), markersize=6)
    ax.axhline(1, color="#707780", linewidth=0.9, zorder=0)
    ax.text(0.505, 1.023, "Equal fee burden", fontsize=9, color="#545961")
    ax.xaxis.set_major_formatter(PercentFormatter(1, 0))
    ax.set_xlim(0.5, 1.0)
    ax.set_ylim(0.64, 2.12)
    ax.set_xlabel(
        "Pairs where the larger-balance household holds the larger receipt", labelpad=9
    )
    ax.set_ylabel("Smaller / larger household’s net fee rate", labelpad=8)
    ax.set_title(
        "How often must funding sources track balances?",
        loc="left",
        fontsize=15,
        pad=12,
    )
    ax.spines[["top", "right"]].set_visible(False)
    ax.grid(axis="y", color="#e7e9ec", lw=0.7)
    ax.legend(frameon=False, loc="upper right", fontsize=9)
    fig.tight_layout()
    fig.savefig(args.output, dpi=160, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
