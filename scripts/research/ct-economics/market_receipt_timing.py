"""Hold first-round funding fixed and move the sixteen orders to native arrival times."""
import argparse
import csv
from collections import Counter
from fractions import Fraction
from pathlib import Path
from statistics import median

from funded_market_tables import CAP, UNITS, load


def native_windows(path):
    with path.open(newline="") as f:
        rows = list(csv.DictReader(f))
    assert [int(r["height"]) for r in rows] == list(range(7_773))
    counts = [int(r["native_transactions"]) for r in rows]
    assert sum(counts) == 22_411
    windows = []
    for start in range(0, len(counts) - 79, 80):
        times = [i for i, n in enumerate(counts[start:start + 80]) for _ in range(n)]
        if len(times) >= 16:
            windows.append(times)
    assert len(windows) == 88
    return windows


def chance(positions, purchases):
    # In round one of the single-output batch panel, every smaller wallet paid.
    # At age 79 the wallet has seven equally likely, inclusive window positions
    # of width six blocks. No pre-existing record can enter these windows.
    outputs = Counter()
    for buyer, count in purchases:
        outputs[positions[buyer]] += count
    passes = 0
    for slot, _ in purchases:
        # Even wallet numbers identify the smaller opening cohort. The
        # positions array already maps each wallet to its scheduled arrival.
        if slot % 2:
            continue
        birth = positions[slot]
        for offset in range(7):
            candidates = sum(outputs[h] for h in range(birth + offset - 6, birth + offset + 1))
            passes += candidates - 1 >= 19
    return Fraction(passes, 8 * 7)


def table(rows, recorded):
    chosen = [r for r in rows if r["unit_pico"] == UNITS[-1] and r["inventory"] == "one_output"
              and r["batch"] and r["round"] == 1 and not r["recycle"] and not r["small_cap_pico"]]
    purchases = {}
    for seed in range(8):
        for cap in (0, CAP):
            p = [(r["wallet"], 1 + int(r["change_pico"] > 0)) for r in chosen
                 if r["seed"] == seed and r["large_cap_pico"] == cap and r["inputs"]]
            assert sum(w % 2 == 0 for w, _ in p) == 8
            purchases[seed, cap] = p
    distributed, consecutive = [], []
    for times in recorded:
        count = len(times)
        distributed.append([times[(2 * slot + 1) * count // 32] for slot in range(16)])
        middle = (count - 16) // 2
        consecutive.append(times[middle:middle + 16])
    for label, profiles in (("Same block", [[0] * 16]),
                            ("Five blocks apart", [list(range(0, 80, 5))]),
                            ("Spread across native arrivals", distributed),
                            ("Sixteen consecutive native arrivals", consecutive)):
        probs = []
        for cap in (0, CAP):
            total = Fraction(0)
            for times in profiles:
                for seed in range(8):
                    # In round one the order entering slot j belongs to wallet
                    # (seed+j) modulo 16. Map each wallet to its new birth slot.
                    positions = [times[(wallet - seed) % 16] for wallet in range(16)]
                    total += chance(positions, purchases[seed, cap])
            probs.append(float(total / (len(profiles) * 8)))
        span = median(p[-1] - p[0] for p in profiles)
        yield f"| {label} | {span:g} | {probs[0]:.2%} | {probs[1]:.2%} |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("market", type=Path)
    parser.add_argument("traffic", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    result = "\n".join(table(load(args.market), native_windows(args.traffic)))
    print(result)
    if args.check_report and result not in args.check_report.read_text():
        raise SystemExit("Published first-round timing table differs from the recorded arrivals")
