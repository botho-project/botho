"""Estimate ring supply for one old-origin change output under recorded block traffic."""
import argparse
import csv
import math
from collections import Counter
from functools import lru_cache
from itertools import accumulate
from pathlib import Path


BLOCKS = 7_773
PAYMENTS = 22_411


def export_counts(dump, destination):
    lines = dump.read_text().splitlines()
    assert "database=tx_index" in lines and lines[-1] == "DATA=END"
    records = lines[lines.index("HEADER=END") + 1:-1]
    assert len(records) % 2 == 0
    locations = set()
    counts = Counter()
    for encoded_key, encoded_value in zip(records[::2], records[1::2]):
        assert len(bytes.fromhex(encoded_key)) == 32
        value = bytes.fromhex(encoded_value)
        assert len(value) == 12
        height = int.from_bytes(value[:8], "little")
        if height < BLOCKS:
            assert value not in locations
            locations.add(value)
            counts[height] += 1
    assert len(locations) == PAYMENTS
    with destination.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(("height", "native_transactions"))
        writer.writerows((h, counts[h]) for h in range(BLOCKS))


@lru_cache(maxsize=None)
def enough_decoys(transactions, share):
    # The real change output's recipient sibling supplies one decoy. Nine
    # additional two-output payments supply the eighteen still required.
    if share == 1:
        return float(transactions >= 9)
    return sum(math.comb(transactions, k) * share**k * (1 - share)**(transactions - k)
               for k in range(9, transactions + 1))


def eligible(prefix, age, share):
    width = 2 * (age * 500 // 10_000)
    # Use the same birth blocks for each age, keeping every offset and the
    # subsequent spend tip inside the recorded trace.
    births = range(20, BLOCKS - 200)
    probabilities = []
    for birth in births:
        for offset in range(width + 1):
            end = birth + offset + 1
            count = prefix[end] - prefix[end - width - 1]
            probabilities.append(enough_decoys(count, share))
    return math.fsum(probabilities) / len(probabilities)


def table(path):
    with path.open(newline="") as source:
        data = list(csv.DictReader(source))
    assert [int(r["height"]) for r in data] == list(range(BLOCKS))
    counts = [int(r["native_transactions"]) for r in data]
    assert sum(counts) == PAYMENTS
    even = [((h + 1) * PAYMENTS) // BLOCKS - (h * PAYMENTS) // BLOCKS for h in range(BLOCKS)]
    for age in (12, 36, 200):
        cells = [f"{eligible(list(accumulate(profile, initial=0)), age, share):.2%}"
                 for share in (1, 0.1) for profile in (counts, even)]
        yield f"| {age} | " + " | ".join(cells) + " |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("counts", type=Path)
    parser.add_argument("--from-index", type=Path, help="Export counts from an LMDB tx_index dump")
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    if args.from_index:
        export_counts(args.from_index, args.counts)
    result = "\n".join(table(args.counts))
    print(result)
    if args.check_report and result not in args.check_report.read_text():
        raise SystemExit("Published ring-supply table differs from the native traffic trace")
