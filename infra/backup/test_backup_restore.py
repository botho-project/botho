"""Exercise version selection and publication with the Linux backup script."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("backup-ledger.sh")


@unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("zstd"), "Linux seed tools required")
class RestoreTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.target = self.root / "staged ledger.mdb"
        self.data = b"ledger fixture"
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w") as bundle:
            member = tarfile.TarInfo("ledger/data.mdb")
            member.size = len(self.data)
            bundle.addfile(member, io.BytesIO(self.data))
        obj = self.root / "object.zst"
        obj.write_bytes(subprocess.check_output(["zstd", "-qc"], input=archive.getvalue()))
        aws = self.root / "aws"
        aws.write_text("""#!/usr/bin/env python3
import os, pathlib, shutil, sys
assert sys.argv[1:3] == ["s3api", "get-object"]
assert "--key=backups/older archive" in sys.argv and "--version-id=selected" in sys.argv
assert sys.argv[sys.argv.index("--query") + 1] == "[Metadata.sha256,VersionId]"
shutil.copyfile(os.environ["OBJECT"], sys.argv[-1])
print(os.environ["OBJECT_SHA"] + "\\t" + os.environ["OBJECT_VERSION"])
""")
        botho = self.root / "botho"
        botho.write_text("""#!/bin/sh
test "$1 $2 $3 $4" = "--mainnet ledger verify --source" && test -s "$5/data.mdb"
""")
        for exe in (aws, botho):
            exe.chmod(0o755)
        self.env = dict(os.environ, PATH=str(self.root) + ":" + os.environ["PATH"], OBJECT=str(obj),
                        OBJECT_SHA=hashlib.sha256(obj.read_bytes()).hexdigest(), OBJECT_VERSION="selected",
                        BOTHO_BACKUP_BUCKET="test-bucket", BOTHO_NETWORK="mainnet", BOTHO_BIN=str(botho))

    def restore(self, **overrides):
        return subprocess.run(["bash", SCRIPT, "--key", "backups/older archive", "--version-id", "selected",
                               "--restore-to", self.target], env={**self.env, **overrides}, capture_output=True)

    def test_concurrent_restores_publish_one_complete_file(self):
        with ThreadPoolExecutor(max_workers=2) as executor:
            results = list(executor.map(lambda _: self.restore(), range(2)))
        self.assertEqual(sorted(r.returncode == 0 for r in results), [False, True])
        successful = next(r for r in results if r.returncode == 0)
        self.assertIn(("S3 object version selected for s3://test-bucket/backups/older archive sha256="
                       + self.env["OBJECT_SHA"]).encode(), successful.stdout)
        self.assertEqual(self.target.read_bytes(), self.data)
        self.assertFalse(list(self.root.glob("botho-backup.*")))

    def test_failed_checks_leave_destination_available_for_retry(self):
        for override in ({"OBJECT_SHA": "0" * 64}, {"OBJECT_VERSION": "other"}, {"BOTHO_BIN": "/bin/false"}):
            with self.subTest(override=override):
                self.assertNotEqual(self.restore(**override).returncode, 0)
                self.assertFalse(self.target.exists())
        self.assertEqual(self.restore(OBJECT_SHA="None").returncode, 0)
        self.assertEqual(self.target.read_bytes(), self.data)

    def test_selection_errors_and_dry_run_make_no_provider_request(self):
        for args in (["--key", "dest"], ["--verify-only", "--version-id", "unbound"],
                     ["--restore-to", "--dry-run"]):
            with self.subTest(args=args):
                result = subprocess.run(["bash", SCRIPT, *args], env=self.env, capture_output=True)
                self.assertEqual(result.returncode, 2, result.stderr)
        result = subprocess.run(["bash", SCRIPT, "--restore-to", self.target, "--key=--archive",
                                 "--version-id=--opaque", "--dry-run"], env=self.env, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(b"s3://test-bucket/--archive (version --opaque)", result.stdout)
        self.assertFalse(self.target.exists())

    def test_existing_symlink_is_preserved(self):
        missing = self.root / "absent"
        self.target.symlink_to(missing)
        self.assertNotEqual(self.restore().returncode, 0)
        self.assertEqual(self.target.readlink(), missing)
        self.assertFalse(missing.exists())
