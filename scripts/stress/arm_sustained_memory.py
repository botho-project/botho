#!/usr/bin/env python3
"""Arm the five x-series memory collectors at staging, before the operator disconnects."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import shlex
import subprocess
import tarfile
import time

from collect_sustained_memory import (
    IDENTITY_KEYS,
    profile_schedule,
    started_at_for_mint_until,
)
from fleet_nodes import VALIDATORS, validate_profile
from fleet_provision import RPC_PORT

COLLECTOR_FILES = (
    "collect_sustained_memory.py",
    "rpc_sustained_memory.py",
    "sample_sustained_memory.py",
    "sustained_memory.py",
)
ARM_LEAD_S = 300


def read(path):
    return json.loads(path.read_text())


def pinned_collectors(pin, revision):
    files = {
        name: subprocess.check_output(
            ["git", "-C", pin["source"], "show", f"{revision}:scripts/stress/{name}"]
        )
        for name in COLLECTOR_FILES
    }
    # prepare() uses the local schedule functions. They must describe the
    # same phase boundaries as the code that the validators will execute.
    for name in ("sustained_memory.py", "collect_sustained_memory.py"):
        if files[name] != Path(__file__).with_name(name).read_bytes():
            raise ValueError(
                "local memory schedule differs from the pinned harness: " + name
            )
    return files


def prepare(fleet, identities, min_blocks, now):
    profile = validate_profile(read(fleet / "render-profile.json"))
    infra = read(fleet / "infrastructure-plan.json")
    pin = read(fleet / "pin.json")
    run = profile["run_id"]
    if (
        infra["run_id"] != run
        or infra["execution_mode"] != "rehearsal_only"
        or infra["node_end"] != profile["node_end"]
        or "mint_until" not in profile
    ):
        raise ValueError("expected one rehearsal fleet with a bounded memory profile")
    start = started_at_for_mint_until(profile["mint_until"])
    end = profile_schedule("minting", start)["profile_end_unix_s"]
    if not infra["created_at"] <= now < start - ARM_LEAD_S:
        raise ValueError("outside the staging window for this fleet's fixed t0")
    if not end < profile["node_end"] < infra["host_end"]:
        raise ValueError(
            "memory collection must finish before the node and host deadlines"
        )
    harness = pin.get("harness_commit", pin["commit"])
    if not all(
        re.fullmatch("[0-9a-f]{40}", revision) for revision in (pin["commit"], harness)
    ) or not re.fullmatch("[0-9a-f]{64}", pin["node_sha256"]):
        raise ValueError("invalid node or harness pin")
    if type(min_blocks) is not int or min_blocks < 1:
        raise ValueError("expected a positive block floor from the cadence soak")
    files = pinned_collectors(pin, harness)
    hosts = set()
    command = [
        "python3",
        "collect_sustained_memory.py",
        "manifest",
        "--out",
        "manifest.json",
        "--campaign-id",
        run,
        "--chain-id",
        run,
        "--source-revision",
        pin["commit"],
        "--started-at",
        str(start),
        "--producer",
        profile["producer_role"],
        "--min-blocks",
        str(min_blocks),
    ]
    for role in VALIDATORS:
        name = f"{role}-identity.json"
        record = read(identities / name)
        if (
            not all(key in record for key in IDENTITY_KEYS)
            or record["artifact_sha256"] != pin["node_sha256"]
            or Path(record["cgroup_path"]).name != f"botho-{run}.service"
            or not record["host_id"]
            or record["host_id"] in hosts
        ):
            raise ValueError(
                f"{role}: expected a distinct host running the pinned fleet binary"
            )
        hosts.add(record["host_id"])
        files[name] = (json.dumps(record, sort_keys=True) + "\n").encode()
        command.extend(["--node", f"{role}={name}"])

    # Every validator builds the same manifest in the ordinary one-hour window.
    # Recheck wall time after a sleep. An expired start must fail at manifest creation.
    files["collect.sh"] = f"""#!/bin/bash
set -euC
umask 077
role=$1
trap 'printf "%s\\n" "$?" > "$role.exit-status"' EXIT
while (( (wait_s = {start - ARM_LEAD_S} - $(date +%s)) > 0 )); do sleep "$wait_s"; done
{shlex.join(command)} > manifest-receipt.json
python3 collect_sustained_memory.py collect --manifest manifest.json \\
    --node "$role=http://127.0.0.1:{RPC_PORT}/rpc" --expected-network botho-testnet \\
    --out "$role.jsonl" > "$role.summary.json"
""".encode()
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w") as tar:
        for name, content in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(content)
            tar.addfile(info, io.BytesIO(content))
    return {
        "run": run,
        "started_at": start,
        "end": end,
        "host_end": infra["host_end"],
        "artifact_sha256": pin["node_sha256"],
        "harness_commit": harness,
        "bundle_sha256": hashlib.sha256(data.getvalue()).hexdigest(),
    }, data.getvalue()


def install_command(plan, role):
    run = plan["run"]
    unit = f"botho-memqual-{run}"
    root = f"/var/lib/{unit}"
    # ssh receives the tar on stdin. Only a verified, atomically installed bundle
    # can start a unit. A partial fleet install can be retried with identical inputs.
    script = f"""set -euo pipefail
umask 077
test "$(cat /etc/botho-qualification/run-id)" = {run}
test "$(cat /etc/botho-qualification/role)" = {role}
test "$(cat /etc/botho-qualification/absolute-stop)" = {plan["host_end"]}
cd /var/lib
exec 9>.{unit}.lock
flock -x 9
tmp=$(mktemp -d /var/lib/.{unit}.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
cat > "$tmp/bundle.tar"
echo "{plan["bundle_sha256"]}  $tmp/bundle.tar" | sha256sum --check --status
if test -d {root}; then
    cmp "$tmp/bundle.tar" {root}/bundle.tar
else
    tar -xf "$tmp/bundle.tar" -C "$tmp"
    mv -T "$tmp" {root}
fi
cd {root}
/usr/bin/python3 -Es - {role}-identity.json "$(systemctl show --property=MainPID --value botho-{run}.service)" <<'PY'
import json, sys
from sample_sustained_memory import identity
with open(sys.argv[1]) as source:
    expected = json.load(source)
if any(expected[k] != v for k, v in identity(int(sys.argv[2])).items()):
    sys.exit("running validator differs from its frozen identity")
PY
if systemctl is-active --quiet {unit}.service; then exit 0; fi
test ! -e {root}/{role}.exit-status
test ! -e {root}/manifest.json
test "$(date +%s)" -lt {plan["started_at"] - ARM_LEAD_S}
systemd-run --unit={unit} --property=Type=exec --working-directory={root} \\
    --property=Restart=no --property=NoNewPrivileges=yes --property=ProtectSystem=strict \\
    --property=ReadWritePaths={root} --property=ProtectHome=yes --property=PrivateTmp=yes \\
    --property=StandardError=append:{root}/{role}.collector.log \\
    /bin/bash {root}/collect.sh {role}
systemctl is-active --quiet {unit}.service
"""
    return shlex.join(["sudo", "-n", "/bin/bash", "-c", script])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--fleet", required=True, type=Path, help="frozen x-series fleet directory"
    )
    parser.add_argument(
        "--identities", required=True, type=Path, help="five nN-identity.json records"
    )
    parser.add_argument(
        "--min-blocks",
        required=True,
        type=int,
        help="floor from this fleet's passing cadence soak",
    )
    parser.add_argument(
        "--execute",
        action="store_true",
        help="install the detached service on each validator",
    )
    args = parser.parse_args()
    try:
        plan, bundle = prepare(
            args.fleet, args.identities, args.min_blocks, time.time()
        )
        print(json.dumps(plan, indent=2), flush=True)
        if args.execute:
            for role in VALIDATORS:
                subprocess.run(
                    [
                        "ssh",
                        "-o",
                        "BatchMode=yes",
                        "-o",
                        "StrictHostKeyChecking=yes",
                        "-o",
                        "ConnectTimeout=10",
                        "-F",
                        str(args.fleet / "operator-ssh-config"),
                        role,
                        install_command(plan, role),
                    ],
                    input=bundle,
                    check=True,
                    timeout=60,
                )
                print(f"{role} armed", flush=True)
    except (
        OSError,
        KeyError,
        ValueError,
        TypeError,
        subprocess.SubprocessError,
    ) as error:
        parser.exit(2, f"arm: {error}\n")


if __name__ == "__main__":
    main()
