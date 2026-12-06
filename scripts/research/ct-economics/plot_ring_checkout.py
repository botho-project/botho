"""Plot ring availability and paired fee-rule effects from the checkout study."""

import argparse
import json
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt


def plot(result, destination):
    fig, (ages, effects) = plt.subplots(
        1, 2, figsize=(10.4, 3.8), layout="constrained", width_ratios=(1.2, 1)
    )
    for share, color, style in (
        (90, "#21656d", "-"),
        (50, "#a05326", "--"),
        (10, "#625389", ":"),
    ):
        series = [
            row
            for row in result["newer_availability"]
            if 100 - row["older_percent"] == share
        ]
        ages.step(
            [row["newer_age"] for row in series],
            [100 * float(row["funded"]) for row in series],
            where="post",
            color=color,
            ls=style,
            lw=2.5,
            label=f"{share}%",
        )
    ages.set(
        title="Can the newer receipt form a ring?",
        xlabel="Age of receipt (blocks)",
        ylabel="Chance of a usable ring (%)",
        xlim=(10, 180),
        ylim=(-3, 104),
        xticks=[10, 40, 60, 100, 140, 180],
    )
    ages.legend(title="Newer-origin traffic", loc="lower right", frameon=False)

    paired = result["paired_2025"]["average_factors_minus_curve_of_average"]
    labels = [
        ("lower_coverage", "Lower-balance\npurchases covered"),
        ("higher_coverage", "Higher-balance\npurchases covered"),
        ("classifier_advantage", "Public classifier\nadvantage"),
    ]
    effects.axvline(0, color="#848b8c", lw=1)
    for y, (key, _) in enumerate(labels):
        low, point, high = (
            100 * float(paired[key][k]) for k in ("p025", "point", "p975")
        )
        effects.errorbar(
            point,
            y,
            xerr=[[point - low], [high - point]],
            color="#21656d",
            fmt="o",
            capsize=4,
            lw=2,
            ms=6,
        )
    effects.set(
        title="Effect of averaging individual factors",
        yticks=range(len(labels)),
        yticklabels=[label for _, label in labels],
        ylim=(2.7, -0.7),
        xlabel="Change (percentage points)",
        xticks=[-2, 0, 2, 4, 6, 8, 10],
        xlim=(-3, 11),
    )
    for ax in (ages, effects):
        ax.title.set_fontsize(12)
        ax.title.set_fontweight("bold")
        ax.title.set_ha("left")
        ax.title.set_x(0)
        ax.spines[["right", "top"]].set_visible(False)
        ax.set_axisbelow(True)
    ages.grid(axis="y", alpha=0.2)
    effects.grid(axis="x", alpha=0.2)
    fig.savefig(destination, dpi=165)
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("result", type=Path)
    parser.add_argument("png", type=Path)
    args = parser.parse_args()
    plot(json.loads(args.result.read_text()), args.png)
