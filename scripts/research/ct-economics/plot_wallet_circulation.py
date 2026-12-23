"""Plot access and paid fee rates at the lowest modeled size fee."""
import sys
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.lines import Line2D
from matplotlib.ticker import PercentFormatter

from repeated_purchase_tables import read_rows, BTH


rows = [r for r in read_rows(Path(sys.argv[1])) if r["unit_pico"] == 25_000_000_000
        and r["amount_pico"] == 5 * BTH and r["cap_pico"] == BTH // 2]
inventories = (("one_output", "One output"), ("ten_equal", "Ten equal outputs"),
               ("ten_bth_outputs", "10 BTH per output"), ("reserve_and_change", "Small receipts + reserve"))
fig, axes = plt.subplots(1, 2, figsize=(9.6, 3.9), sharey=True)
fig.suptitle("5 BTH purchases with a 10% fee ceiling and a 0.025 BTH size unit",
             x=.21, y=.98, ha="left", fontsize=11)
colors = ("#145e78", "#ad5729")
for y, (name, label) in enumerate(inventories):
    access, rates = [], []
    for wealth in (100, 1000):
        attempts = [r for r in rows if r["wealth_bth"] == wealth and r["inventory"] == name]
        paid = [r for r in attempts if r["inputs"]]
        access.append(100 * len(paid) / len(attempts))
        rates.append(100 * sum(r["fee_pico"] for r in paid) / sum(r["amount_pico"] for r in paid))
    for ax, pair in zip(axes, (access, rates)):
        ax.plot(pair, [y + .08, y - .08], color="#b5bec2", lw=1.4, zorder=2)
        for x, offset, color, marker in zip(pair, (.08, -.08), colors, ("o", "D")):
            ax.scatter(x, y + offset, color=color, marker=marker, s=42, zorder=3)
axes[0].set_yticks(range(len(inventories)), [name for _, name in inventories])
axes[0].set_ylim(3.55, -.5)
for ax, title, lim, ticks in zip(axes, ("Purchases funded", "Fee on completed purchases"),
                                 ((-2, 103), (-.15, 10.15)), ((0, 25, 50, 75, 100), (0, 2, 4, 6, 8, 10))):
    ax.set_title(title, loc="left", fontsize=12, fontweight="bold")
    ax.set_xlim(lim)
    ax.set_xticks(ticks)
    ax.xaxis.set_major_formatter(PercentFormatter(xmax=100, decimals=0))
    ax.grid(axis="x", color="#d9dfe0", lw=.7)
    ax.tick_params(length=0, pad=6, labelsize=9)
    ax.spines[:].set_visible(False)
legend = [Line2D([], [], marker=m, color=c, linestyle="none", label=n)
          for m, c, n in zip(("o", "D"), colors, ("100 BTH wallet", "1,000 BTH wallet"))]
fig.legend(handles=legend, ncol=2, loc="lower left", bbox_to_anchor=(.20, .01), frameon=False)
fig.subplots_adjust(left=.21, right=.97, bottom=.22, top=.80, wspace=.22)
fig.savefig(sys.argv[2], dpi=160, facecolor="white")
