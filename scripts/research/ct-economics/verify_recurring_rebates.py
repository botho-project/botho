"""Restore the sponsor rehearsal, verify its settlements and count eligible wallet ring draws."""

import argparse
from bisect import bisect_left, bisect_right
from collections import defaultdict
from decimal import Decimal
import gzip
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from ring_composition import width

PAYMENTS = (
    "old-funding",
    "old-first",
    "current-funding",
    "current-first",
    "current-second",
    "current-sweep",
)
REVIEWED = ("old-first", "current-first", "current-second", "current-sweep")


def read(path):
    return json.loads(path.read_bytes())


def eligible_windows(heights, created, tip):
    """The real output occupies one of the twenty slots at every admissible offset."""
    age = tip - created
    assert age >= 0 and created in heights
    band = width(age)
    counts = []
    for offset in range(band + 1):
        start = age - offset
        lo, hi = max(10, start), start + band
        if lo <= age <= hi:
            counts.append(
                bisect_right(heights, tip - lo) - bisect_left(heights, tip - hi)
            )
        else:
            counts.append(0)
    return {
        "age": age,
        "draws": len(counts),
        "fundableDraws": sum(n >= 20 for n in counts),
        "minMembers": min(counts),
        "maxMembers": max(counts),
    }


def recipient_trials(results):
    recipients = read(results / "recipients.json")
    redemptions, invoices = [], {}
    invoice, limit = 66_666_666_667, 6_666_666_666
    assert recipients.keys() == {"small", "large"}
    for group, outcomes in recipients.items():
        invoices[group] = {"settled": outcomes["settled"]}
        for arm in ("capped", "open"):
            d = results / f"invoice-{group}-{arm}"
            row = read(d / "result.json")
            assert row["outcome"] == outcomes[arm] and row["approvals"] == 0
            calls = read(d / "rpc-counts.json")["calls"]
            assert calls.get("wallet_submitAtParent", 0) == 0
            trial = {"outcome": row["outcome"], "amountPico": invoice}
            if arm == "capped":
                trial["limitPico"] = limit
            if row["outcome"] == "quote":
                quote = row["quote"]
                assert quote == read(d / "review.json") and quote["amount"] == invoice
                assert arm != "capped" or quote["fee"] <= limit
                trial["feePico"] = quote["fee"]
            else:
                assert row["outcome"] == "refused"
                assert Decimal(row["amount"]) * 10**12 == invoice
                trial["reason"] = row["reason"]
            invoices[group][arm] = trial
        label = "redeem-" + group
        if outcomes["open"] == "quote":
            attempt = read(results / label / "result.json")
            assert outcomes["settled"] == (attempt["outcome"] == "confirmed")
            if outcomes["settled"]:
                redemptions.append(label)
            else:
                assert attempt["outcome"] == "refused" and attempt["approvals"] == 0
                assert Decimal(attempt["amount"]) * 10**12 == invoice
                calls = read(results / label / "rpc-counts.json")["calls"]
                assert calls.get("wallet_submitAtParent", 0) == 0
                invoices[group]["paymentRefusal"] = attempt["reason"]
        else:
            assert not outcomes["settled"] and not (results / label).exists()
    return invoices, redemptions


def funding_history(pages, call, refs, labels, wires):
    members = defaultdict(list)
    recovered = set()
    for page in pages:
        for rec in page["records"]:
            assert rec["createdAt"] == page["height"]
            if rec["kind"] == "reward":
                epoch = page["height"] // 17280
            else:
                assert rec["kind"] == "payment"
                name = refs[rec["id"]]
                i = rec["index"]
                assert (name, i) not in recovered
                assert labels[name]["chain"]["receipts"][0]["height"] == page["height"]
                stored = call("output", rec["id"], str(i))
                assert stored["created_at"] == rec["createdAt"]
                assert stored["output"] == rec["output"]
                epoch = wires[name]["opened"][i]["origin"]
                recovered.add((name, i))
            members[epoch].append(page["height"])
    assert recovered == {
        (k, i) for k, v in wires.items() for i in range(len(v["opened"]))
    }
    for row in labels.values():
        q = row["quote"]
        assert pages[q["height"] - 1]["block"] == q["parent"]
    return members


def verify_spends(results, labels, wires, redemptions, call):
    transfers = {
        "old-funding": ("payer", "merchant"),
        "old-first": ("merchant", "small17"),
        "current-funding": ("payer", "current"),
        "current-first": ("current", "small17"),
        "current-second": ("current", "large17"),
        "current-sweep": ("current", "payer"),
        **{name: (name.removeprefix("redeem-"), "payer") for name in redemptions},
    }
    spends = {}
    for name, row in labels.items():
        d = results / name
        quote = row["quote"]
        assert (row["source"], row["destination"]) == transfers[name]
        destination = wires[name]["opened"][0]
        assert destination["wallet"] == row["destination"]
        assert destination["subaddress"] == (
            17 if row["destination"].endswith("17") else 0
        )
        assert quote == read(d / "review.json")
        assert len(wires[name]["opened"]) == 1 + int(quote["change"] > 0)
        if name in PAYMENTS:
            assert (quote["change"] == 0) == (name == "current-sweep")
        if name in ("old-funding", "current-funding"):
            records = read(d / "wallet_getFundingContext.json")["reply"]["result"][
                "records"
            ]
            assert len(records) == 20 and all(
                r["kind"] == "reward" and int(r["amount"]) == 50 * 10**12
                for r in records
            )
            assert (
                quote["amount"] == 5 * 10**12
                and sum(quote[k] for k in ("amount", "fee", "change")) == 50 * 10**12
            )

        confirmed = row["chain"]["receipts"][0]
        assert row["chain"]["receipts"] == [confirmed] * 5 and row["approvals"] == 1
        assert row["inputs"] == 1 and len(wires[name]["signed_key_images"]) == 1
        image = wires[name]["signed_key_images"][0]
        assert (
            image not in spends
            and call("spent", image)["spent_at"] == confirmed["height"]
        )
        spends[image] = name
        assert (
            read(results / name / "rpc-counts.json")["calls"]["wallet_submitAtParent"]
            == 1
        )
        if name in (*REVIEWED, *redemptions):
            assert (
                row["readSeconds"] >= 45
                and row["spendParentHeight"] >= row["quote"]["height"] + 3
            )
            assert (
                "Confirmed " + row["tx"]
                in (results / name / "reopened.log").read_text()
            )
    for prev, index, nxt in (
        ("old-funding", 0, "old-first"),
        ("current-funding", 0, "current-first"),
        ("current-first", 1, "current-second"),
        ("current-second", 1, "current-sweep"),
    ):
        note = wires[prev]["opened"][index]
        assert spends[note["key_image"]] == nxt
        q = labels[nxt]["quote"]
        assert note["amount"] == q["amount"] + q["fee"] + q["change"]
    for name, wire in wires.items():
        for o in wire["opened"]:
            if o["key_image"] not in spends:
                assert call("spent", o["key_image"])["spent_at"] is None


def verify_balances(labels, wires, redemptions, finish):
    expected = {
        "merchant-default": [("old-first", 1)],
        "current-default": [],
        "small-default": [("old-first", 0), ("current-first", 0)],
        "large-default": [("current-second", 0)],
    }
    for name in redemptions:
        group = name.removeprefix("redeem-")
        assert labels[name]["quote"]["amount"] == round(10**12 / 15)
        owner = group + "-default"
        image = wires[name]["signed_key_images"][0]
        inputs = [
            v
            for v in expected[owner]
            if wires[v[0]]["opened"][v[1]]["key_image"] == image
        ]
        assert len(inputs) == 1
        expected[owner].remove(inputs[0])
        if len(wires[name]["opened"]) == 2:
            expected[owner].append((name, 1))
    for owner, notes in expected.items():
        assert {
            (n["id"], n["index"], n["amount"]) for n in finish[owner]["payments"]
        } == {
            (labels[name]["tx"], i, wires[name]["opened"][i]["amount"])
            for name, i in notes
        }


def ring_trials(root, results, pages, members, labels, wires):
    probes = {}
    for label, seed, when in (
        ("old-first-100", "old-funding", "age-old-100"),
        ("old-renew-100", "old-first", "age-100"),
        ("current-first-100", "current-funding", "age-100"),
        ("old-renew-200", "old-first", "age-200"),
        ("current-renew-100", "current-first", "age-current-change-100"),
        ("old-renew-final", "old-first", "age-current-sweep"),
        ("sweep-quote", "current-second", "age-current-sweep"),
    ):
        d = results / label
        r = read(d / "result.json")
        assert (
            r["approvals"] == 0
            and read(d / "rpc-counts.json")["calls"].get("wallet_submitAtParent", 0)
            == 0
        )
        head = read(root / ("command-" + when + ".done"))
        assert pages[head["height"] - 1]["block"] == head["tip"]
        draws = eligible_windows(
            members[wires[seed]["input_epoch"]],
            labels[seed]["chain"]["receipts"][0]["height"],
            head["height"],
        )
        if r["outcome"] == "quote":
            assert draws["fundableDraws"] > 0 and r["quote"]["parent"] == head["tip"]
        else:
            assert r["outcome"] == "refused"
        probes[label] = dict(tipHeight=head["height"], wallet=r["outcome"], **draws)
        if r["outcome"] == "refused":
            probes[label]["reason"] = r["reason"]
    return probes


def transfer_summary(payments, labels, wires):
    settled = {}
    for name in payments:
        row = labels[name]
        w = wires[name]
        q = row["quote"]
        conf = row["chain"]["receipts"][0]
        settled[name] = dict(
            hash=row["tx"],
            confirmedHeight=conf["height"],
            reviewHeight=q["height"],
            parentHeight=row["spendParentHeight"],
            reviewSeconds=round(row["readSeconds"], 2),
            approvals=row["approvals"],
            amountPico=q["amount"],
            feePico=q["fee"],
            changePico=q["change"],
            origin=w["input_epoch"],
            grossPico=int(w["gross"]),
            nativeFactor=w["nativeFactor"],
            maxWeight=w["maxWeight"],
            oldest=w["oldest"],
            signers=min(x["signers"] for x in row["chain"]["certificates"]),
        )
    return settled


def verify(root, matched):
    results = root / "results"
    recipients, redemptions = recipient_trials(results)
    payments = (*PAYMENTS, *redemptions)
    prior_tools = matched / "tools"
    sys.path[:0] = [str(matched), str(prior_tools)]
    import inventory
    from verify_payments import verify as verify_wires

    tools = root / "readers"
    vectors = prior_tools / "slip10_mnemonic.json"
    # The additional sponsor uses a published test vector in this isolated rehearsal.
    os.environ["BOTHO_TEST_WALLET_CURRENT"] = read(vectors)[35]["phrase"]
    try:
        wires = verify_wires(results, tools, vectors, payments)
    finally:
        del os.environ["BOTHO_TEST_WALLET_CURRENT"]
    receipt = read(results / "snapshot.json")
    cfg = results / "five/committee.json"
    c = read(cfg)
    assert c["threshold"] == 4 and len(set(c["members"])) == 5
    previous = read(matched / "results/five/committee.json")
    assert {m.split("/p2p/")[-1] for m in c["members"]}.isdisjoint(
        m.split("/p2p/")[-1] for m in previous["members"]
    )
    opening = read(root / "opening.json")
    assert (
        c["anchor_height"] == opening["height"] == 17002
        and c["anchor_hash"] == opening["tip"] == read(matched / "opening.json")["tip"]
    )
    closing = read(results / "closing.json")
    assert len(closing) == 5 and closing.count(closing[0]) == 5
    assert (
        closing[0]["height"] == receipt["height"]
        and closing[0]["tip"] == receipt["tip"]
    )
    assert closing[0]["total_tx"] == len(payments)
    labels = {name: read(results / name / "result.json") for name in payments}
    refs = {row["tx"]: label for label, row in labels.items()}
    assert len(refs) == len(payments)

    with tempfile.TemporaryDirectory() as stage:
        tmp = Path(stage)
        with (
            gzip.open(root / "closing.snapshot.gz", "rb") as inp,
            (tmp / "snapshot").open("wb") as out,
        ):
            shutil.copyfileobj(inp, out)
        platform = "linux" if sys.platform.startswith("linux") else "macos"

        def call(*args):
            return json.loads(
                subprocess.check_output(
                    [
                        prior_tools / f"ledger-{platform}",
                        "--network",
                        "mainnet",
                        "--ledger",
                        tmp / "db",
                        *args,
                    ]
                )
            )

        assert (
            call(
                "snapshot-restore",
                "--input",
                tmp / "snapshot",
                "--committee",
                cfg,
                "--tip",
                receipt["tip"],
                "--state-root",
                receipt["state_root"],
            )
            == receipt
        )
        assert call("status") == closing[0]
        pages = inventory.pages(tmp / "db", prior_tools, receipt["height"])
        roles = [
            ("merchant", 2, True),
            ("current", 35, True),
            ("small", 30, True),
            ("large", 42, True),
        ]
        start = inventory.collect(
            pages, opening["height"], cfg, prior_tools, vectors, roles
        )
        finish = inventory.collect(
            pages, receipt["height"], cfg, prior_tools, vectors, roles
        )
        assert all(v["total"] == 0 for v in start.values())
        assert all(v["rewards"] == 0 for v in finish.values())
        members = funding_history(pages, call, refs, labels, wires)
        verify_spends(results, labels, wires, redemptions, call)
        verify_balances(labels, wires, redemptions, finish)
        assert (
            wires["old-funding"]["input_epoch"]
            == wires["old-first"]["input_epoch"]
            == 0
        )
        assert all(
            wires[k]["input_epoch"] == 1 for k in PAYMENTS if k.startswith("current")
        )
        balances = {k: v["total"] for k, v in finish.items()}

    probes = ring_trials(root, results, pages, members, labels, wires)
    settled = transfer_summary(payments, labels, wires)
    receipts = {
        o["key_image"]: (k, i)
        for k, w in wires.items()
        for i, o in enumerate(w["opened"])
    }
    for name, w in wires.items():
        real = w["signed_key_images"][0]
        if real in receipts:
            source, index = receipts[real]
            draws = eligible_windows(
                members[w["input_epoch"]],
                settled[source]["confirmedHeight"],
                settled[name]["reviewHeight"],
            )
            assert draws["fundableDraws"] > 0
            settled[name]["spentReceipt"] = {"payment": source, "index": index}
            settled[name]["walletWindowsAtReview"] = draws
    # The modeled future contains no additional closed-origin outputs. Active rewards keep accruing in their own epoch.
    treasury_at_close = {}
    for label, i in (("old-funding", 1), ("current-funding", 1), ("current-sweep", 0)):
        output = wires[label]["opened"][i]
        assert output["wallet"] == "payer"
        treasury_at_close[label] = {
            "amountPico": output["amount"],
            **eligible_windows(
                members[output["origin"]],
                settled[label]["confirmedHeight"],
                receipt["height"],
            ),
        }
    created = settled["old-first"]["confirmedHeight"]
    first_age = next(
        age
        for age in range(20, 17280, 20)
        if eligible_windows(members[0], created, created + age)["fundableDraws"]
    )
    return {
        "build": read(root / "build.json"),
        "opening": opening,
        "closing": receipt,
        "transactions": settled,
        "probes": probes,
        "recipientInvoices": recipients,
        "treasuryOutputsAtClose": treasury_at_close,
        "closingBalancePico": balances,
        "oldChangeFirstPossibleAgeWithoutNewOldOutputs": first_age,
        "oldChangeFirstPossibleWindows": eligible_windows(
            members[0], created, created + first_age
        ),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packet", type=Path)
    parser.add_argument("matched", type=Path)
    args = parser.parse_args()
    print(
        json.dumps(
            verify(args.packet.resolve(), args.matched.resolve()),
            indent=2,
            sort_keys=True,
        )
    )
