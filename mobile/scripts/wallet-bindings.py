#!/usr/bin/env python3
"""Generate both mobile platforms' UniFFI bindings or check the committed copies."""

import argparse
import json
import platform
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--check", action="store_true", help="report stale bindings without writing")
args = parser.parse_args()

root = Path(__file__).resolve().parents[2]
module = root / "mobile/app/modules/botho-wallet"
libraries = {"Darwin": "libbotho_mobile.dylib", "Linux": "libbotho_mobile.so"}
library = libraries.get(platform.system())
if library is None:
    parser.error("Run on macOS or Linux to generate wallet bindings")

metadata = subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--no-deps"], cwd=root
)
debug = Path(json.loads(metadata)["target_directory"]) / "debug"
subprocess.run(
    ["cargo", "build", "--locked", "-p", "botho-mobile", "--lib", "--bin", "uniffi-bindgen"],
    cwd=root, check=True,
)

stale = []
with tempfile.TemporaryDirectory() as directory:
    generated = Path(directory)
    subprocess.run(
        [debug / "uniffi-bindgen", "generate", "--library", debug / library,
         "--language", "swift", "--language", "kotlin", "--no-format", "--out-dir", generated],
        cwd=root, check=True,
    )
    kotlin = Path("uniffi/botho_mobile/botho_mobile.kt")
    files = {kotlin: module / "android/src/main/java" / kotlin}
    for name in ("botho_mobile.swift", "botho_mobileFFI.h", "botho_mobileFFI.modulemap"):
        files[Path(name)] = module / "ios/Generated" / name
    for source, dest in files.items():
        lines = (generated / source).read_text().splitlines()
        text = "\n".join(line.rstrip() for line in lines).rstrip() + "\n"
        if dest.is_file() and dest.read_text() == text:
            continue
        if args.check:
            stale.append(str(dest.relative_to(root)))
        else:
            dest.write_text(text)
if stale:
    raise SystemExit("Regenerate the wallet bindings with mobile/scripts/wallet-bindings.py\n"
                     + "\n".join(stale))
