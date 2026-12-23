"""Plot the funded quote comparison as the probability of an older reward varies."""
import argparse
import math
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from epoch_inventories import BTH, COHORTS, SEEDS, read


def expectations(rows, value, probabilities):
    n = rows[0]["notes"]
    by_count = [0.0] * (n + 1)
    for row in rows:
        by_count[row["old_notes"]] += value(row)/SEEDS
    return [sum(math.comb(n,k) * p**k * (1-p)**(n-k) * mean for k,mean in enumerate(by_count))
            for p in probabilities]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv",type=Path)
    parser.add_argument("png",type=Path)
    args = parser.parse_args()
    panels = read(args.csv)
    probabilities = [i/100 for i in range(101)]
    fig,(fee,access) = plt.subplots(1,2,figsize=(9.5,3.9),layout="constrained")
    for label,color,price in (("Older origin first","#1b6581",lambda r: r["fee_pico"]),
                              ("Lower fee first","#a44730",lambda r: min(f for f in (r["old_fee"],r["new_fee"]) if f))):
        small,large = [expectations(panels["twenty_five","none",n],price,probabilities) for n in COHORTS]
        fee.plot(range(101),[(b-a)/BTH for a,b in zip(small,large)],label=label,color=color,lw=2.3)
    fee.axhline(0,color="#525e62",lw=0.9)
    fee.set_title("25 BTH purchase",loc="left",weight="bold")
    fee.set_ylabel("Larger minus smaller household fee (BTH)")
    one = lambda r: bool(r["fee_pico"])
    either = lambda r: bool(r["fee_pico"] or (r["split_old_fee"] and r["split_new_fee"]))
    for n,condition,label,color,style in ((20,one,"1,000 BTH, one payment","#334b37","-"),
                                          (2,either,"100 BTH, one or two payments","#8b572f","--"),
                                          (2,one,"100 BTH, one payment","#1b6581","-")):
        ys = expectations(panels["seventy_five","none",n],condition,probabilities)
        access.plot(range(101),[100*y for y in ys],color=color,ls=style,lw=2.3,label=label)
    access.set_title("75 BTH purchase",loc="left",weight="bold")
    access.set_ylabel("Invoices with funded quotes (%)")
    access.set_ylim(35,105)
    for ax in (fee,access):
        ax.set_xlabel("Probability a note comes from the older epoch (%)")
        ax.set_xlim(0,100)
        ax.spines[["top","right"]].set_visible(False)
        ax.grid(axis="y",lw=0.5,alpha=0.35)
        ax.legend(frameon=False,fontsize=8,loc="best")
    fig.savefig(args.png,dpi=165)
