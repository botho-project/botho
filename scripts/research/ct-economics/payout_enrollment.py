"""Summarize the funded ticket simulations and the closed, certified traffic interval."""
import argparse
import csv
import itertools
import json
from collections import defaultdict
from decimal import Decimal
from pathlib import Path

WIDTHS = (1, 16, 64, 256, 1024)
FUNDING = ("EqualCountPrivate", "EqualValueNative")
ATTENDANCE = ("All", "HalfSmall", "HalfBoth")
SEEDS = range(130600, 130616)


def pct(value, total):
    return f"{100 * Decimal(value) / total:.2f}" if total else ""


def household_rows(runs):
    grouped = defaultdict(dict)
    for run in runs:
        key = (run["funding"], run["width"], run["attendance"])
        seed = run["seed"]
        if seed in grouped[key]:
            raise ValueError(f"duplicate {key} seed {seed}")
        out, baseline, reg = run["outcome"], run["baseline"], run["registration"]
        paid = sum(out["awards"])
        if (out["funded"] != baseline["funded"] or out["funded"] != [120, 120]
                or out["fees"] != baseline["fees"]
                or sum(out["fees"]) != paid + out["burn"] + out["reserve"]
                or not 0 <= paid - sum(reg["conditionalExpectedPico"]) <= 3 * 240
                or not 0 <= reg["registeredOpportunities"] <= reg["privateOpportunities"]
                or not 0 <= reg["receiptsOneOutput"] <= reg["receiptsOneTransaction"]
                <= reg["winningReceipts"] <= reg["winningPrivateTickets"]):
            raise ValueError(f"inconsistent trial {key} seed {seed}")
        grouped[key][seed] = run

    keys = list(itertools.product(FUNDING, WIDTHS, ATTENDANCE))
    if set(grouped) != set(keys) or any(set(x) != set(SEEDS) for x in grouped.values()):
        raise ValueError("incomplete study grid")
    for key in keys:
        rows = list(grouped[key].values())
        outcomes = [r["outcome"] for r in rows]
        regs = [r["registration"] for r in rows]
        awards = [sum(r["awards"][i] for r in outcomes) for i in range(3)]
        paid = sum(awards)
        expected = [sum(r["conditionalExpectedPico"][i] for r in regs) for i in range(3)]
        row = dict(zip(("funding", "widthBlocks", "attendance"), key))
        row.update(seeds=len(rows), purchases=sum(sum(r["funded"]) for r in outcomes))
        for i, name in enumerate(("small", "large", "miner")):
            row[name + "ExpectedSharePct"] = pct(expected[i], paid)
            row[name + "RealizedSharePct"] = pct(awards[i], paid)
        for i, (name, opening) in enumerate((("small", 2000), ("large", 20000))):
            fees = sum(r["fees"][i] for r in outcomes)
            row[name + "NetOpeningPct"] = pct(fees - awards[i], len(rows) * opening * 10**12)
        for metric in ("privateOpportunities", "registeredOpportunities", "winningPrivateTickets",
                       "onePossibleTransaction", "winningReceipts", "receiptsOneTransaction",
                       "receiptsOneOutput", "receiptsFewerThanSixteenTransactions"):
            row[metric] = sum(r[metric] for r in regs)
        row["opportunitiesRetainedPct"] = pct(row["registeredOpportunities"], row["privateOpportunities"])
        row["singleTransactionReceiptPct"] = pct(row["receiptsOneTransaction"], row["winningReceipts"])
        row["singleOutputReceiptPct"] = pct(row["receiptsOneOutput"], row["winningReceipts"])
        yield row


def traffic_summary(traffic):
    first, last = traffic["firstHeight"], traffic["lastHeight"]
    txs = traffic["transfers"]
    heights = [t["height"] for t in txs]
    if (traffic["signedBlocks"] != last - first + 1 or not heights
            or heights != sorted(heights) or heights[0] < first or heights[-1] > last
            or len({t["transaction"] for t in txs}) != len(txs)
            or any(t["outputs"] < 1 for t in txs)):
        raise ValueError("invalid authenticated interval")

    fixed = []
    for width in WIDTHS:
        bins = defaultdict(list)
        for t in txs:
            bins[t["height"] // width * width].append(t)
        groups = []
        for start, group in sorted(bins.items()):
            end = start + width - 1
            groups.append({"first": start, "last": end, "complete": first <= start and end <= last,
                           "observedTransactions": len(group), "observedOutputs": sum(t["outputs"] for t in group)})
        fixed.append({"widthBlocks": width, "nonemptyObservedBins": groups})
    adaptive = []
    for minimum in (4, 8, 16):
        batches = []
        count = len(txs) // minimum * minimum
        for i in range(0, count, minimum):
            group = txs[i:i + minimum]
            birth, seal = group[0]["height"], group[-1]["height"]
            batches.append({"firstSource": birth, "seal": seal, "maxSealWaitBlocks": seal - birth,
                            "outputs": sum(t["outputs"] for t in group),
                            "eligibleFrom": seal + 720, "eligibleThrough": birth + 10000})
        pending = txs[count:]
        adaptive.append({"minimumTransactions": minimum, "sealedBatches": batches,
                         "pendingTransactions": len(pending), "pendingOutputs": sum(t["outputs"] for t in pending),
                         "oldestPendingWaitAtTip": last - pending[0]["height"] if pending else None})
    return {**traffic, "fixedWindows": fixed, "minimumTransactionBatches": adaptive}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("runs", "traffic", "household_csv", "traffic_json"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    rows = list(household_rows(json.loads(args.runs.read_bytes())))
    traffic = traffic_summary(json.loads(args.traffic.read_bytes()))
    with args.household_csv.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    args.traffic_json.write_text(json.dumps(traffic, indent=2) + "\n")


if __name__ == "__main__":
    main()
