"""Wealth-cohort information in the fees and input counts of matched 1 BTH purchases."""
import argparse
import csv
import math
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median


def entropy(counts):
    total = sum(counts.values())
    return -sum((count / total) * math.log2(count / total) for count in counts.values())


def information(payments):
    cohorts = Counter()
    observations = defaultdict(Counter)
    for cohort, fee_and_inputs in payments:
        cohorts[cohort] += 1
        observations[fee_and_inputs][cohort] += 1
    conditional = sum(sum(counts.values()) * entropy(counts) for counts in observations.values())
    return max(0.0, entropy(cohorts) - conditional / len(payments))


def visibility_rows(rows):
    # The original columns give the uncapped quote even when it exceeds the cap.
    # Use just one ceiling row per attempt so each seed has equal weight.
    rows = [r for r in rows if int(r["amount_pico"]) == 10**12 and int(r["cap_pico"]) == 510_000_000_000]
    for traffic in (0, 3):
        panel = [r for r in rows if int(r["extra_payments_per_block"]) == traffic]
        cases = {(int(r["wealth_bth"]), r["inventory"], int(r["seed"])) for r in panel}
        assert len(cases) == len(panel) == 64
        for policy, title in (("original", "No ceiling"), ("candidate", "0.51 BTH")):
            paid = [(int(r["wealth_bth"]), (int(r[policy + "_fee_pico"]), int(r[policy + "_inputs"])))
                    for r in panel if int(r[policy + "_inputs"])]
            by_cohort = Counter(tier for tier, _ in paid)
            yield (f"| {traffic} | {title} | {by_cohort[100]} / 32 | {by_cohort[1000]} / 32"
                   f" | {information(paid):.3f} |")


def fee_savings_rows(rows):
    for wealth in (100, 1000):
        cases = [r for r in rows if int(r["wealth_bth"]) == wealth and r["original_passed"] == "false"
                 and int(r["candidate_inputs"]) > 0]
        # Each newly fundable case has an actual above-ceiling quote for comparison.
        assert all(int(r["original_fee_pico"]) > int(r["cap_pico"]) for r in cases)
        changes = Counter(int(r["candidate_inputs"]) - int(r["original_inputs"]) for r in cases)
        assert changes.keys() <= {0, 1}
        reductions = [1 - int(r["candidate_fee_pico"]) / int(r["original_fee_pico"]) for r in cases]
        yield f"| {wealth:,} BTH | {len(cases)} | {changes[0]} | {changes[1]} | {100 * median(reductions):.1f}% |"


def purchase_size_rows(rows):
    by_amount = defaultdict(list)
    for r in rows:
        amount = int(r["amount_pico"])
        if 10 * int(r["cap_pico"]) == amount:
            by_amount[amount].append(r)
    for amount, cases in sorted(by_amount.items()):
        assert len(cases) == 128
        first = sum(r["original_passed"] == "true" for r in cases)
        revised = sum(int(r["candidate_inputs"]) > 0 for r in cases)
        yield f"| {amount / 10**12:g} BTH | {first} / 128 | {revised} / 128 |"


def fixed_ring_size_fee_rows(rows):
    # Each of the 640 distinct uncapped offers occurs on its 10% ceiling row.
    offers = defaultdict(list)
    for r in rows:
        amount = int(r["amount_pico"])
        if 10 * int(r["cap_pico"]) != amount:
            continue
        inputs, fee = int(r["original_inputs"]), int(r["original_fee_pico"])
        assert inputs > 0
        if inputs == 1:
            wealth = int(r["wealth_bth"]) * 10**12
            possible_receipts = {wealth, wealth // 10, 10**13, 8 * 10**11, wealth - 8 * 10**12}
            # A one-input, one-output exact spend would require a different size fee.
            assert amount + fee not in possible_receipts
        units = max(inputs, 2)
        surcharge = fee - units * 250_000_000_000
        assert surcharge >= 0
        offers[amount].append((units, surcharge))
    for amount, cases in sorted(offers.items()):
        assert len(cases) == 128
        counts = [sum(10 * (units * unit + surcharge) <= amount for units, surcharge in cases)
                  for unit in (250_000_000_000, 125_000_000_000, 25_000_000_000)]
        yield f"| {amount / 10**12:g} BTH | {counts[0]} | {counts[1]} | {counts[2]} |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    with args.csv.open(newline="") as f:
        data = list(csv.DictReader(f))
    for rows in (visibility_rows(data), fee_savings_rows(data), purchase_size_rows(data),
                 fixed_ring_size_fee_rows(data)):
        table = "\n".join(rows)
        print(table)
        if args.check_report and table not in args.check_report.read_text():
            raise SystemExit("Published table differs from the wallet quotes")
