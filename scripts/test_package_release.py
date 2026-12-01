"""Checks for the published archive and binary checksum formats."""
import hashlib
from pathlib import Path
import tarfile
import tempfile
import unittest
import zipfile

from package_release import BINARIES, TARGETS, package


class PackageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.output = self.root / "prepared"
        for platform, target in TARGETS.items():
            build = self.root / ("binaries-" + platform)
            build.mkdir()
            (build / "build-info.txt").write_text(f"Git Commit: abc\nTarget: {target}\n")
            manifest = []
            for binary in BINARIES:
                name = binary + (".exe" if platform.startswith("windows") else "")
                data = f"{platform}/{name}".encode()
                (build / name).write_bytes(data)
                marker = " *" if name.endswith(".exe") else "  "
                manifest.append(hashlib.sha256(data).hexdigest() + marker + name + "\n")
            (build / "checksums.txt").write_text("".join(manifest))
        self.linux = self.root / "binaries-linux-x86_64"

    def test_archives_hold_the_three_checked_binaries(self):
        package(self.root, self.output, "v1", "abc")
        assets = self.output / "assets"
        rows = (assets / "archive-checksums.txt").read_text().splitlines()
        self.assertEqual(len(rows), len(TARGETS))
        for row in rows:
            digest, filename = row.split()
            path = assets / filename
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), digest)
            if filename.endswith(".zip"):
                with zipfile.ZipFile(path) as archive:
                    self.assertEqual(sorted(archive.namelist()), sorted(b + ".exe" for b in BINARIES))
                    for name in archive.namelist():
                        self.assertEqual(archive.read(name), (self.root / "binaries-windows-x86_64" / name).read_bytes())
            else:
                platform = filename.removeprefix("botho-v1-").removesuffix(".tar.gz")
                with tarfile.open(path) as archive:
                    self.assertEqual(sorted(archive.getnames()), sorted("./" + b for b in BINARIES))
                    for member in archive.getmembers():
                        self.assertEqual(member.mode, 0o755)
                        self.assertEqual(archive.extractfile(member).read(),
                                         (self.root / ("binaries-" + platform) / member.name).read_bytes())
        combined = (self.output / "all-checksums.txt").read_text().splitlines()
        self.assertEqual(len(combined), 15)
        for row in combined:
            digest, name = row.split()
            self.assertEqual(hashlib.sha256((self.root / name).read_bytes()).hexdigest(), digest)

    def test_incomplete_or_duplicate_manifest_is_rejected_without_output(self):
        manifest = self.linux / "checksums.txt"
        rows = manifest.read_text().splitlines(keepends=True)
        for bad in ("", "".join(rows[1:]), "".join(rows + rows[:1])):
            with self.subTest(bad=bad):
                manifest.write_text(bad)
                with self.assertRaises(ValueError):
                    package(self.root, self.output, "v1", "abc")
                self.assertFalse(self.output.exists())

    def test_changed_binary_and_wrong_provenance_are_rejected(self):
        for name, replacement in [("botho", b"changed"), ("build-info.txt", b"Git Commit: other\n"),
                                  ("build-info.txt", b"Git Commit: abc\nTarget: wrong\n")]:
            with self.subTest(name=name, replacement=replacement):
                path = self.linux / name
                original = path.read_bytes()
                path.write_bytes(replacement)
                with self.assertRaises(ValueError):
                    package(self.root, self.output, "v1", "abc")
                self.assertFalse(self.output.exists())
                path.write_bytes(original)
