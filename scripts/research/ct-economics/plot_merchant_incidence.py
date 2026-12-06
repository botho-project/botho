"""Plot who pays across the three transfers in the 1 BTH plus 50 BTH portfolio."""

import argparse
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from merchant_incidence import BTH, LATER, cost, read, validate


def plot(csv, checkout, result):
    data = validate(read(csv), checkout)
    groups = [
        ("older_only", "Older epoch only"),
        ("equal_tags", "Equal tags"),
        ("proportional", "Proportional tags"),
        ("newer_only", "Newer epoch only"),
        ("background", "Background"),
    ]
    fig, ax = plt.subplots(figsize=(8.5, 3.9))
    for y, (p, _) in enumerate(groups):
        row = data[BTH, p, "hidden", 45 * BTH, LATER, "same_tags", "background"]
        left = 0
        for key, label, color in [
            ("checkout_quote_pico", "Buyer at checkout", "#22566a"),
            ("merchant_fee", "Merchant forwarding sale", "#bb593a"),
            ("buyer_fee", "Buyer forwarding change", "#d7ae4c"),
        ]:
            amount = row[key] / BTH
            ax.barh(
                y,
                amount,
                left=left,
                color=color,
                height=0.51,
                label=label if y == 0 else None,
            )
            left += amount
        ax.annotate(
            f"{cost(row) / BTH:.3f}",
            (left, y),
            (5, 0),
            textcoords="offset points",
            va="center",
            fontsize=9,
        )
    ax.set_yticks(range(len(groups)), [label for _, label in groups])
    ax.invert_yaxis()
    ax.set(xlim=(0, 6.6), xlabel="Fees across the three transfers (BTH)")
    ax.set_title(
        "Who pays to move a 45 BTH sale and its change into background funds?",
        fontsize=13,
        pad=13,
    )
    ax.tick_params(axis="y", length=0, pad=6)
    ax.spines[["top", "left", "right"]].set_visible(False)
    ax.set_axisbelow(True)
    ax.grid(axis="x", color="#d5dadc", lw=0.7)
    ax.legend(
        frameon=False,
        loc="upper center",
        ncol=3,
        bbox_to_anchor=(0.48, -0.19),
        fontsize=8.5,
    )
    fig.tight_layout()
    fig.savefig(result, dpi=165, bbox_inches="tight")
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("csv", "checkout", "png"):
        parser.add_argument(field, type=Path)
    args = parser.parse_args()
    plot(args.csv, args.checkout, args.png)
