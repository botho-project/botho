#!/usr/bin/env python3
"""Verify the five CI builds and package their binaries for a Botho release."""
import argparse
import gzip
import hashlib
import io
from pathlib import Path
import re
import tarfile
import tempfile
import zipfile


TARGETS = {
    "linux-aarch64": "aarch64-unknown-linux-gnu",
    "linux-x86_64": "x86_64-unknown-linux-gnu",
    "macos-aarch64": "aarch64-apple-darwin",
    "macos-x86_64": "x86_64-apple-darwin",
    "windows-x86_64": "x86_64-pc-windows-msvc",
}
BINARIES = ("botho", "botho-exchange-scanner", "botho-wallet")


def verified_files(build, names, checksums):
    files = {}
    for line in checksums.decode().splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *]([^/\\\s]+)", line)
        if not match or match[2] not in names or match[2] in files:
            raise ValueError(f"{build.name}: invalid checksum entry {line!r}")
        digest, name = match.groups()
        data = (build / name).read_bytes()
        if not data or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"{build.name}: checksum failed for {name}")
        files[name] = data
    if set(files) != set(names):
        raise ValueError(f"{build.name}: missing checksum for {sorted(set(names) - files.keys())}")
    return files


def write_archive(path, files):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w") as archive:
            for name, data in sorted(files.items()):
                entry = zipfile.ZipInfo(name)  # Fixed 1980 timestamp.
                entry.create_system = 3
                entry.external_attr = 0o100755 << 16
                archive.writestr(entry, data, compress_type=zipfile.ZIP_DEFLATED)
    else:
        with path.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w|") as archive:
                for name, data in sorted(files.items()):
                    entry = tarfile.TarInfo("./" + name)
                    entry.mode = 0o755
                    entry.size = len(data)
                    archive.addfile(entry, io.BytesIO(data))


def package(artifacts, output, version, commit):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._+-]*", version):
        raise ValueError("invalid release filename")
    if output.exists():
        raise FileExistsError(output)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        prepared = Path(tmp) / "prepared"
        assets = prepared / "assets"
        assets.mkdir(parents=True)
        archives, combined, legacy = [], [], []
        for platform, target in TARGETS.items():
            build = artifacts / ("binaries-" + platform)
            metadata = (build / "build-info.txt").read_bytes()
            lines = metadata.decode().splitlines()
            if f"Git Commit: {commit}" not in lines or f"Target: {target}" not in lines:
                raise ValueError(f"{platform}: build metadata differs from expected commit or target")
            windows = platform.startswith("windows-")
            names = [name + (".exe" if windows else "") for name in BINARIES]
            checksums = (build / "checksums.txt").read_bytes()
            files = verified_files(build, names, checksums)
            suffix = ".zip" if windows else ".tar.gz"
            archive = assets / f"botho-{version}-{platform}{suffix}"
            write_archive(archive, files)
            archives.append(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
            for name in names:
                combined.append(f"{hashlib.sha256(files[name]).hexdigest()}  {build.name}/{name}\n")
            (assets / f"checksums-{platform}.txt").write_bytes(checksums)
            (assets / f"build-info-{platform}.txt").write_bytes(metadata)
            legacy.append(checksums if checksums.endswith(b"\n") else checksums + b"\n")
        (assets / "archive-checksums.txt").write_text("".join(archives))
        (assets / "SHA256SUMS.txt").write_bytes(b"".join(legacy))
        (prepared / "all-checksums.txt").write_text("".join(combined))
        prepared.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifacts", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("version")
    parser.add_argument("commit")
    args = parser.parse_args()
    package(args.artifacts, args.output, args.version, args.commit)
