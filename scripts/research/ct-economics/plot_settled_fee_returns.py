"""Plot net household purchase fees under the two supplier acceptance rules."""

import argparse
import json

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.ticker import PercentFormatter

from settled_fee_returns import CAPSULE, household_costs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output")
    args = parser.parse_args()
    rows = list(household_costs(json.loads(CAPSULE.read_bytes())))
    fig, axes = plt.subplots(1, 2, figsize=(9.0, 4.4), sharex=True, sharey=True)
    names = [
        "Fixed equal",
        "Proportional",
        "Older only",
        "Newer only",
        "Background",
        "Flat size fee",
    ]
    for ax, dest, title in zip(
        axes,
        ("retain", "background"),
        ("Supplier accepts the receipt's tags", "Supplier requires background funds"),
    ):
        ax.set_title(title, fontsize=11, loc="left", pad=12)
        for y, (_, _, rates, _, _) in enumerate(r for r in rows if r[0] == dest):
            first, second = (float(n) * 100 for n in rates)
            ax.plot([first, second], [y, y], color="#a5abb3", lw=2, zorder=2)
            ax.plot(
                first, y, "o", color="#2166ac", label="51 BTH buyer" if y == 0 else None
            )
            ax.plot(
                second,
                y,
                "D",
                color="#b35806",
                label="98.293842 BTH buyer" if y == 0 else None,
            )
        ax.xaxis.set_major_formatter(PercentFormatter(100, 0))
        ax.set_xticks([0, 2, 4, 6, 8, 10])
        ax.set_xlim(-0.25, 10.75)
        ax.set_yticks(range(len(names)), labels=names)
        ax.grid(axis="x", color="#e7e9ec", lw=0.8)
        ax.tick_params(length=0, pad=6, labelsize=9)
        for side in ("top", "left", "right"):
            ax.spines[side].set_visible(False)
        ax.spines["bottom"].set_color("#bfc5cc")
    axes[0].invert_yaxis()
    fig.suptitle(
        "Net fees as a share of the buyer's opening balance",
        x=0.035,
        ha="left",
        fontsize=15,
    )
    fig.legend(
        *axes[0].get_legend_handles_labels(), loc="lower center", ncol=2, frameon=False
    )
    fig.subplots_adjust(left=0.16, right=0.98, top=0.80, bottom=0.18, wspace=0.12)
    fig.savefig(args.output, dpi=160, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
