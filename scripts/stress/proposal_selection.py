"""Corroborate fee-selection traces against a closed campaign's journal and five ledgers."""

import argparse
from collections import Counter, defaultdict
from contextlib import closing
from dataclasses import dataclass
from datetime import datetime
import hashlib
import json
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tarfile
import tempfile

from fee_evidence import signed_fee_evidence, summarize_fees
from runtime import Gate

ROLES = tuple(f"n{i}" for i in range(1, 6))
HASH = r"[0-9a-f]{64}"
MESSAGE = "Accepted local proposal transfer selection"
FIELDS = re.compile(
    rf"{MESSAGE} slot=(\d+) parent_height=(\d+) parent_hash=({HASH}) mint=({HASH}) "
    r"transfer_slots=(\d+) eligible_transfers=(\d+) complete=(true|false) candidates=(\[.*\])$"
)
RANKED = "Ranked mempool for mint"
ADMITTED = "Admitted proposal transfer digest"
RANK_FIELDS = re.compile(
    rf"{RANKED} height=(\d+) parent_hash=({HASH}) mint=({HASH}) "
    r"transfer_slots=(\d+) pending=(\d+) complete=(true|false) ranked=(\[.*\])$"
)
ADMIT_FIELDS = re.compile(
    rf"{ADMITTED} slot=(\d+) parent_height=(\d+) parent_hash=({HASH}) mint=({HASH}) "
    rf"transfers=(\d+) digest=({HASH})$"
)
PROCESS = re.compile(r"\bbotho\[(\d+)\]: .*?\bTRACE\b")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
PAIRS = ((1, 2), (1, 4), (2, 4))


@dataclass(frozen=True, slots=True)
class Payment:
    phase: str
    cohort: int | str
    amount: int
    tier: int
    paid: int
    wire_size: int
    inputs: int
    outputs: int


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def parse_event(line, start, end):
    if MESSAGE not in line:
        return None
    line = ANSI.sub("", line.rstrip())
    when = datetime.fromisoformat(line.split(" ", 1)[0])
    require(when.tzinfo is not None, "validator timestamp lacks offset")
    if not start <= when.timestamp() < end:
        return None
    match = FIELDS.search(line)
    require(
        match and re.search(r"\bbotho\[\d+\]: .*?\bTRACE\b", line[: match.start()]),
        "malformed validator selection event",
    )
    slot, height, parent, mint, cap, total, complete, data = match.groups()
    cap, total = int(cap), int(total)
    rows = json.loads(data)
    require(cap == 99 and total > cap, "wrong production proposal capacity or uncontended event")
    require(type(rows) is list, "invalid candidate list")
    if complete == "false":
        require(total > 256 and not rows, "inconsistent incomplete trace")
        return {"complete": False}
    require(len(rows) == total <= 256, "truncated candidate list")
    candidates = {}
    for tx_hash, fee, selected in rows:
        require(
            re.fullmatch(HASH, tx_hash)
            and tx_hash not in candidates
            and tx_hash != mint
            and type(fee) is int
            and 0 < fee < 2**64
            and type(selected) is bool,
            "invalid or duplicate candidate",
        )
        candidates[tx_hash] = (fee, selected)
    require(
        sum(selected for _, selected in candidates.values()) == cap, "selection does not fill available slots"
    )
    return {
        "complete": True,
        "slot": int(slot),
        "height": int(height) + 1,
        "parent": parent,
        "mint": mint,
        "candidates": candidates,
    }


def ranked_prefix(mint, cap, count, complete, data):
    rows = json.loads(data)
    require(isinstance(rows, list), "invalid handoff candidate list")
    if complete == "false":
        require(count > 256 and not rows, "inconsistent incomplete handoff")
        return None
    require(len(rows) == count <= 256, "truncated handoff candidate list")
    candidates = {}
    previous = None
    for index, (tx_hash, fee, density) in enumerate(rows):
        require(
            re.fullmatch(HASH, tx_hash)
            and tx_hash not in candidates
            and tx_hash != mint
            and type(fee) is int
            and 0 < fee < 2**64
            and type(density) is int
            and 0 <= density < 2**64,
            "invalid ranked transfer",
        )
        rank = (-density, tx_hash)
        require(previous is None or previous < rank, "handoff ranks or tie order disagree")
        previous = rank
        candidates[tx_hash] = (fee, index < cap)
    selected = sorted(h for h, (_, picked) in candidates.items() if picked)
    digest = hashlib.sha256(b"".join(bytes.fromhex(h) for h in selected)).hexdigest()
    return digest, candidates


def handoff_events(lines, window):
    """Join each ranked handoff to a later admission by this validator process."""
    pending = {}
    height_seen = None
    markers = (RANKED.encode(), ADMITTED.encode())
    for raw in lines:
        if MESSAGE.encode() in raw:
            event = parse_event(raw.decode(), window["start"], window["end"])
            if event is not None:
                yield event
            continue
        if not any(marker in raw for marker in markers):
            continue
        line = ANSI.sub("", raw.decode().rstrip())
        when = datetime.fromisoformat(line.split(" ", 1)[0])
        require(when.tzinfo is not None, "validator timestamp lacks offset")
        if not window["start"] <= when.timestamp() < window["end"]:
            continue
        ranking = RANKED in line
        fields = (RANK_FIELDS if ranking else ADMIT_FIELDS).search(line)
        require(fields, "malformed mempool handoff or admission")
        process = PROCESS.search(line[: fields.start()])
        require(process, "missing validator process on handoff or admission")
        pid = process[1]
        if ranking:
            height, parent, mint, cap, count, complete, data = fields.groups()
            cap, count, height = int(cap), int(count), int(height)
            require(cap == 99 and count > cap, "wrong handoff capacity or uncontended ranking")
            # A new tip or process starts a fresh set of possible mints. Never
            # attribute a handoff on an abandoned parent to another opportunity.
            current = pid, height, parent
            if current != height_seen:
                pending.clear()
                height_seen = current
            record = ranked_prefix(mint, cap, count, complete, data)
            # A digest identifies only winners. Conflicting records for the
            # same mint leave its losing population ambiguous.
            if mint not in pending:
                pending[mint] = record
            elif pending[mint] != record:
                pending[mint] = None
        else:
            slot, parent_height, parent, mint, count, digest = fields.groups()
            height = int(parent_height) + 1
            if (pid, height, parent) != height_seen:
                continue
            ranked = pending.get(mint)
            if int(count) == 99 and ranked and ranked[0] == digest:
                yield {
                    "source": "mempool",
                    "complete": True,
                    "slot": int(slot),
                    "height": height,
                    "parent": parent,
                    "mint": mint,
                    "candidates": ranked[1],
                }


def stream_members(archive, names, visit):
    """Read only named regular files, including from nested streaming tar files."""
    seen = set()
    with tarfile.open(fileobj=archive, mode="r|*") as tar:
        for member in tar:
            name = member.name.removeprefix("./")
            if name in names:
                require(member.isfile() and name not in seen, "invalid or repeated archive member " + name)
                seen.add(name)
                with tar.extractfile(member) as data:
                    visit(name, data)
    return seen


def open_journal(archive, attempt, dest, window):
    prefix = f"var/lib/botho-controller-{attempt}/"
    db_name = prefix + "journal.sqlite"
    names = {db_name, db_name + "-wal"}

    def extract(_, nested):
        def copy(name, data):
            with (dest / Path(name).name).open("xb") as output:
                shutil.copyfileobj(data, output)

        require(db_name in stream_members(nested, names, copy), "campaign journal is missing")

    with archive.open("rb") as stream:
        require(stream_members(stream, {"state.tar.gz"}, extract), "controller state is missing")
    with closing(sqlite3.connect((dest / "journal.sqlite").as_uri() + "?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row

        def meta(key):
            return json.loads(db.execute("SELECT value FROM meta WHERE key=?", (key,)).fetchone()[0])

        require(
            meta("start") == window["start"]
            and meta("end") == window["end"]
            and meta("plan_digest") == window["plan_sha256"]
            and meta("status") == "complete",
            "controller journal disagrees with the closed campaign",
        )
        payments = {}
        for row in db.execute(
            "SELECT id, hash, fee, amount, info FROM intents WHERE kind='campaign' AND state='reconciled'"
        ):
            info = json.loads(row["info"])
            if info.get("cohort") is None:
                continue
            tier = info["fee_multiplier"]
            signed = signed_fee_evidence(info, tier)
            require(
                info["fee_evidence"] == signed and info["hash"] == row["hash"] and info["fee"] == row["fee"],
                "reconciled payment disagrees with signed fee evidence",
            )
            payments[row["hash"]] = Payment(
                row["id"].rsplit("-", 1)[0],
                info["cohort"],
                row["amount"],
                tier,
                row["fee"],
                info["bytes"],
                info["input_count"],
                len(info["outputs"]),
            )
        all_rows = (dict(row) for row in db.execute("SELECT state, fee, info FROM intents"))
        quotes = (
            json.loads(row[0]) for row in db.execute("SELECT detail FROM events WHERE state='fee_quote'")
        )
        coverage = summarize_fees(all_rows, quotes)
    return payments, coverage


def read_validator(archive, role, run, window):
    events = []
    receipt = {}

    def visit(name, data):
        if name == "ledger-snapshot.json":
            receipt.update(json.load(data))
        else:
            events.extend(handoff_events(data, window))

    with archive.open("rb") as stream:
        names = {"ledger-snapshot.json", "node.journal"}
        require(
            stream_members(stream, names, visit) == names, "missing validator journal or snapshot receipt"
        )
    require(
        receipt.get("run") == run
        and receipt.get("role") == role
        and receipt.get("method") == "lmdb-read-transaction"
        and re.fullmatch(HASH, receipt.get("sha256", "")),
        "validator snapshot identity mismatch",
    )
    return events, receipt


def extract_ledger(archive, run, receipt, dest):
    member = f"var/lib/botho-{run}/ledger/data.mdb"

    def extract(_, nested):
        def copy(_, data):
            with dest.open("xb") as target:
                shutil.copyfileobj(data, target, 1024 * 1024)

        require(stream_members(nested, {member}, copy), "archived LMDB file is missing")

    with archive.open("rb") as stream:
        require(stream_members(stream, {"state.tar.gz"}, extract), "validator state archive is missing")
    require(
        dest.stat().st_size == receipt["size"] and sha(dest) == receipt["sha256"],
        "archived ledger checksum mismatch",
    )


def read_blocks(reader, ledger, requests, checkpoint=None):
    cmd = [reader, "--ledger", ledger]
    if checkpoint is not None:
        cmd.extend(["--checkpoint", checkpoint])
    data = "".join(json.dumps(request) + "\n" for request in requests)
    run = subprocess.run(cmd, input=data, text=True, stdout=subprocess.PIPE, check=True)
    rows = [json.loads(line) for line in run.stdout.splitlines()]
    require(
        [r["height"] for r in rows] == [r["height"] for r in requests], "ledger reader returned wrong heights"
    )
    return rows


def same_proposal(event, block):
    selected = {h: fee for h, (fee, picked) in event["candidates"].items() if picked}
    return (
        event["height"] == block["height"]
        and event["parent"] == block["parent_hash"]
        and event["mint"] == block["mint"]
        and selected == dict(block["transfers"])
    )


def cohorts(event, payments):
    groups = defaultdict(dict)
    for tx_hash, (offered, _) in event["candidates"].items():
        if tx_hash not in payments:
            continue
        payment = payments[tx_hash]
        require(offered == payment.paid, "trace priority differs from signed fee")
        tiers = groups[payment.phase, payment.cohort, payment.amount]
        require(payment.tier not in tiers, "duplicate tier within the same scheduled cohort")
        tiers[payment.tier] = tx_hash
    return [tiers for tiers in groups.values() if set(tiers) == {1, 2, 4}]


def compare(event, tiers, payments, profiles):
    family = set()
    for tx_hash in tiers.values():
        profile = profiles[tx_hash]
        payment = payments[tx_hash]
        shape = profile["shape"]
        require(
            profile["height"] >= event["height"]
            and (profile["height"] == event["height"]) == event["candidates"][tx_hash][1],
            "transaction location disagrees with finalized proposal",
        )
        require(
            profile["fee"] == payment.paid
            and shape["bytes"] == payment.wire_size
            and len(shape["rings"]) == payment.inputs
            and len(shape["outputs"]) == payment.outputs
            and not profile["settlement"],
            "signed transaction shape or fee mismatch",
        )
        family.add(
            (json.dumps(shape, sort_keys=True), profile["claimed_factor"], profile["effective_factor"])
        )
    if len(family) != 1 or any(payments[tiers[t]].paid != t * payments[tiers[1]].paid for t in (2, 4)):
        return None
    outcomes = {}
    for low, high in PAIRS:
        low_selected = event["candidates"][tiers[low]][1]
        high_selected = event["candidates"][tiers[high]][1]
        if high_selected != low_selected:
            outcomes[f"{high}>{low}"] = "preferred" if high_selected else "inverted"
    return outcomes


def corroborate_blocks(reader, archives, run, receipts, events, work):
    requests = [{"height": h} for h in sorted({event["height"] for _, event in events})]
    agreed = {}
    for role in ROLES:
        db = work / (role + ".mdb")
        extract_ledger(archives / (role + ".tar.gz"), run, receipts[role], db)
        blocks = read_blocks(reader, db, requests)
        if role == ROLES[0]:
            agreed = {row["height"]: row for row in blocks}
        else:
            require(all(row == agreed[row["height"]] for row in blocks), "five validator blocks disagree")
            db.unlink()
    return agreed


def matched_proposals(events, agreed, payments, counts):
    matched = []
    seen = set()
    for role, event in events:
        if not same_proposal(event, agreed[event["height"]]):
            counts["different_final_selection"] += 1
            continue
        counts["corroborated_events"] += 1
        for tiers in cohorts(event, payments):
            identity = (role, event["slot"], event["parent"], event["mint"], tuple(sorted(tiers.items())))
            if identity in seen:
                continue
            seen.add(identity)
            matched.append((event["height"], role, event, tiers))
    return sorted(matched, key=lambda item: item[0])


def grade_cohorts(matched, agreed, payments, counts, reader, ledger, checkpoint):
    comparisons, witnesses, violations = Counter(), {}, []
    if not matched:
        return comparisons, witnesses, violations
    require(checkpoint is not None, "a canonical checkpoint is needed for signed cohort pricing")
    requests = [{"height": h, "hashes": list(tiers.values())} for h, _, _, tiers in matched]
    rows = read_blocks(reader, ledger, requests, checkpoint)
    for (height, role, event, tiers), row in zip(matched, rows):
        profiles = {p["hash"]: p for p in row.pop("profiles")}
        require(row == {k: v for k, v in agreed[height].items() if k != "profiles"}, "profiled block changed")
        outcomes = compare(event, tiers, payments, profiles)
        if outcomes is None:
            counts["unmatched_shape_factors_or_paid_tiers"] += 1
            continue
        counts["matched_cohorts"] += 1
        for pair, outcome in outcomes.items():
            example = profiles[tiers[1]]
            evidence = {
                "validator": role,
                "slot": event["slot"],
                "parent": event["parent"],
                "block": row["hash"],
                "height": height,
                "mint": event["mint"],
                "pair": pair,
                "tiers": {
                    tier: {
                        "hash": h,
                        "fee": profiles[h]["fee"],
                        "selected": event["candidates"][h][1],
                        "committed_height": profiles[h]["height"],
                    }
                    for tier, h in sorted(tiers.items())
                },
                "shape": example["shape"],
                "claimed_factor": example["claimed_factor"],
                "effective_factor": example["effective_factor"],
            }
            if outcome == "inverted":
                violations.append(evidence)
            else:
                comparisons[pair] += 1
                witnesses.setdefault(pair, evidence)
    return comparisons, witnesses, violations


def audit(fleet, reader, checkpoint):
    window = json.loads((fleet / "campaign-start.json").read_bytes())
    attempt = window["run_id"]
    archives = fleet / "final-evidence"
    sources = {role: sha(archives / (role + ".tar.gz")) for role in ("controller", *ROLES)}
    index = fleet / "campaign-archive-review.json"
    if index.is_file():
        manifest = json.loads(index.read_bytes())
        require(
            all(manifest["host_sha256"][role] == digest for role, digest in sources.items()),
            "archive differs from retained checksum index",
        )
        run = manifest["run"]
    else:
        with (archives / "n1.tar.gz").open("rb") as stream:
            root = {}
            require(
                stream_members(stream, {"ledger-snapshot.json"}, lambda _, f: root.update(json.load(f))),
                "missing receipt",
            )
        run = root["run"]
    require(
        re.fullmatch(r"[a-zA-Z0-9_-]+", run) and (attempt == run or attempt.startswith(run + "-")),
        "attempt is outside the archived fleet",
    )
    counts = Counter(trace_events=0, complete_events=0, corroborated_events=0, matched_cohorts=0)
    local_inversions, events, receipts = [], [], {}
    for role in ROLES:
        observations, receipts[role] = read_validator(archives / (role + ".tar.gz"), role, run, window)
        for event in observations:
            counts["trace_events"] += 1
            if not event["complete"]:
                counts["oversized_events"] += 1
                continue
            counts["complete_events"] += 1
            candidates = event["candidates"]
            worst = min(fee for fee, chosen in candidates.values() if chosen)
            best_omitted = max(fee for fee, chosen in candidates.values() if not chosen)
            # The inner consensus selector ranks by raw fee. The producer
            # ranks by density, which can differ for unequal shapes or factors.
            if event.get("source") == "mempool":
                counts["admitted_ranked_handoffs"] += 1
            elif worst < best_omitted:
                local_inversions.append(
                    {
                        "validator": role,
                        "slot": event["slot"],
                        "parent": event["parent"],
                        "mint": event["mint"],
                        "lowest_selected_fee": worst,
                        "highest_omitted_fee": best_omitted,
                    }
                )
            events.append((role, event))
    with tempfile.TemporaryDirectory(prefix="botho-priority-") as tmp:
        work = Path(tmp)
        payments, coverage = open_journal(archives / "controller.tar.gz", attempt, work, window)
        agreed = corroborate_blocks(reader, archives, run, receipts, events, work) if events else {}
        matched = matched_proposals(events, agreed, payments, counts)
        comparisons, witnesses, violations = grade_cohorts(
            matched, agreed, payments, counts, reader, work / "n1.mdb", checkpoint
        )
    verdict = (
        "inverted"
        if violations or local_inversions
        else ("observed" if all(f"{high}>{low}" in witnesses for low, high in PAIRS) else "not_exercised")
    )
    coverage["priority"] = verdict
    if verdict == "observed":
        coverage["priority_reason"] = (
            "All three paid tier comparisons have matched same-proposal and five-validator final-block evidence."
        )
    elif verdict == "inverted":
        coverage["priority_reason"] = (
            "At least one accepted proposal selected a lower fee ahead of a higher eligible fee."
        )
    elif counts["trace_events"]:
        coverage["priority_reason"] = (
            "The traces and matched finalized transfers did not establish all three tier comparisons."
        )
    coverage["coverage_complete"] = all(
        coverage[key] == "observed"
        for key in ("signed_tiers", "priority", "dynamic_activation", "quote_recovery")
    )
    return {
        "fee_coverage": coverage,
        "run": run,
        "attempt": attempt,
        "plan_sha256": window["plan_sha256"],
        "priority": verdict,
        "reconciled_cohort_payments": len(payments),
        "counts": dict(counts),
        "preferred_comparisons": dict(comparisons),
        "witnesses": witnesses,
        "inversions": violations,
        "local_fee_inversions": local_inversions,
        "archive_sha256": sources,
        "retained_archive_index_checked": index.is_file(),
        "reader_sha256": sha(reader),
        "checkpoint_sha256": sha(checkpoint) if checkpoint is not None else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fleet", required=True, type=Path)
    parser.add_argument("--reader", required=True, type=Path, help="built fee_selection_ledger example")
    parser.add_argument(
        "--checkpoint",
        type=Path,
        help="canonical archived data.mdb at or before the earliest profiled parent",
    )
    args = parser.parse_args()
    try:
        result = audit(args.fleet, args.reader, args.checkpoint)
    except (
        Gate,
        ValueError,
        OSError,
        KeyError,
        TypeError,
        sqlite3.Error,
        tarfile.TarError,
        subprocess.CalledProcessError,
    ) as error:
        parser.exit(1, f"Fee selection evidence error: {error}\n")
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(result["priority"] == "inverted")


if __name__ == "__main__":
    raise SystemExit(main())
