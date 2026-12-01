"""Check the CloudWatch requests without credentials or a provider."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("create-backup-alarms.sh")


class BackupAlarmsTest(unittest.TestCase):
    def setUp(self):
        self.workspace = tempfile.TemporaryDirectory()
        self.addCleanup(self.workspace.cleanup)
        root = Path(self.workspace.name)
        self.calls = root / "calls"
        fake = root / "aws"
        fake.write_text(
            "#!/usr/bin/env python3\nimport json, os, sys\n"
            "with open(os.environ['CALLS'], 'a') as f:\n"
            "    print(json.dumps(sys.argv[1:]), file=f)\n"
        )
        fake.chmod(0o755)
        self.env = {**os.environ, "CALLS": str(self.calls), "PATH": str(root) + os.pathsep + os.environ["PATH"]}
        self.env.pop("BOTHO_BACKUP_MIN_BYTES", None)

    def install(self, seed, floor=None):
        topic = "arn:aws:sns:us-west-2:123456789012:ops"
        env = self.env.copy()
        if floor is not None:
            env["BOTHO_BACKUP_MIN_BYTES"] = floor
        self.calls.write_text("")
        result = subprocess.run([SCRIPT, seed, topic, "us-west-2"], env=env, capture_output=True, text=True)
        calls = []
        for line in self.calls.read_text().splitlines():
            command = json.loads(line)
            self.assertEqual(command[:2], ["cloudwatch", "put-metric-alarm"])
            args = dict(zip(command[2::2], command[3::2], strict=True))
            self.assertEqual((args["--alarm-actions"], args["--ok-actions"]), (topic, topic))
            self.assertEqual(args["--region"], "us-west-2")
            calls.append(args)
        return result, calls

    def test_scoped_alarms_and_sparse_success_metric(self):
        names = set()
        for seed in ("seed.example", "i-0123456789abcdef0"):
            result, calls = self.install(seed)
            self.assertEqual(result.returncode, 0, result.stderr)
            by_name = {row["--alarm-name"]: row for row in calls}
            prefix = f"botho-backup-{seed}-"
            self.assertEqual(set(by_name), {prefix + s for s in ("failed", "slow", "missing", "size-anomaly")})
            self.assertTrue(names.isdisjoint(by_name))
            names.update(by_name)
            dim = [{"Name": "InstanceId", "Value": seed}]
            for suffix in ("slow", "failed", "size-anomaly"):
                self.assertEqual(json.loads(by_name[prefix + suffix]["--dimensions"]), dim)
            failed = by_name[prefix + "failed"]
            self.assertEqual((failed["--metric-name"], failed["--period"], failed["--treat-missing-data"]),
                             ("BackupSuccess", "60", "ignore"))
            missing = by_name[prefix + "missing"]
            source, expression = json.loads(missing["--metrics"])
            self.assertEqual(source["MetricStat"], {"Metric": {"Namespace": "Botho/SeedNode", "MetricName": "BackupSuccess",
                                                               "Dimensions": dim}, "Period": 3600, "Stat": "Maximum"})
            self.assertEqual(expression["Expression"], "FILL(" + source["Id"] + ", 0)")
            self.assertFalse(source["ReturnData"])
            self.assertTrue(expression["ReturnData"])
            self.assertEqual((missing["--threshold"], missing["--evaluation-periods"], missing["--datapoints-to-alarm"]),
                             ("1", "26", "26"))
            self.assertEqual(by_name[prefix + "size-anomaly"]["--threshold"], "1048576")

    def test_long_hostnames_stay_distinct_and_idempotent(self):
        base = ".".join(["a" * 60] * 4)
        names = []
        for host in (base + "a", base + "b", base + "a"):
            result, calls = self.install(host, "4096")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(calls[-1]["--threshold"], "4096")
            self.assertEqual(json.loads(calls[-1]["--dimensions"])[0]["Value"], host)
            names.append({c["--alarm-name"] for c in calls})
            self.assertTrue(all(len(name) <= 255 for name in names[-1]))
        self.assertEqual(names[0], names[2])
        self.assertTrue(names[0].isdisjoint(names[1]))

    def test_invalid_size_floor_stops_before_creating_alarms(self):
        for floor in ("0", "-1", "1MiB"):
            result, calls = self.install("seed.example", floor)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(calls)


if __name__ == "__main__":
    unittest.main()
