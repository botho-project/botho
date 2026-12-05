"""Summarize the funded wallet runs emitted by ct_household_beneficiaries."""
import argparse
import csv
import json
from collections import defaultdict
from decimal import Decimal
from pathlib import Path

PICO = 10**12
INITIAL = (20 * 100 * PICO, 20 * 1000 * PICO)
SEEDS = set(range(130600, 130616))


def percent(part, total):
    return Decimal(part) * 100 / total


def two(value):
    return f"{value:.2f}"


def summarize(rows):
    grouped = defaultdict(dict)
    for row in rows:
        for arm in ("current", "privateEligible"):
            key = row["funding"], row["fractional"], row["rule"], arm
            seed = row["seed"]
            if seed in grouped[key]:
                raise ValueError(f"duplicate run {key}, {seed}")
            grouped[key][seed] = row[arm]
    if len(grouped) != 48 or any(set(runs) != SEEDS for runs in grouped.values()):
        raise ValueError("incomplete research grid")

    for (funding, fractional, rule, arm), runs in sorted(grouped.items()):
        sample = list(runs.values())
        n = len(sample)
        fees = [sum(x["fees"][i] for x in sample) for i in range(2)]
        awards = [sum(x["awards"][i] for x in sample) for i in range(3)]
        private_named = sum(x["distinctPrivateNamed"] for x in sample)
        private_mature = sum(x["distinctPrivateAboveFloor"] for x in sample)
        paid = sum(awards)
        for x in sample:
            if sum(x["fees"]) != sum(x["awards"]) + x["burn"] + x["reserve"]:
                raise ValueError("unbalanced fee account")
        yield {
            "funding": funding, "purchase": "5pct" if fractional else "5BTH",
            "feeRule": rule, "draw": arm, "seeds": n,
            "smallPayments": sum(x["funded"][0] for x in sample),
            "largePayments": sum(x["funded"][1] for x in sample),
            "mixedInputPayments": sum(sum(x["mixedInputs"]) for x in sample),
            "feeExceedsPayment": sum(sum(x["feeAbovePayment"]) for x in sample),
            "smallGrossBTHPerRun": two(Decimal(fees[0]) / (n * PICO)),
            "largeGrossBTHPerRun": two(Decimal(fees[1]) / (n * PICO)),
            "smallSharePct": two(percent(awards[0], paid)),
            "largeSharePct": two(percent(awards[1], paid)),
            "minerSharePct": two(percent(awards[2], paid)),
            "smallShareMinPct": two(min(percent(x["awards"][0], sum(x["awards"])) for x in sample)),
            "smallShareMaxPct": two(max(percent(x["awards"][0], sum(x["awards"])) for x in sample)),
            "smallNetOpeningPct": two(percent(fees[0] - awards[0], n * INITIAL[0])),
            "largeNetOpeningPct": two(percent(fees[1] - awards[1], n * INITIAL[1])),
            "privateNamed": private_named, "privateMature": private_mature,
            "privateNamedPct": two(percent(private_named, private_mature)),
            "closingReservePico": sum(x["reserve"] for x in sample),
        }



def plot_costs(rows, path):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    from matplotlib.ticker import FuncFormatter

    profiles = ["EqualCountNative", "EqualValueNative", "EqualCountPrivate"]
    labels = ["Ten native outputs per wallet", "Native outputs of 10 BTH each",
              "Ten confidential outputs per wallet"]
    colors = ["#11675a", "#904312"]
    fig, ax = plt.subplots(figsize=(8.5, 3.7), layout="constrained")
    for tier, (label, color) in enumerate(zip(["100 BTH wallets", "1,000 BTH wallets"], colors)):
        for j, profile in enumerate(profiles):
            samples = [r["current"] for r in rows if r["funding"] == profile
                       and r["rule"] == "PerInput" and not r["fractional"]]
            costs = [100 * (s["fees"][tier] - s["awards"][tier]) / INITIAL[tier] for s in samples]
            mean = sum(costs) / len(costs)
            y = 2 - j + (0.12 if tier == 0 else -0.12)
            ax.errorbar(mean, y, xerr=[[mean - min(costs)], [max(costs) - mean]],
                        fmt="o" if tier == 0 else "s", color=color, capsize=3,
                        label=label if j == 0 else None, markersize=6)
    ax.set_yticks([2, 1, 0], labels)
    ax.set_ylim(-0.5, 2.6)
    ax.axvline(0, color="#555555", linewidth=1.1)
    ax.grid(axis="x", color="#e5e5e5")
    ax.set_axisbelow(True)
    ax.xaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:g}%"))
    ax.set_xlabel("Fees minus awards as a share of opening wealth")
    ax.set_title("Net cost of six 5 BTH purchases per wallet", loc="left", fontweight="bold")
    ax.legend(loc="upper left", ncol=2, frameon=False, fontsize=9)
    for side in ("top", "right", "left"):
        ax.spines[side].set_visible(False)
    ax.tick_params(axis="y", length=0)
    fig.savefig(path, dpi=180, facecolor="white")
    plt.close(fig)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("summary", type=Path)
    parser.add_argument("--plot", type=Path, help="optional PNG (requires matplotlib)")
    args = parser.parse_args()
    raw = json.loads(args.results.read_bytes())
    rows = list(summarize(raw))
    with args.summary.open("w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    if args.plot:
        plot_costs(raw, args.plot)


if __name__ == "__main__":
    main()
