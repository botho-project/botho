"""Reduce two independent block exports to amounts and ordered output identifiers."""

import argparse
from bisect import bisect_left
from collections import Counter
import gzip
import hashlib
import json
from pathlib import Path

MIN_VALUE = 1_000_000
TIP = "8dd3361c88bea2cffb12256de955cfe94bd84e2a47803c25b8b21d6e30f950f9"


def offset(seed, height):
    head = hashlib.sha256(
        b"LOTTERY_CANDIDATE_OFFSET_V1" + seed + height.to_bytes(8, "little")
    ).digest()
    tail = hashlib.sha256(b"LOTTERY_CANDIDATE_OFFSET_V1_TAIL" + head).digest()[:4]
    return head + tail


def ordered_hashes(rows):
    hashes = [r["block"] for r in rows]
    hashes.extend(tx for r in rows for tx, _ in r["transactions"])
    assert len(rows) == 7773 and rows[-1]["block"] == TIP
    assert len(set(hashes)) == len(hashes)
    return sorted(hashes)


def compact(rows, keys):
    rank = {key: i for i, key in enumerate(keys)}
    for height, row in enumerate(rows):
        assert height == row["height"]
        cut = offset(bytes.fromhex(row["seed"]), height)[:32].hex()
        assert cut not in rank  # All 36-byte keys sharing a tx hash rotate together.
        transfers = []
        for tx, amounts in row["transactions"]:
            assert len(amounts) <= 256
            mask = sum(
                1 << i for i, amount in enumerate(amounts) if amount >= MIN_VALUE
            )
            transfers.append([rank[tx], mask])
        awards = []
        for winner, amount in row["awards"]:
            index = int.from_bytes(bytes.fromhex(winner[64:]), "little")
            assert index < 256
            awards.append([rank[winner[:64]] * 256 + index, amount])
        yield [
            rank[row["block"]],
            row["seed"],
            bisect_left(keys, cut),
            row["reward"],
            row["emission"],
            row["fees"],
            row["burn"],
            row["paid"],
            transfers,
            awards,
        ]


def check_wallet_census(rows, path):
    """Check the independently scanned roots and amounts against the original chain."""
    mints = {row["block"] + ":0" for row in rows}
    payments = {
        f"{tx}:{index}"
        for row in rows
        for tx, amounts in row["transactions"]
        for index in range(len(amounts))
    }
    totals = Counter()
    with gzip.open(path, "rt") as src:
        entries = map(json.loads, src)
        for row in rows:
            for ordinal, (winner, amount) in enumerate(row["awards"], 1):
                entry = next(entries)
                assert entry["award"] == f"{row['block']}:{ordinal}"
                index = int.from_bytes(bytes.fromhex(winner[64:]), "little")
                assert entry["parent"] == f"{winner[:64]}:{index}"
                assert (entry["h"], entry["amount"]) == (row["height"], amount)
                root = entry["root"]
                assert (root in mints) != (root in payments)
                totals["mint" if root in mints else "payment"] += amount
        assert next(entries, None) is None
    assert totals == {"mint": 3_031_704_438_113, "payment": 3_141_760_000_000}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("lineages", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--key-prefixes", type=Path)
    args = parser.parse_args()
    rows = []
    with args.first.open("rb") as a, args.second.open("rb") as b:
        for x, y in zip(a, b, strict=True):
            if x != y:
                raise ValueError(f"Disagreement at height {len(rows)}")
            rows.append(json.loads(x))
    check_wallet_census(rows, args.lineages)
    keys = ordered_hashes(rows)
    if args.key_prefixes:
        prefixes = [bytes.fromhex(k[:16]) for k in keys]
        assert len(set(prefixes)) == len(keys)
        args.key_prefixes.write_bytes(b"".join(prefixes))
    with (
        args.output.open("wb") as dest,
        gzip.GzipFile(fileobj=dest, mode="wb", filename="", mtime=0) as archive,
    ):
        for row in compact(rows, keys):
            archive.write((json.dumps(row, separators=(",", ":")) + "\n").encode())


if __name__ == "__main__":
    main()
