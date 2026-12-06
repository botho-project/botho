"""Plot access and origin attribution under progressively finer public tags."""

import json
from pathlib import Path
import matplotlib.pyplot as plt

folder = Path(__file__).resolve().parents[3] / "docs/research/generated"
rows = json.loads((folder / "ct-mixed-change.json").read_bytes())["scenarios"]
policies = [
    "equal_tags",
    *(f"bands_{n}" for n in (2, 4, 8, 16, 32, 64)),
    "proportional",
]
labels = ["Fixed", "2", "4", "8", "16", "32", "64", "Prop."]
found = {
    r["tags"]: r["independent"]["years"][-1]
    for r in rows
    if (r["rule"], r["supply"], r["unit_pico"]) == ("hidden", "dense", 25_000_000_000)
}
fig, (coverage, shift) = plt.subplots(1, 2, figsize=(9.5, 4.1), layout="constrained")
for g, color, marker, label in zip(
    (0, 1), ("#175c78", "#b4471b"), ("o", "s"), ("100 BTH group", "200 BTH group")
):
    coverage.plot(
        labels,
        [100 * float(found[k]["coverage"][g]) for k in policies],
        color=color,
        marker=marker,
        label=label,
    )
shift.plot(
    labels,
    [100 * float(found[k]["reassigned_share_of_mixed_tags"]) for k in policies],
    color="#514788",
    marker="D",
)
for ax in (coverage, shift):
    ax.set_xlabel("Number of public share bands")
    ax.grid(axis="y", alpha=0.18)
    ax.spines[["top", "right"]].set_visible(False)
coverage.set_title("Purchases covered", loc="left")
coverage.set_ylabel("Percent of purchase attempts")
coverage.set_ylim(74, 87)
coverage.legend(frameon=False, loc="lower left")
shift.set_title("Value assigned to a different origin", loc="left")
shift.set_ylabel("Percent of tagged mixed output value")
shift.set_ylim(-2, 53)
fig.suptitle(
    "Hidden input weights and fast change reuse in the 2025 diary", fontsize=14
)
fig.savefig(folder / "ct-mixed-change.png", dpi=165, bbox_inches="tight")
