"""Run the repeated-purchase wallet study at three size fees in an isolated source tree."""
import argparse
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path


WALLET_TRANSFER = Path("scripts/research/ct-demurrage/src/proof_experiment/combined/ownership/wallet_transfer.rs")
TEST = "commands::ct1_send::discovery::fee_study::circulation::repeated_wallet_purchases"
UNITS = (250_000_000_000, 125_000_000_000, 25_000_000_000)


def run(output, release, market=False):
    test = "commands::ct1_send::discovery::fee_study::market::funded_household_market" if market else TEST
    csv_env = "BOTHO_CT_MARKET_CSV" if market else "BOTHO_CT_REPEAT_CSV"
    rows_per_unit = 73_728 if market else 30_720
    repo = Path(__file__).resolve().parents[3]
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version=1"], cwd=repo)
    target = json.loads(metadata)["target_directory"]
    with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as archive:
        src = Path(tmp) / "source"
        src.mkdir()
        subprocess.run(["git", "archive", "HEAD"], cwd=repo, stdout=archive, check=True)
        archive.seek(0)
        subprocess.run(["tar", "-xf", "-", "-C", src], stdin=archive, check=True)
        pricing = src / WALLET_TRANSFER
        template = pricing.read_text()
        literal = "const UNIT: u64 = 250_000_000_000;"
        assert template.count(literal) == 1
        combined = Path(tmp) / "all.csv"
        raw = Path(tmp) / "unit.csv"
        env = {**os.environ, "CARGO_TARGET_DIR": target, csv_env: str(raw)}
        cmd = ["cargo", "test", "--locked", *(["--release"] if release else []),
               "-p", "botho-wallet", "--features", "ct1-wallet", "--lib", test, "--", "--exact", "--ignored"]
        with combined.open("wb") as dest:
            for unit in UNITS:
                pricing.write_text(template.replace(literal, f"const UNIT: u64 = {unit:_};"))
                subprocess.run(cmd, cwd=src, env=env, check=True)
                with raw.open("rb") as stream:
                    header = stream.readline()
                    if unit == UNITS[0]:
                        dest.write(header)
                    count = 0
                    prefix = f"{unit},".encode()
                    for row in stream:
                        assert row.startswith(prefix), "wallet did not quote with the requested size fee"
                        dest.write(row)
                        count += 1
                    assert count == rows_per_unit
                raw.unlink()
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as stage:
            try:
                with combined.open("rb") as source:
                    shutil.copyfileobj(source, stage)
                stage.close()
                os.replace(stage.name, output)
            finally:
                Path(stage.name).unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--market", action="store_true", help="Run the finite funded household market")
    args = parser.parse_args()
    run(args.output, args.release, args.market)
