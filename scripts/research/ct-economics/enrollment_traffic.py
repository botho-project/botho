"""Replay historical payment arrivals under modeled use of private registration."""
import argparse
import hashlib
import json
import sqlite3
from collections import Counter
from contextlib import closing
from pathlib import Path

# The published campaign evidence identifies 21,880 timed payments and 360 rehearsal payments.
CAMPAIGN = 21880
REHEARSAL = 360
SEEDS = range(16)
RATES = (100, 10, 1)
MINIMUM = 16
WIDTH = 64


def extract(journal):
    heights = Counter()
    seen = set()
    kinds = Counter()
    voters = None
    with closing(sqlite3.connect(journal.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for tx, kind, state, details in db.execute("SELECT hash, kind, state, info FROM intents"):
            info = json.loads(details)
            h = info["block_height"]
            receipts = info["confirmed_receipts"]
            if voters is None:
                voters = set(receipts)
            if (state != "reconciled" or tx in seen or tx != info["hash"]
                    or len(bytes.fromhex(tx)) != 32 or len(voters) != 5 or voters != set(receipts)
                    or any(r["txHash"] != tx or r["blockHeight"] != h or r["status"] != "confirmed"
                           for r in receipts.values())):
                raise ValueError("inconsistent validator inclusion records")
            seen.add(tx)
            kinds[kind] += 1
            if kind == "campaign":
                heights[h] += 1
    if kinds != {"campaign": CAMPAIGN, "rehearsal": REHEARSAL}:
        raise ValueError("unexpected campaign inventory")
    first, last = min(heights), max(heights)
    return {"firstHeight": first, "lastHeight": last, "counts": [heights[h] for h in range(first, last + 1)]}


def percentile(values, percent):
    """Nearest-rank block count across transactions, with repeated heights retained."""
    return sorted(values)[(len(values) * percent + 99) // 100 - 1]


def summarize(profile):
    first, last, counts = profile["firstHeight"], profile["lastHeight"], profile["counts"]
    if (len(counts) != last - first + 1 or min(counts) < 0 or sum(counts) != CAMPAIGN
            or not counts[0] or not counts[-1]):
        raise ValueError("invalid block counts")
    heights = [first + i for i, n in enumerate(counts) for _ in range(n)]
    results = []
    for rate in RATES:
        waits, sizes, pending = [], [], []
        total = 0
        # The 100% workload is observed once. Partial adoption uses matched samples.
        seeds = [0] if rate == 100 else SEEDS
        for seed in seeds:
            ranked = []
            for i, h in enumerate(heights):
                if rate < 100:
                    label = b"Botho enrollment traffic v1" + seed.to_bytes(4, "little") + i.to_bytes(4, "little")
                    roll = int.from_bytes(hashlib.sha256(label).digest()[:8], "little")
                    if roll * 100 >= rate * 2**64:
                        continue
                ranked.append(h)
            total += len(ranked)
            bins = Counter(h // WIDTH for h in ranked)
            for b, n in bins.items():
                if b * WIDTH >= first and (b + 1) * WIDTH - 1 <= last:
                    sizes.extend([n] * n)
            end = len(ranked) // MINIMUM * MINIMUM
            for i in range(0, end, MINIMUM):
                group = ranked[i:i + MINIMUM]
                waits.extend(group[-1] - h for h in group)
            pending.append(len(ranked) - end)
        results.append({"percentUsingPrivateTransactions": rate, "histories": len(seeds),
                        "sampledTransactions": total, "completeWindowTransactions": len(sizes),
                        "singletonWindowTransactions": sizes.count(1),
                        "windowBelowSixteenTransactions": sum(n < MINIMUM for n in sizes),
                        "medianPossibleSourceTransactions": percentile(sizes, 50),
                        "sealedTransactions": len(waits), "pendingPerHistory": pending,
                        "sealWaitBlocksP50": percentile(waits, 50),
                        "sealWaitBlocksP95": percentile(waits, 95), "sealWaitBlocksMax": max(waits)})
    return {"firstCampaignPayment": first, "lastCampaignPayment": last, "campaignPayments": len(heights),
            "occupiedBlocks": sum(n > 0 for n in counts), "width": WIDTH, "minimum": MINIMUM, "results": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path, help="per-block campaign transaction counts")
    parser.add_argument("summary", type=Path)
    parser.add_argument("--extract-journal", type=Path, help="regenerate profile from archived SQLite database")
    args = parser.parse_args()
    if args.extract_journal:
        profile = extract(args.extract_journal)
        args.profile.write_text(json.dumps(profile, separators=(",", ":")) + "\n")
    else:
        profile = json.loads(args.profile.read_bytes())
    args.summary.write_text(json.dumps(summarize(profile), indent=2) + "\n")


if __name__ == "__main__":
    main()
