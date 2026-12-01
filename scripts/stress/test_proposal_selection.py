"""Offline #1731 evidence tests. All proposal/ledger data in this file are fixtures."""

import copy
import hashlib
import io
import json
from pathlib import Path
import sqlite3
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from fee_evidence import signed_fee_evidence
import proposal_selection as proof


def txid(i):
    return f"{i:064x}"


def tar_bytes(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as archive:
        for name, data in files.items():
            header = tarfile.TarInfo("./" + name)
            header.size = len(data)
            archive.addfile(header, io.BytesIO(data))
    return buf.getvalue()


class ProposalEvidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.archive = self.root / "final-evidence"
        self.archive.mkdir()
        self.reader = self.root / "fixture-reader"
        self.reader.write_bytes(b"test reader")
        self.checkpoint = self.root / "checkpoint"
        self.checkpoint.write_bytes(b"test prestate")
        self.blocks, self.profiles, self.rows, self.lines = {}, {}, [], []
        for height, selected_tiers in [(2, {4}), (3, {2, 4})]:
            mint, parent = txid(10000 + height), txid(20000 + height)
            rows = []
            profiles = {}
            for tier in (1, 2, 4):
                h = txid(height * 10 + tier)
                paid = 100000000 * tier
                signed = dict(
                    hash=h,
                    fee=paid,
                    baseline_fee=100000000,
                    fee_multiplier=tier,
                    bytes=9000,
                    input_count=1,
                    outputs=[{"amount": 1000000}],
                    cohort=height,
                )
                signed["fee_evidence"] = signed_fee_evidence(signed, tier)
                self.rows.append((f"phase-{height:02d}{tier}", h, paid, 1000000, json.dumps(signed)))
                profiles[h] = dict(
                    hash=h,
                    fee=paid,
                    height=height if tier in selected_tiers else height + 10,
                    settlement=False,
                    claimed_factor=1000,
                    effective_factor=1600,
                    shape=dict(bytes=9000, rings=[16], outputs=[[1, False, 1088]]),
                )
                rows.append([h, paid, tier in selected_tiers])
            rows.extend([txid(1000 + i), 500000000, True] for i in range(99 - len(selected_tiers)))
            self.profiles.update(profiles)
            self.blocks[height] = dict(
                height=height,
                hash=txid(30000 + height),
                parent_hash=parent,
                mint=mint,
                transfers=[[h, fee] for h, fee, chosen in rows if chosen],
                profiles=[],
            )
            self.lines.append(
                "2026-01-01T00:00:02+00:00 host botho[12]: TRACE "
                + proof.MESSAGE
                + f" slot={height + 5} parent_height={height - 1} parent_hash={parent} mint={mint}"
                + f" transfer_slots=99 eligible_transfers={len(rows)} complete=true candidates="
                + json.dumps(rows)
            )
        window = dict(run_id="test-a", start=1767225601, end=1767225610, plan_sha256=txid(90))
        (self.root / "campaign-start.json").write_text(json.dumps(window))
        dbfile = self.root / "journal.sqlite"
        db = sqlite3.connect(dbfile)
        with db:
            db.executescript(
                "CREATE TABLE intents(id,hash,fee,amount,info,kind,state);"
                "CREATE TABLE meta(key,value);CREATE TABLE events(state, detail);"
            )
            db.executemany(
                "INSERT INTO meta VALUES(?,?)",
                [
                    (key, json.dumps(value))
                    for key, value in dict(
                        start=window["start"],
                        end=window["end"],
                        plan_digest=window["plan_sha256"],
                        status="complete",
                    ).items()
                ],
            )
            db.executemany("INSERT INTO intents VALUES(?,?,?,?,?,'campaign','reconciled')", self.rows)
        db.close()
        nested = tar_bytes({"var/lib/botho-controller-test-a/journal.sqlite": dbfile.read_bytes()})
        (self.archive / "controller.tar.gz").write_bytes(tar_bytes({"state.tar.gz": nested}))
        self.validators()

    def validators(self):
        for role in proof.ROLES:
            db = role.encode()
            receipt = dict(
                run="test",
                role=role,
                method="lmdb-read-transaction",
                sha256=hashlib.sha256(db).hexdigest(),
                size=len(db),
            )
            files = {
                "ledger-snapshot.json": json.dumps(receipt).encode(),
                "state.tar.gz": tar_bytes({"var/lib/botho-test/ledger/data.mdb": db}),
                "node.journal": ("\n".join(self.lines) + "\n").encode() if role == "n1" else b"",
            }
            (self.archive / (role + ".tar.gz")).write_bytes(tar_bytes(files))

    def read(self, reader, ledger, requests, checkpoint=None):
        rows = []
        for req in requests:
            block = copy.deepcopy(self.blocks[req["height"]])
            if checkpoint is not None:
                block["profiles"] = [self.profiles[h] for h in req["hashes"]]
            rows.append(block)
        return rows

    def audit(self, read=None):
        with patch.object(proof, "read_blocks", side_effect=read or self.read):
            return proof.audit(self.root, self.reader, self.checkpoint)

    def test_three_tiers_must_cross_both_boundaries(self):
        result = self.audit()
        self.assertEqual(result["priority"], "observed")
        self.assertEqual(set(result["witnesses"]), {"4>1", "4>2", "2>1"})
        self.assertFalse(result["fee_coverage"]["coverage_complete"])
        self.lines.pop()
        self.validators()
        result = self.audit()
        self.assertEqual(result["priority"], "not_exercised")
        self.assertNotIn("2>1", result["witnesses"])

    def test_proposal_parent_mint_members_and_independent_ledgers(self):
        for key in ("parent_hash", "mint", "transfers"):
            with self.subTest(key=key):

                def changed(reader, ledger, requests, checkpoint=None):
                    results = self.read(reader, ledger, requests, checkpoint)
                    for row in results:
                        row[key] = row[key][:-1] if key == "transfers" else txid(99999)
                    return results

                self.assertEqual(self.audit(changed)["counts"]["different_final_selection"], 2)

        def split(reader, ledger, requests, checkpoint=None):
            rows = self.read(reader, ledger, requests, checkpoint)
            if ledger.name == "n5.mdb":
                rows[0]["hash"] = txid(99999)
            return rows

        with self.assertRaisesRegex(ValueError, "five validator blocks disagree"):
            self.audit(split)

    def test_signed_shape_and_both_fee_factors(self):
        for key, value in (
            ("claimed_factor", 1100),
            ("effective_factor", 1800),
            ("shape", dict(bytes=9000, rings=[32], outputs=[[1, False, 1088]])),
        ):
            with self.subTest(key=key):
                profile = self.profiles[txid(24)]
                with patch.dict(profile, {key: value}):
                    result = self.audit()
                self.assertEqual(result["priority"], "not_exercised")
                self.assertEqual(result["counts"]["unmatched_shape_factors_or_paid_tiers"], 1)

    def test_higher_eligible_fee_omitted_is_reported(self):
        event = self.lines[0]
        head, raw = event.split(" candidates=")
        rows = json.loads(raw)
        rows[0][2], rows[2][2] = True, False
        self.lines[0] = head + " candidates=" + json.dumps(rows)
        self.validators()
        result = self.audit()
        self.assertEqual(result["priority"], "inverted")
        self.assertEqual(len(result["local_fee_inversions"]), 1)

    def ranked_lines(self):
        lines = []
        for original in self.lines:
            head, raw = original.split(" candidates=")
            fields = proof.FIELDS.search(head + " candidates=" + raw)
            slot, parent_height, parent, mint, cap, count, _, _ = fields.groups()
            # This fixture sets density proportional to the paid fee.
            ranked = [[h, fee, fee // 10000] for h, fee, _ in json.loads(raw)]
            ranked.sort(key=lambda row: (-row[2], row[0]))
            prefix = original.split(proof.MESSAGE)[0]
            lines.append(
                prefix
                + proof.RANKED
                + f" height={int(parent_height) + 1} parent_hash={parent} mint={mint}"
                + f" transfer_slots={cap} pending={count} complete=true ranked="
                + json.dumps(ranked)
            )
            digest = hashlib.sha256(b"".join(bytes.fromhex(h) for h in sorted(r[0] for r in ranked[:99])))
            lines.append(
                prefix
                + proof.ADMITTED
                + f" slot={slot} parent_height={parent_height} parent_hash={parent}"
                + f" mint={mint} transfers=99 digest={digest.hexdigest()}"
            )
        return lines

    def test_admitted_ranked_cutoff_and_inner_trace_count_each_cohort_once(self):
        inner = list(self.lines)
        self.lines = self.ranked_lines()
        self.validators()
        result = self.audit()
        self.assertEqual(result["priority"], "observed")
        self.assertEqual(result["counts"]["admitted_ranked_handoffs"], 2)
        self.lines.extend(inner)
        self.validators()
        self.assertEqual(self.audit()["preferred_comparisons"], result["preferred_comparisons"])

    def test_handoff_requires_same_process_parent_mint_and_admitted_prefix(self):
        rank, admission = self.ranked_lines()[:2]

        def parse(lines):
            return list(proof.handoff_events([line.encode() for line in lines], {"start": 0, "end": 2**32}))

        self.assertEqual(len(parse([rank, rank, admission])), 1)
        for changed in (
            admission.replace("botho[12]", "botho[15]"),
            admission.replace("parent_height=1", "parent_height=8"),
            admission.replace("parent_hash=" + txid(20002), "parent_hash=" + txid(20003)),
            admission.replace("mint=" + txid(10002), "mint=" + txid(10003)),
            admission.replace("transfers=99", "transfers=97"),
            admission.split("digest=")[0] + "digest=" + txid(9999),
        ):
            self.assertEqual(parse([rank, changed]), [])
        self.assertEqual(parse([admission, rank]), [])
        head, encoded = rank.split(" ranked=")
        rows = json.loads(encoded)
        rows[-1][0] = txid(30000)
        self.assertEqual(parse([rank, head + " ranked=" + json.dumps(rows), admission]), [])
        rows.reverse()
        with self.assertRaisesRegex(ValueError, "ranks or tie order"):
            parse([head + " ranked=" + json.dumps(rows), admission])

    def test_prior_trace_version_and_wrong_window_do_not_count(self):
        self.lines[0] = self.lines[0].replace(proof.MESSAGE, "Local proposal transfer selection")
        self.lines[1] = self.lines[1].replace("00:00:02", "00:00:15")
        self.validators()
        with patch.object(proof, "read_blocks", side_effect=AssertionError("unexpected ledger query")):
            self.assertEqual(proof.audit(self.root, self.reader, None)["counts"]["trace_events"], 0)

    def test_incomplete_malformed_and_under_capacity_traces(self):
        head, data = self.lines[0].split(" candidates=")
        oversize = head.replace(
            "eligible_transfers=101 complete=true", "eligible_transfers=257 complete=false"
        )
        self.assertEqual(proof.parse_event(oversize + " candidates=[]", 0, 2**32), {"complete": False})
        for line in (
            head + " candidates=[]",
            self.lines[0].replace("transfer_slots=99", "transfer_slots=5"),
            head + " candidates=" + json.dumps([json.loads(data)[0]] * 101),
        ):
            with self.assertRaises(ValueError):
                proof.parse_event(line, 0, 2**32)


if __name__ == "__main__":
    unittest.main()
