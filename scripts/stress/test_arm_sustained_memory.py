import hashlib
import io
import json
from pathlib import Path
import shlex
import subprocess
import tarfile
import tempfile
import time
import unittest
from unittest.mock import patch

import arm_sustained_memory as arm
from collect_sustained_memory import profile_schedule


class ArmTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        files = {
            name: Path(arm.__file__).with_name(name).read_bytes()
            for name in arm.COLLECTOR_FILES
        }
        loader = patch.object(
            arm, "pinned_collectors", side_effect=lambda *_: dict(files)
        )
        self.load_collectors = loader.start()
        self.addCleanup(loader.stop)
        self.run = "q20261118-x2-memqual"
        self.t0 = int(time.time()) + 120
        schedule = profile_schedule("minting", self.t0)
        self.profile = {
            "run_id": self.run,
            "producer_role": "n3",
            "node_end": schedule["profile_end_unix_s"] + 60,
            "mint_until": schedule["mint_until_unix_s"],
            "rpc_requests_per_minute": 600,
        }
        self.write("render-profile.json", self.profile)
        self.infra = {
            "run_id": self.run,
            "execution_mode": "rehearsal_only",
            "node_end": self.profile["node_end"],
            "host_end": self.profile["node_end"] + 1800,
            "created_at": self.t0 - 9400,
        }
        self.write("infrastructure-plan.json", self.infra)
        self.write("pin.json", {"commit": "f" * 40, "node_sha256": "a" * 64})
        for role in arm.VALIDATORS:
            self.write(
                f"{role}-identity.json",
                {
                    "host_id": role,
                    "pid": 2147483647,
                    "process_start_id": "boot:101",
                    "cgroup_path": f"/sys/fs/cgroup/system.slice/botho-{self.run}.service",
                    "artifact_sha256": "a" * 64,
                },
            )

    def write(self, name, obj):
        (self.root / name).write_text(json.dumps(obj))

    def prepare(self):
        return arm.prepare(self.root, self.root, 1, self.t0 - 7200)

    def test_early_staging_fixes_deadline_and_is_repeatable(self):
        plan, data = self.prepare()
        self.assertEqual(plan["harness_commit"], "f" * 40)
        self.assertEqual(self.load_collectors.call_args.args[1], "f" * 40)
        self.assertEqual(plan["started_at"], self.t0)
        self.assertEqual(plan["bundle_sha256"], hashlib.sha256(data).hexdigest())
        self.assertEqual(self.prepare(), (plan, data))
        # The archive contains only the collector, the five frozen identities and the job.
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            self.assertEqual(
                set(tar.getnames()),
                set(arm.COLLECTOR_FILES)
                | {"collect.sh"}
                | {f"{role}-identity.json" for role in arm.VALIDATORS},
            )
        argv = shlex.split(arm.install_command(plan, "n1"))
        self.assertEqual(argv[:4], ["sudo", "-n", "/bin/bash", "-c"])
        subprocess.run(["bash", "-n"], input=argv[4], text=True, check=True)

    def test_worker_builds_shared_manifest_and_records_identity_failure(self):
        _, data = self.prepare()
        work = self.root / "node"
        work.mkdir()
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            for entry in tar:
                (work / entry.name).write_bytes(tar.extractfile(entry).read())
        # This job is already inside the arm window. All five records are
        # available after disconnect; the nonexistent local PID must fail before sampling.
        result = subprocess.run(
            ["bash", "collect.sh", "n2"], cwd=work, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("preflight identity mismatch", result.stderr)
        self.assertEqual((work / "n2.exit-status").read_text().strip(), "2")
        manifest = json.loads((work / "manifest.json").read_text())
        self.assertEqual(manifest["started_at_unix_s"], self.t0)
        self.assertEqual(
            [n["node_id"] for n in manifest["nodes"]], list(arm.VALIDATORS)
        )
        self.assertEqual(
            [n["node_id"] for n in manifest["nodes"] if n["producer"]], ["n3"]
        )
        self.assertFalse((work / "n2.jsonl").exists())

    def test_cross_run_identity_and_wrong_artifact_refused(self):
        record = arm.read(self.root / "n5-identity.json")
        for bad in (
            {"cgroup_path": "/wrong.service"},
            {"artifact_sha256": "b" * 64},
            {"host_id": "n1"},
        ):
            with self.subTest(bad=bad):
                self.write("n5-identity.json", {**record, **bad})
                with self.assertRaisesRegex(ValueError, "n5"):
                    self.prepare()

    def test_late_staging_or_short_profile_refused(self):
        with self.assertRaisesRegex(ValueError, "staging window"):
            arm.prepare(self.root, self.root, 1, self.t0 - arm.ARM_LEAD_S)
        self.profile["node_end"] -= 61
        self.infra["node_end"] = self.profile["node_end"]
        self.write("render-profile.json", self.profile)
        self.write("infrastructure-plan.json", self.infra)
        with self.assertRaisesRegex(ValueError, "deadlines"):
            self.prepare()

    def test_preview_never_contacts_fleet(self):
        args = [
            "arm",
            "--fleet",
            str(self.root),
            "--identities",
            str(self.root),
            "--min-blocks",
            "1",
        ]
        with (
            patch("sys.argv", args),
            patch.object(arm.time, "time", return_value=self.t0 - 7200),
            patch("sys.stdout", new_callable=io.StringIO) as output,
            patch.object(arm.subprocess, "run") as ssh,
        ):
            arm.main()
            self.assertEqual(json.loads(output.getvalue())["run"], self.run)
            ssh.assert_not_called()


if __name__ == "__main__":
    unittest.main()
