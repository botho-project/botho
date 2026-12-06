"""Plot gross invoice fees and source-amount disclosure for the shared payment ring."""

import argparse
import json
from collections import Counter
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

from invoice_access import BTH, checked, entropy


def plot(fixture, csv, output):
    rings = json.loads(fixture.read_text())
    quotes = checked(csv, rings)
    prior = {
        int(amount): count
        for amount, count in rings["sharedPaymentRingValueCounts"].items()
    }
    policies = [
        ("older_only", "Older epoch only"),
        ("equal_tags", "Fixed equal tags"),
        ("proportional", "Proportional tags"),
        ("newer_only", "Newer epoch only"),
        ("background", "Background"),
    ]
    fig, (left, right) = plt.subplots(
        1, 2, figsize=(9.4, 3.9), sharey=True, gridspec_kw={"width_ratios": [1.13, 1]}
    )
    for i, (policy, _) in enumerate(policies):
        fees, public = Counter(), Counter()
        for amount, count in prior.items():
            row = quotes[amount, policy, "hidden"]
            fee = row["input_total_fee"]
            fees[fee] += count
            public[fee, row["old_ppm"], row["new_ppm"]] += count
        mean = sum(fee * n for fee, n in fees.items()) / (sum(fees.values()) * BTH)
        left.hlines(i, 0, mean, color="#9bb8c7", linewidth=2)
        left.scatter(mean, i, s=41, color="#14516b", zorder=3)
        left.annotate(
            f"{mean:.3f}",
            (mean, i),
            (7, 0),
            textcoords="offset points",
            va="center",
            fontsize=9,
        )
        base, all_fields = entropy(fees), entropy(public)
        right.hlines(i, base, all_fields, color="#72818b", linewidth=2)
        right.scatter(
            all_fields,
            i,
            s=62,
            color="#a4432d",
            marker="D",
            zorder=3,
            label="Fee and tags" if i == 0 else None,
        )
        right.scatter(
            base,
            i,
            s=23,
            edgecolor="#1e4259",
            facecolor="white",
            zorder=4,
            label="Fee alone" if i == 0 else None,
        )
    left.set_yticks(range(len(policies)), [name for _, name in policies])
    left.invert_yaxis()
    left.set(xlim=(-0.12, 5.8), xlabel="Mean fee (BTH)")
    right.set(
        xlim=(-0.07, 1.57),
        xticks=[0, 0.5, 1, 1.5],
        xlabel="Information about the older input (bits)",
    )
    for ax in (left, right):
        ax.spines[["top", "right", "left"]].set_visible(False)
        ax.tick_params(axis="y", length=0, pad=7)
        ax.grid(axis="x", color="#d9dee1", lw=0.7)
        ax.set_axisbelow(True)
    right.legend(
        loc="upper center",
        bbox_to_anchor=(0.52, -0.28),
        ncol=2,
        frameon=False,
        fontsize=9,
    )
    fig.suptitle(
        "The same 45 BTH invoice under five output tag policies", fontsize=15, y=0.96
    )
    fig.subplots_adjust(left=0.19, right=0.98, top=0.81, bottom=0.25, wspace=0.15)
    fig.savefig(output, dpi=170, bbox_inches="tight")
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("rings", "prices", "png"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    plot(args.rings, args.prices, args.png)
