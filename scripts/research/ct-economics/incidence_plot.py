"""Render the research figure from the measured summary."""
import json
import sys
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

data = json.loads(Path(sys.argv[1]).read_text())
fig, (fees, flows) = plt.subplots(1, 2, figsize=(11, 4.2), layout="constrained")
colors = ["#17645d", "#8e4825"]
spending = data["spending"]["250000000000"]
for i, (key, label) in enumerate([("lower", "100 BTH household"), ("higher", "1,000 BTH household")]):
    heights = [spending[s][key]["fee_pct_of_payment"] for s in ("equal_ticket", "equal_fraction")]
    bars = fees.bar([j + (i - 0.5) * .33 for j in range(2)], heights, .32, label=label, color=colors[i])
    fees.bar_label(bars, fmt="%.1f%%", padding=2, fontsize=9)
fees.set(xticks=[0, 1], xticklabels=["Both spend 5 BTH", "Both spend 5% of wealth"],
         ylabel="Fee as a share of the purchase (%)", ylim=(0, 32),
         title="Who pays more depends on purchase size")
fees.legend(frameon=False, fontsize=9)
for i, (mode, label) in enumerate([("equal_volume", "Each exchanges 10 BTH"),
                                   ("equal_turnover", "Each exchanges 10% of wealth")]):
    series = data["circulation"][mode]
    weeks = list(map(int, series))
    points = [series[str(w)]["hidden_factors"] for w in weeks]
    flows.plot(weeks, [p["mean_gap_pp"] for p in points], marker=("o", "s")[i],
               color=colors[i], label=label, lw=2, ms=4)
    flows.fill_between(weeks, [p["seed_min_pp"] for p in points], [p["seed_max_pp"] for p in points],
                       color=colors[i], alpha=.15, linewidth=0)
flows.axhline(0, color="0.4", lw=1)
flows.set(xlabel="Weekly exchange rounds", ylabel="Higher minus lower fee rate (percentage points)",
          xticks=[0, 13, 26, 39, 52], title="Circulation weakens the link to owner wealth")
flows.legend(frameon=False, fontsize=9)
for ax in (fees, flows):
    ax.spines[["top", "right"]].set_visible(False)
    ax.tick_params(labelsize=9)
    ax.grid(axis="y", color="0.88", linewidth=.6)
    ax.set_axisbelow(True)
fig.savefig(sys.argv[2], dpi=160)
