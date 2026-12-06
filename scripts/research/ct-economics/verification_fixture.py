"""Collect public inputs of certified rehearsal transfers from the signed evidence packets."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import subprocess

# Each row names a signed exercise, payment directory and pinned public committee.
SOURCES = {
    "ct-wallet-single-approval-35b08c36-20261205": [
        ("reading-arm/results/" + name, "reading-arm/results/five")
        for name in (
            "inputs-01-review-30",
            "inputs-03-review-15",
            "inputs-03-review-30",
            "inputs-08-review-15",
            "inputs-08-review-30",
            "inputs-16-review-30",
        )
    ],
    "ct-miner-funding-472b1a5a-20261206": [
        (phase + "/payment", phase + "/five") for phase in ("cold", "advancing")
    ],
    "ct-wallet-fee-ceiling-e634282a-20261206": [
        ("payments/" + name, "payments/five")
        for name in ("candidate-capped", "large", "uncapped-settled")
    ],
    "ct-merchant-incidence-b13ab559-20261206": [
        ("live/ordinary/second-supplier", "live/ordinary/five")
    ],
    "ct-mixed-invoice-access-ba6d0be3-20261206": [("live/older", "live/five")],
    "ct-wallet-single-receipt-0b715784-20261206": [
        ("results/" + name, "results/five") for name in ("exact", "ordinary-sale")
    ],
}


REHEARSAL_SIGNER = "73AB23AA31E60B762EE31D79509270807A93B257"


class SignedPacket:
    def __init__(self, root):
        self.root = root
        status = subprocess.check_output(
            ["gpg", "--status-fd=1", "--verify", "SHA256SUMS.asc", "SHA256SUMS"],
            cwd=root,
            text=True,
        )
        if not any(
            line.split()[:3] == ["[GNUPG:]", "VALIDSIG", REHEARSAL_SIGNER]
            for line in status.splitlines()
        ):
            raise ValueError(f"Unexpected rehearsal signer in {root.name}")
        self.digests = {}
        for line in (root / "SHA256SUMS").read_text().splitlines():
            digest, name = line.split(maxsplit=1)
            self.digests[Path(name)] = digest

    def read(self, name):
        body = (self.root / name).read_bytes()
        if hashlib.sha256(body).hexdigest() != self.digests[Path(name)]:
            raise ValueError(f"Digest mismatch for {name}")
        return body


def collect(folder):
    cases = []
    for packet, locations in SOURCES.items():
        read = SignedPacket(folder / packet).read

        for directory, pin in locations:
            src = Path(directory)

            def reply(method):
                return json.loads(read(src / (method + ".json")))["reply"]["result"]

            context = reply("wallet_getFundingContext")
            # A validator reconstructs rewards from these public fields. The optional
            # KEM ciphertext is only needed by a wallet scanning for its own funds.
            for record in context["records"]:
                record.pop("kemCiphertext", None)
            wire = read(src / "payment.tx")
            tx = hashlib.sha256(
                b"Botho settled CT1 transaction v1\0" + wire
            ).hexdigest()
            receipt = json.loads(read(src / "result.json"))
            assert receipt["tx"] == tx and context["parent"] == wire[72:104].hex()
            page = read(src / "decision-page-0.bin")
            assert int.from_bytes(page[:4], "little") == 1
            assert (
                int.from_bytes(page[4:8], "little") == len(wire)
                and page[8 : 8 + len(wire)] == wire
            )
            cases.append(
                dict(
                    label=packet.split("-2026")[0] + "/" + directory,
                    tx=tx,
                    committee=json.loads(read(Path(pin) / "committee.json")),
                    context=context,
                    decision=reply("wallet_getDecisionProof"),
                    batch=page.hex(),
                )
            )
    assert len({row["tx"] for row in cases}) == len(cases)
    return cases


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    records = (
        json.dumps(collect(args.archive), separators=(",", ":"), sort_keys=True) + "\n"
    )
    with (
        args.output.open("wb") as raw,
        gzip.GzipFile(
            filename="", mode="wb", fileobj=raw, mtime=0, compresslevel=9
        ) as zipped,
    ):
        zipped.write(records.encode())
