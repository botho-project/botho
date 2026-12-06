"""Reopen the matched customers and attempt the follow-on invoice on the certified history."""

import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def check(packet):
    # The signed evidence packet supplies its own archive reader and public test keys.
    sys.path.insert(0, str(packet))
    from inventory import collect, pages

    def read(path):
        return json.loads((packet / path).read_bytes())

    platform = "linux" if sys.platform.startswith("linux") else "macos"
    tools = packet / "tools"
    committee = packet / "results/five/committee.json"
    closing = read("qualification.json")
    snapshot = closing["snapshot"]
    height = snapshot["height"]
    openings = read(f"all-openings-{platform}.json")
    assert len(openings) == 7
    assert all(note["origin"] == 0 for tx in openings.values() for note in tx["opened"])

    with tempfile.TemporaryDirectory() as scratch:
        temp = Path(scratch)
        with (
            gzip.open(packet / "closing.snapshot.gz", "rb") as src,
            (temp / "snapshot").open("wb") as dst,
        ):
            shutil.copyfileobj(src, dst)
        ledger = [
            tools / f"ledger-{platform}",
            "--network",
            "mainnet",
            "--ledger",
            temp / "db",
        ]
        receipt = subprocess.check_output(
            [
                *ledger,
                "snapshot-restore",
                "--input",
                temp / "snapshot",
                "--committee",
                committee,
                "--tip",
                snapshot["tip"],
                "--state-root",
                snapshot["state_root"],
            ]
        )
        assert json.loads(receipt) == snapshot
        history = pages(temp / "db", tools, height)
        reward_heights = []
        payments = Counter()
        for page in history:
            for record in page["records"]:
                assert record["createdAt"] == page["height"]
                if record["kind"] == "reward":
                    reward_heights.append(page["height"])
                else:
                    assert record["kind"] == "payment"
                    payments[page["height"]] += 1
        assert reward_heights == list(range(1, height + 1))
        expected = dict(closing["paymentOutputCounts"])
        expected.update({sale["confirmedHeight"]: 2 for sale in closing["purchases"]})
        assert payments == expected
        assert (
            int(closing["grossIssuancePico"])
            == closing["lastRewardHeight"] * 50 * 10**12
        )

        cases = [("small", 30, True), ("large", 42, True)]
        args = history, height, committee, tools, tools / "slip10_mnemonic.json", cases
        accounts = collect(*args)
        balances = {}
        for sale in closing["purchases"]:
            group = sale["wallet"]
            account = accounts[group + "-default"]
            assert account["rewards"] == 0
            expected_notes = {(sale["tx"], 1, sale["changePico"])}
            if group == "large":
                carry = closing["publicFunding"]["large-return"]
                expected_notes.add((carry["tx"], 0, carry["valuePico"]))
            assert {
                (p["id"], p["index"], p["amount"]) for p in account["payments"]
            } == expected_notes
            balances[group] = account["total"]
        offers = collect(
            *args,
            young=True,
            binary=tools / "wallet-macos" if platform == "macos" else None,
        )
        for attempt in offers.values():
            assert attempt["amountPico"] == 25 * 10**12
            assert attempt["submissions"] == attempt["approvals"] == 0
        return dict(
            snapshot=snapshot,
            balancesPico=balances,
            offers=offers,
            nativeRewards=len(reward_heights),
            paymentOutputs=sum(payments.values()),
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packet", type=Path)
    print(json.dumps(check(parser.parse_args().packet.resolve()), indent=2))
