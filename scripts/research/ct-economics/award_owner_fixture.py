"""Reduce the isolated controller's verified receipts to numbered test wallets."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import tarfile
import tempfile

from award_fixture import ordered_hashes

CONTROLLER = "b3987018a9a3a1f2522f9d4068a13dff799e83028fa30c8c3ab5c5902aedd2b7"
EXPORT = "5a54c4504942d828b5368f7015a447d28ad67abd9e00770694db5395e87afa6d"
PREFIX = "var/lib/botho-controller-q20261122-x2-campaign-a/"
GRANTS = "var/lib/botho-prefund-q20261122-x2-campaign/state/grants/"
WALLETS = 64


def sha256(stream):
    digest = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(chunk)
    return digest.hexdigest()


def extract(archive, directory):
    with archive.open("rb") as src:
        assert sha256(src) == CONTROLLER
    batches = {}
    with tarfile.open(archive) as outer:
        with tarfile.open(
            fileobj=outer.extractfile("./state.tar.gz"), mode="r|gz"
        ) as inner:
            for member in inner:
                name = member.name.removeprefix("./")
                if name in (PREFIX + "journal.sqlite", PREFIX + "journal.sqlite-wal"):
                    assert member.isfile()
                    with (directory / Path(name).name).open("xb") as out:
                        shutil.copyfileobj(inner.extractfile(member), out)
                elif name.startswith(GRANTS + "batch-") and name.endswith(".json"):
                    assert member.isfile()
                    row = json.load(inner.extractfile(member))
                    assert row["index"] not in batches
                    batches[row["index"]] = row
    assert (
        len(batches) == 171 and (directory / "journal.sqlite-wal").stat().st_size == 0
    )
    return batches


def reduce_receipts(blocks, database, batches):
    ranks = {key: i for i, key in enumerate(ordered_hashes(blocks))}
    transactions = {
        tx: (b["height"], amounts) for b in blocks for tx, amounts in b["transactions"]
    }
    awards = {
        b["block"] + ":" + str(i): value
        for b in blocks
        for i, (_, value) in enumerate(b["awards"], 1)
    }
    fees = [0] * len(blocks)
    mapped = {}

    def check(tx, fee, info, receipts):
        height, amounts = transactions[tx]
        assert (
            height == info["block_height"] and fee == info["fee"] and info["hash"] == tx
        )
        assert [o["index"] for o in info["outputs"]] == list(range(len(amounts)))
        assert [o["amount"] for o in info["outputs"]] == amounts
        assert len(receipts) == 5 and all(
            (
                r["status"],
                r["txHash"],
                r["blockHeight"],
                r["fee"],
                r["outputCount"],
                r["totalOutput"],
            )
            == ("confirmed", tx, height, fee, len(amounts), sum(amounts))
            for r in receipts.values()
        )
        assert sum(item["amount"] for item in info["selected"]) == sum(amounts) + fee
        assert tx not in mapped
        fees[height] += fee
        return amounts

    opening = [0] * WALLETS
    for i in range(len(batches)):
        info = batches[i]
        tx = info["hash"]
        amounts = check(tx, info["fee"], info, info["receipts"])
        owners = []
        for grant in info["grants"]:
            j = grant["output_index"]
            wallet = grant["recipient"]
            assert grant["index"] == i * 15 + j and wallet == grant["index"] % WALLETS
            assert j == len(owners) and amounts[j] == grant["amount"] == amounts[0]
            owners.append(wallet)
            opening[wallet] += amounts[j]
        assert info["state"] == "confirmed" and len(owners) + 1 == len(amounts)
        mapped[tx] = [ranks[tx], -1, owners, amounts[0], info["fee"], []]

    assert opening == [800_000_000_000] * WALLETS
    db = sqlite3.connect(database.as_uri() + "?mode=ro&immutable=1", uri=True)
    try:
        rows = db.execute(
            "SELECT state,hash,sender,recipient,amount,fee,info FROM intents"
        )
        for state, tx, sender, recipient, value, fee, raw in rows:
            info = json.loads(raw)
            assert state == "reconciled" and info["recipient_verified_at"] > 0
            assert (
                0 <= sender < WALLETS
                and 0 <= recipient < WALLETS
                and sender != recipient
            )
            amounts = check(tx, fee, info, info["confirmed_receipts"])
            assert len(amounts) == 2 and amounts[0] == value
            selected_awards = []
            for item in info["selected"]:
                if item["id"] in awards:
                    assert item["amount"] == awards[item["id"]]
                    key, index = item["id"].split(":")
                    selected_awards.append(
                        [ranks[key] * 256 + int(index), item["amount"]]
                    )
            mapped[tx] = [ranks[tx], sender, [recipient], value, fee, selected_awards]
        closing = json.loads(
            db.execute("SELECT value FROM meta WHERE key='accounting'").fetchone()[0]
        )
    finally:
        db.close()
    assert set(mapped) == set(transactions) and len(mapped) == 22_411
    assert fees == [b["fees"] for b in blocks]
    assert closing["difference"] == 0 and sum(opening) == closing["opening"]
    assert len(closing["balances"]) == WALLETS
    return {
        "controller_sha256": CONTROLLER,
        "public_export_sha256": EXPORT,
        "opening": opening,
        "closing": closing["balances"],
        "fees": closing["signed_fees"],
        "wallet_awards": closing["lottery_receipts"],
        "transfers": sorted(mapped.values()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("controller", type=Path)
    parser.add_argument("common", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    with gzip.open(args.common, "rb") as src:
        assert sha256(src) == EXPORT
    with gzip.open(args.common, "rt") as src:
        blocks = list(map(json.loads, src))
    with tempfile.TemporaryDirectory() as d:
        folder = Path(d)
        batches = extract(args.controller, folder)
        result = reduce_receipts(blocks, folder / "journal.sqlite", batches)
    with (
        args.output.open("wb") as out,
        gzip.GzipFile(
            filename="", mode="wb", fileobj=out, compresslevel=9, mtime=0
        ) as stream,
    ):
        stream.write((json.dumps(result, separators=(",", ":")) + "\n").encode())


if __name__ == "__main__":
    main()
