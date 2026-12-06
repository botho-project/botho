"""Restore three public rehearsal ledger pairs for the node cost replay."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import subprocess

from verification_fixture import SignedPacket


def unzstd(body, destination):
    with destination.open("xb") as out:
        subprocess.run(["zstd", "-qd", "-c"], input=body, stdout=out, check=True)


def restore(archives, dest, ledger_tool):
    dest.mkdir()
    miner = SignedPacket(archives / "ct-miner-funding-472b1a5a-20261206")
    checkout = SignedPacket(archives / "ct-wallet-fee-ceiling-e634282a-20261206")
    turnover = SignedPacket(archives / "ct-origin-turnover-92d334d0-20261202")
    for name in ("cold", "advancing", "capped"):
        arm = dest / name
        before = arm / "before"
        after = arm / "after"
        before.mkdir(parents=True)
        if name != "capped":
            after.mkdir()
            unzstd(miner.read("native-data.mdb.zst"), before / "data.mdb")
            unzstd(miner.read(f"{name}/data.mdb.zst"), after / "data.mdb")
            (arm / "committee.json").write_bytes(
                miner.read(f"{name}/five/committee.json")
            )
            continue
        initial = gzip.decompress(turnover.read("checkpoint.mdb.gz"))
        expected = json.loads(checkout.read("qualification.json"))["source"][
            "nativeCheckpointMdbSha256"
        ]
        assert hashlib.sha256(initial).hexdigest() == expected
        (before / "data.mdb").write_bytes(initial)
        (arm / "committee.json").write_bytes(
            checkout.read("payments/five/committee.json")
        )
        snapshot = arm / "closed.snapshot"
        unzstd(checkout.read("closing.snapshot.zst"), snapshot)
        receipt = json.loads(checkout.read("snapshot-receipt.json"))
        actual = json.loads(
            subprocess.check_output(
                [
                    ledger_tool,
                    "--network",
                    "mainnet",
                    "--ledger",
                    after,
                    "snapshot-restore",
                    "--input",
                    snapshot,
                    "--committee",
                    arm / "committee.json",
                    "--tip",
                    receipt["tip"],
                    "--state-root",
                    receipt["state_root"],
                ]
            )
        )
        if receipt != actual:
            raise ValueError("Restored ledger differs from the certified snapshot")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archives", type=Path)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--ledger-tool", required=True, type=Path)
    args = parser.parse_args()
    restore(args.archives, args.destination, args.ledger_tool.resolve())
