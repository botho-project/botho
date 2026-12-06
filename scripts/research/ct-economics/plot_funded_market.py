"""Plot the first two purchase rounds under paired larger-wallet fee ceilings."""
import sys
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

from funded_market_tables import CAP, UNITS, load


rows = [r for r in load(Path(sys.argv[1])) if r["unit_pico"] == UNITS[-1]
        and r["inventory"] == "one_output" and r["batch"] and not r["recycle"]
        and not r["small_cap_pico"] and r["inputs"]]
fig, axes = plt.subplots(2, 1, figsize=(8.2, 4.8), sharex=True)
arms = ((0, "No fee ceiling", "#286878", "o", -.12),
        (CAP, "Larger wallets cap fees at 10%", "#982f32", "D", .12))
for limit, label, color, marker, offset in arms:
    outputs, purchases = [], []
    for seed in range(8):
        sample = [r for r in rows if r["seed"] == seed and r["large_cap_pico"] == limit]
        outputs.append(sum(1 + (r["change_pico"] > 0) for r in sample if r["round"] == 1))
        purchases.append(sum(r["round"] == 2 and r["wealth_bth"] == 100 for r in sample))
    for ax, values in zip(axes, (outputs, purchases)):
        ax.scatter([s + offset for s in range(8)], values, marker=marker, s=43,
                   color=color, label=label, zorder=3)
axes[0].axhline(20, color="#545a5e", lw=1.15, ls="--")
axes[0].text(7.47, 20.8, "20 members per ring", ha="right", fontsize=9, color="#45494b")
axes[0].set(title="Compatible outputs created in round one", ylim=(13, 36), yticks=[16, 20, 24, 28, 32])
axes[1].set(title="Smaller wallets completing their next purchase (of eight)",
            ylim=(-1, 9), yticks=[0, 2, 4, 6, 8], xlabel="Paired simulation seed")
for ax in axes:
    ax.set_xlim(-.55, 7.55)
    ax.set_xticks(range(8))
    ax.spines[:].set_visible(False)
    ax.set_axisbelow(True)
    ax.grid(axis="y", color="#e1e5e7", lw=.7)
    ax.tick_params(length=0, labelsize=9)
    ax.title.set_fontsize(11)
    ax.title.set_ha("left")
    ax.title.set_position((0, 1))
fig.legend(*axes[0].get_legend_handles_labels(), loc="lower center", ncol=2, frameon=False, fontsize=9)
fig.subplots_adjust(left=.075, right=.97, bottom=.20, top=.92, hspace=.55)
fig.savefig(sys.argv[2], dpi=160, facecolor="white")
