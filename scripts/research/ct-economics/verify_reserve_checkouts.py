"""Verify two successive private purchases per customer against a freshly restored ledger."""

import argparse
import gzip
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def verify(root, matched):
    tools = matched / "tools"
    sys.path.insert(0, str(matched))
    sys.path.insert(0, str(tools))
    from certificates import Reader
    from inventory import collect, pages
    from verify_payments import verify as verify_wires

    platform = "linux" if sys.platform.startswith("linux") else "macos"
    results = root / "results"
    committee = results / "five/committee.json"
    public_keys = tools / "slip10_mnemonic.json"
    groups = ("small", "large")
    grants = [f"{g}-{i}" for g in groups for i in ("one", "two")]
    purchases = [f"buy-{g}-{i}" for g in groups for i in (1, 2)]
    labels = grants + purchases

    def read(path):
        return json.loads(path.read_bytes())

    wires = verify_wires(results, tools, public_keys, labels)
    assert len(wires) == 8
    builds = read(root / "wallet-builds.json")
    prior = read(matched / "method/binary-provenance.json")
    assert [
        builds[k] for k in ("committeeSha256", "ledgerSha256", "sponsorWalletSha256")
    ] == [b["sha256"] for b in prior[:3]]
    receipt = read(results / "snapshot-receipt.json")
    balances = {}
    summaries = []
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        with (
            gzip.open(root / "closing.snapshot.gz", "rb") as source,
            (tmp / "snapshot").open("wb") as out,
        ):
            shutil.copyfileobj(source, out)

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
                tmp / "snapshot",
                "--committee",
                committee,
                "--tip",
                receipt["tip"],
                "--state-root",
                receipt["state_root"],
            )
            == receipt
        )
        state = ledger("status")
        assert [state] * 5 == read(results / "closing.json") and state["total_tx"] == 8
        assert sum(w["fee"] - 4 * w["fee"] // 5 for w in wires.values()) == int(
            state["fees_burned"]
        )
        assert int(state["total_mined"]) == state["height"] * 50 * 10**12
        for label in labels:
            d = results / label
            r = read(d / "result.json")
            height = r["chain"]["receipts"][0]["height"]
            for image in wires[label]["signed_key_images"]:
                assert ledger("spent", image)["spent_at"] == height
            # verify_wires authenticates the same pages against the certified header.
            batch = Reader(
                b"".join(
                    f.read_bytes()
                    for f in sorted(
                        d.glob("decision-page-*.bin"),
                        key=lambda f: int(f.stem.split("-")[-1]),
                    )
                )
            )
            assert (
                batch.uint(4) == 1
                and batch.take(batch.uint(4)) == (d / "payment.tx").read_bytes()
            )
            count = batch.uint(4)
            assert count == len(wires[label]["opened"]) == 2
            for index in range(count):
                ciphertext = batch.take(batch.uint(4)).hex()
                restored = ledger("output", r["tx"], str(index))
                assert (
                    restored["output"] == ciphertext
                    and restored["created_at"] == height
                )
            assert not batch.data
            assert all(o["origin"] == 0 for o in wires[label]["opened"])
        history = pages(tmp / "db", tools, state["height"])
        cases = [("small", 30, True), ("large", 42, True)]
        height_by_stage = {
            "opening": read(committee)["anchor_height"],
            "funded": read(results / "buy-small-1/result.json")["quote"]["height"],
            "closing": state["height"],
        }
        last_grant = max(
            read(results / g / "result.json")["chain"]["receipts"][0]["height"]
            for g in grants
        )
        assert height_by_stage["funded"] >= last_grant + 220
        assert builds["lastSponsorConfirmation"] == last_grant
        for tag in ("opening", "funded", "closing"):
            captured = read(root / f"{tag}-inventories.json")
            height = height_by_stage[tag]
            assert (
                collect(history, height, committee, tools, public_keys, cases)
                == captured
            )
            balances[tag] = {g: captured[g + "-default"]["total"] for g in groups}
            for g in groups:
                a = captured[g + "-default"]
                assert a["rewards"] == 0
                expected = []
                if tag == "funded":
                    expected = [wires[f"{g}-{n}"]["opened"][0] for n in ("one", "two")]
                elif tag == "closing":
                    expected = [wires[f"buy-{g}-{n}"]["opened"][1] for n in (1, 2)]
                assert sorted(
                    (r["image"], r["amount"]) for r in a["payments"]
                ) == sorted((r["key_image"], r["amount"]) for r in expected)
        for g in groups:
            one, two = [read(results / f"buy-{g}-{n}" / "result.json") for n in (1, 2)]
            assert two["quote"]["height"] == one["chain"]["receipts"][0]["height"]
            for i, (record, part) in enumerate(
                zip((one, two), ("one", "two"), strict=True), 1
            ):
                label = f"buy-{g}-{i}"
                wire = wires[label]
                grant = wires[f"{g}-{part}"]["opened"][0]
                assert grant["amount"] == (50 if g == "small" else 100) * 10**12
                assert wire["signed_key_images"] == [grant["key_image"]]
                assert (
                    ledger("spent", wire["opened"][1]["key_image"])["spent_at"] is None
                )
                assert record["quote"]["amount"] == 25 * 10**12
                assert read(results / label / "review.json") == record["quote"]
                assert record["quote"]["fee"] == wire["fee"]
                assert (
                    record["inputs"]
                    == record["approvals"]
                    == read(results / label / "rpc-counts.json")["calls"][
                        "wallet_submitAtParent"
                    ]
                    == 1
                )
                assert record["readSeconds"] >= 45
                dec = record["chain"]["receipts"][0]
                assert (
                    record["quote"]["height"] + 5
                    == record["spendParentHeight"]
                    == dec["height"] - 1
                )
                assert (
                    f"Confirmed {record['tx']} at height {dec['height']} in {dec['block']}"
                    in (root / f"reopened-{label}.log").read_text()
                )
                summaries.append(
                    dict(
                        wallet=g,
                        purchase=i,
                        tx=record["tx"],
                        fundingTx=read(results / f"{g}-{part}" / "result.json")["tx"],
                        feePico=wire["fee"],
                        changePico=wire["opened"][1]["amount"],
                        reviewSeconds=round(record["readSeconds"], 3),
                        approvals=1,
                        submissions=1,
                        quoteHeight=record["quote"]["height"],
                        confirmedHeight=dec["height"],
                        blocksDuringReview=record["spendParentHeight"]
                        - record["quote"]["height"],
                        confirmingReplicas=5,
                        minimumSigners=min(
                            c["signers"] for c in record["chain"]["certificates"]
                        ),
                    )
                )
            customer_fees = sum(wires[f"buy-{g}-{n}"]["fee"] for n in (1, 2))
            assert balances["opening"][g] == 0
            assert (
                balances["closing"][g] + 2 * 25 * 10**12 + customer_fees
                == balances["funded"][g]
            )
    return dict(
        environment="Isolated five-validator rehearsal with a four-signature threshold",
        snapshot=receipt,
        walletBuilds=builds,
        invoicesPico=[25 * 10**12, 25 * 10**12],
        ownedValuePico=balances,
        fundingFeesPico={g: wires[g]["fee"] for g in grants},
        purchases=summaries,
        verifiedOutputs=sum(len(w["opened"]) for w in wires.values()),
        feesBurnedPico=state["fees_burned"],
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("packet", type=Path)
    p.add_argument("matched_packet", type=Path)
    args = p.parse_args()
    print(
        json.dumps(
            verify(args.packet.resolve(), args.matched_packet.resolve()), indent=2
        )
    )
