"""Publish fixed verification measurements and check repeat runs against the signed payments."""

import argparse
import json
from pathlib import Path
from statistics import median

from award_table import span

DATA = Path(__file__).resolve().parents[3] / "docs/research/generated"
MEASUREMENTS = DATA / "ct-verification-measurements.json"
LEDGERS = DATA / "ct-verification-ledgers.json"


def untimed(row):
    return {k: v for k, v in row.items() if k != "nanos"}


def build(darwin, linux):
    assert len(darwin) == len(linux) == 15
    rows = []
    for a, b in zip(darwin, linux, strict=True):
        assert untimed(a) == untimed(b) and len(a["nanos"]) == len(b["nanos"]) == 25
        assert min(a["nanos"] + b["nanos"]) > 0
        rows.append(
            dict(**untimed(a), nanos={"darwin": a["nanos"], "linux": b["nanos"]})
        )
    return dict(
        platforms={
            "darwin": "macOS 27.2.1 arm64",
            "linux": "Ubuntu 22.04 arm64 in Docker on the same host",
        },
        host="Apple M3 Ultra",
        compiler="rustc 1.98.0-nightly (cb46fbb8c 2026-06-08)",
        rounds=25,
        payments=rows,
    )


def build_ledgers(darwin, linux):
    known = {
        row["tx"]: row for row in json.loads(MEASUREMENTS.read_bytes())["payments"]
    }
    arms = []
    shared = set()
    fields = ("apply_ns", "batch_ns", "funding_ns", "anchor_ns")
    for a, b in zip(darwin, linux, strict=True):
        head = {k: v for k, v in a.items() if k != "blocks"}
        assert head == {k: v for k, v in b.items() if k != "blocks"}
        payments = []
        for x, y in zip(a["blocks"], b["blocks"], strict=True):
            info = {k: v for k, v in x.items() if k not in fields}
            assert info == {k: v for k, v in y.items() if k not in fields}
            if x["tx"]:
                if x["tx"] in known:
                    shared.add(x["tx"])
                    observed = known[x["tx"]]
                    assert (x["inputs"], x["outputs"]) == (
                        observed["inputs"],
                        observed["outputs"],
                    )
                assert min(x["apply_ns"], y["apply_ns"]) > 0
                for k in fields[1:]:
                    assert len(x[k]) == len(y[k]) == 11 and min(x[k] + y[k]) > 0
                payments.append(
                    dict(**info, **{k: {"darwin": x[k], "linux": y[k]} for k in fields})
                )
        assert len(a["blocks"]) == a["end_height"] - a["start_height"]
        arms.append(dict(**head, block_count=len(a["blocks"]), payments=payments))
    assert (
        sum(a["block_count"] for a in arms) == 329
        and sum(len(a["payments"]) for a in arms) == 7
    )
    assert len(shared) == 5
    return dict(arms=arms, rounds=11, epoch_blocks=17280)


def ledger_table(data):
    lines = [
        "| Origin at spend | Inputs / outputs | Payments | Linux funding context (ms) | Linux epoch anchor alone (ms) | Linux full batch validation (ms) | macOS full batch validation (ms) |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    rows = [r for a in data["arms"] for r in a["payments"]]
    for closed in (False, True):
        for inputs in (1, 2):
            group = [
                r
                for r in rows
                if r["inputs"] == inputs
                and (r["epoch"] < (r["height"] - 1) // data["epoch_blocks"]) == closed
            ]
            assert all(r["outputs"] == 2 for r in group)
            timings = [
                span([median(r[field][system]) / 1e6 for r in group], 1)
                for field, system in (
                    ("funding_ns", "linux"),
                    ("anchor_ns", "linux"),
                    ("batch_ns", "linux"),
                    ("batch_ns", "darwin"),
                )
            ]
            lines.append(
                f"| {'Closed' if closed else 'Open'} | {inputs} / 2 | {len(group)} | "
                + " | ".join(timings)
                + " |"
            )
    return "\n".join(lines)


def measurement_table(data):
    lines = [
        "| Inputs | Outputs | Certified payments | Wire bytes | Proof multiplication gates | macOS verification (ms) | Linux verification (ms) |",
        "| ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    rows = data["payments"]
    for inputs, outputs in sorted({(r["inputs"], r["outputs"]) for r in rows}):
        group = [r for r in rows if (r["inputs"], r["outputs"]) == (inputs, outputs)]
        columns = [span([r[k] for r in group]) for k in ("wire_bytes", "multipliers")]
        columns += [
            span([median(r["nanos"][system]) / 1e6 for r in group], 1)
            for system in ("darwin", "linux")
        ]
        lines.append(
            f"| {inputs} | {outputs} | {len(group)} | " + " | ".join(columns) + " |"
        )
    return "\n".join(lines)


def incidence_table(data):
    labels = {
        "count": "Reference count",
        "bytes_low": "Wire bytes, low",
        "bytes_high": "Wire bytes, high",
        "gates_low": "Proof gates, low",
        "gates_high": "Proof gates, high",
        "linux_low": "Linux proof time, low",
        "linux_high": "Linux proof time, high",
        "uniform_linux_high": "Linux full, high, common single-input price",
        "ledger_linux_low": "Linux full validation, low",
        "ledger_linux_high": "Linux full validation, high",
    }
    lines = [
        "| Size charge basis | Older receipt with change (BTH) | Two-input floor (BTH) | Covered, 100 BTH / 200 BTH | Smaller / larger gross fees per opening BTH | Fee and tag guess correct, all / equal group weights | Two-input payments per 100 buyer-days |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for row in data["scenarios"]:
        if (row["unit_pico"], row["invoices"], row["rule"]) != (
            25_000_000_000,
            "lower",
            "wealth_factors",
        ) or row["schedule"] not in labels:
            continue
        year = row["years"][-1]
        w = row["work_per_100_buyer_days"][-1]
        coverage = " / ".join(f"{100 * float(v):.2f}%" for v in year["coverage"])
        floors = row["floors_pico"]
        older = (
            floors["older_change"]
            if floors["older_change"] is not None
            else floors["single_change"]
        )
        lines.append(
            f"| {labels[row['schedule']]} | {older / 1e12:.5f} | {floors['two_inputs'] / 1e12:.5f} | {coverage} | "
            f"{float(year['burden_ratio']):.3f} | {100 * float(row['holdout']['fee_tags']):.2f}% / {100 * float(row['fee_tag_recall']['balanced']):.2f}% | {float(w['payments_by_shape'][2]):.2f} |"
        )
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--build", nargs=2, type=Path, metavar=("DARWIN", "LINUX"))
    mode.add_argument("--check-samples", type=Path)
    mode.add_argument(
        "--build-ledgers", nargs=2, type=Path, metavar=("DARWIN", "LINUX")
    )
    args = parser.parse_args()
    if args.build:
        result = build(*(json.loads(path.read_bytes()) for path in args.build))
        MEASUREMENTS.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    elif args.build_ledgers:
        result = build_ledgers(
            *(json.loads(path.read_bytes()) for path in args.build_ledgers)
        )
        LEDGERS.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    else:
        stored = json.loads(MEASUREMENTS.read_bytes())["payments"]
        fresh = json.loads(args.check_samples.read_bytes())
        if [untimed(r) for r in fresh] != [untimed(r) for r in stored] or not all(
            r["nanos"] and min(r["nanos"]) > 0 for r in fresh
        ):
            raise SystemExit("Certified transaction verification results differ")


if __name__ == "__main__":
    main()
