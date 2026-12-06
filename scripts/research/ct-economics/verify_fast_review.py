"""Replay the ordinary private payment approved after fifteen certified parent changes."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def verify(root, matched):
    def read(file):
        return json.loads(file.read_bytes())

    tools = matched / "tools"
    sys.path[:0] = [str(matched), str(tools)]
    from certificates import Reader, certify, le, public_from_peer, sha
    from verify_payments import verify as verify_payments

    results = root / "results"
    build = read(root / "build.json")
    assert (
        hashlib.sha256((root / "bin/botho-wallet").read_bytes()).hexdigest()
        == build["walletSha256"]
    )
    label = "long-review"
    payment = results / label
    record = read(payment / "result.json")
    committee_file = results / "five/committee.json"
    committee = read(committee_file)
    original = read(matched / "results/closing.json")
    assert read(results / "opening.json") == original
    assert committee == read(matched / "results/five/committee.json")
    keys = sorted(map(public_from_peer, committee["members"]))
    threshold = committee["threshold"]
    assert len(set(keys)) == 5 and threshold == 4
    digest = sha(
        b"Botho CT1 SCP committee v1\0"
        + b"BTHM"
        + le(committee["anchor_height"], 8)
        + bytes.fromhex(committee["anchor_hash"])
        + le(threshold, 4)
        + b"".join(keys)
    )
    opened = verify_payments(results, tools, tools / "slip10_mnemonic.json", [label])[
        label
    ]
    funding = read(matched / "all-openings-macos.json")["history-payment"]["opened"][0]
    assert opened["signed_key_images"] == [funding["key_image"]]
    quote = record["quote"]
    assert read(payment / "review.json") == quote
    assert (
        quote["amount"] == 2 * 10**12
        and quote["amount"] + quote["fee"] + quote["change"] == funding["amount"]
    )
    assert (
        quote["fee"] == opened["fee"]
        and quote["change"] == opened["opened"][1]["amount"]
    )
    assert (
        record["inputs"]
        == record["approvals"]
        == read(payment / "rpc-counts.json")["calls"]["wallet_submitAtParent"]
        == 1
    )
    assert record["readSeconds"] >= 45
    assert (
        quote["height"] == original[0]["height"]
        and quote["parent"] == original[0]["tip"]
    )
    parent = bytes.fromhex(quote["parent"])
    signers = []
    decisions = read(results / "review-decisions.json")
    assert len(decisions) == 15
    for height, step in enumerate(decisions, quote["height"] + 1):
        proof = step["proof"]
        header = proof["header"]
        assert (
            proof["status"] == "finalized"
            and step["height"] == header["height"] == height
        )
        assert (
            bytes(header["prev_block_hash"]) == bytes.fromhex(step["parent"]) == parent
        )
        packed = le(header["version"], 4) + parent + bytes(header["tx_root"])
        packed += b"".join(
            le(header[k], 8) for k in ("timestamp", "height", "difficulty", "nonce")
        )
        packed += bytes(header["minter_view_key"]) + bytes(header["minter_spend_key"])
        block = sha(packed)
        assert block.hex() == step["block"]
        signers.append(
            certify(
                bytes.fromhex(proof["certificate"]),
                height,
                parent,
                block,
                keys,
                threshold,
                digest,
            )
        )
        parent = block
    assert min(signers) >= threshold
    assert parent.hex() == record["chain"]["certificates"][0]["parent"]
    assert record["spendParentHeight"] == quote["height"] + len(decisions)
    confirmed = record["chain"]["receipts"][0]
    assert confirmed["height"] == record["spendParentHeight"] + 1
    assert (
        f"Confirmed {record['tx']} at height {confirmed['height']} in {confirmed['block']}"
        in (results / "reopened.log").read_text()
    )
    receipt = read(results / "snapshot.json")
    platform = "linux" if sys.platform.startswith("linux") else "macos"
    with tempfile.TemporaryDirectory() as temp:
        tmp = Path(temp)
        with (
            gzip.open(root / "closing.snapshot.gz", "rb") as src,
            (tmp / "snap").open("wb") as dst,
        ):
            shutil.copyfileobj(src, dst)

        def ledger(*args):
            return json.loads(
                subprocess.check_output(
                    [
                        tools / f"ledger-{platform}",
                        "--network",
                        "mainnet",
                        "--ledger",
                        tmp / "db",
                        *args,
                    ]
                )
            )

        assert (
            ledger(
                "snapshot-restore",
                "--input",
                tmp / "snap",
                "--committee",
                committee_file,
                "--tip",
                receipt["tip"],
                "--state-root",
                receipt["state_root"],
            )
            == receipt
        )
        closing = ledger("status")
        assert [closing] * 5 == read(results / "closing.json")
        assert closing["total_tx"] == original[0]["total_tx"] + 1
        assert (
            closing["tip"] == confirmed["block"]
            and closing["height"] == confirmed["height"]
        )
        assert ledger("spent", funding["key_image"])["spent_at"] == confirmed["height"]
        pages = sorted(
            payment.glob("decision-page-*.bin"),
            key=lambda p: int(p.stem.split("-")[-1]),
        )
        batch = Reader(b"".join(p.read_bytes() for p in pages))
        assert (
            batch.uint(4) == 1
            and batch.take(batch.uint(4)) == (payment / "payment.tx").read_bytes()
        )
        assert batch.uint(4) == len(opened["opened"]) == 2
        for index, note in enumerate(opened["opened"]):
            restored = ledger("output", record["tx"], str(index))
            assert restored["created_at"] == confirmed["height"]
            assert restored["output"] == batch.take(batch.uint(4)).hex()
            assert ledger("spent", note["key_image"])["spent_at"] is None
        assert not batch.data
    return dict(
        walletBuild=build,
        openingTip=quote["parent"],
        snapshot=receipt,
        tx=record["tx"],
        quoteHeight=quote["height"],
        spendParentHeight=record["spendParentHeight"],
        confirmedHeight=confirmed["height"],
        reviewSeconds=round(record["readSeconds"], 3),
        certifiedParents=len(decisions),
        minimumReviewSigners=min(signers),
        approvals=record["approvals"],
        submissions=1,
        invoicePico=quote["amount"],
        feePico=quote["fee"],
        changePico=quote["change"],
        fundingPico=funding["amount"],
        confirmingReplicas=len(record["chain"]["receipts"]),
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packet", type=Path)
    parser.add_argument("matched", type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.packet.resolve(), args.matched.resolve()), indent=2))
