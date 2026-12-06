"""Compare certified validator replays and price the matched diaries at different cache miss rates."""

import argparse
import gzip
import json
from fractions import Fraction
from pathlib import Path
from statistics import median

from checkout_sizes import BTH, DATA
from ring_checkout import diary_samples, evaluate, portfolio_cells
from ring_composition import counts, joint
from ring_same_invoices import same_invoices
from verification_incidence import (
    CENTRAL,
    award_bounds,
    fee_tag_recall,
    ledger_schedules,
    parity_at_equal_adoption,
)
from verification_report import LEDGERS

MEASUREMENTS = DATA / "ct-closed-issuance-measurements.json"
RESULT = DATA / "ct-closed-issuance-incidence.json"
SYSTEMS = ("darwin", "linux")
VERSIONS = ("baseline", "candidate")
STAGES = ("admit_ns", "proposal_ns", "validate_ns", "apply_ns")


def collect(raw):
    archive = json.loads(LEDGERS.read_bytes())
    arms = []
    payments = {}
    for arm in archive["arms"]:
        arms.append({k: v for k, v in arm.items() if k != "payments"})
        for row in arm["payments"]:
            payments[row["tx"]] = {
                k: row[k]
                for k in ("tx", "block", "epoch", "height", "inputs", "outputs")
            }
    fixture = json.loads(
        gzip.decompress((DATA / "ct-verification-payments.json.gz").read_bytes())
    )
    signed_context = {f["tx"]: f["context"] for f in fixture}
    blocks = None
    for platform in SYSTEMS:
        for version in VERSIONS:
            for mode in (
                "lifecycle-1",
                "lifecycle-2",
                "lifecycle-3",
                "reopen",
                "batch",
                "terms",
            ):
                series = json.loads(
                    (raw / f"{platform}-{version}-{mode}.json").read_bytes()
                )
                chain = []
                seen = set()
                for expected, actual in zip(arms, series, strict=True):
                    assert all(
                        expected[k] == actual[k] for k in expected if k != "block_count"
                    )
                    assert expected["block_count"] == len(actual["blocks"])
                    for row in actual["blocks"]:
                        chain.append((row["height"], row["block"], row["tx"]))
                        if not row["tx"]:
                            continue
                        entry = payments[row["tx"]]
                        assert (entry["height"], entry["block"]) == (
                            row["height"],
                            row["block"],
                        )
                        assert row["tx"] not in seen
                        seen.add(row["tx"])
                        samples = entry.setdefault(platform, {}).setdefault(version, {})
                        if mode == "terms":
                            assert (
                                row["epoch"] == entry["epoch"] and row["fee_pico"] > 0
                            )
                            terms = {
                                k: row[k]
                                for k in (
                                    "parent",
                                    "gross_issuance",
                                    "funding_digest",
                                    "fee_pico",
                                )
                            }
                            assert entry.setdefault("terms", terms) == terms
                            if row["tx"] in signed_context:
                                original = signed_context[row["tx"]]
                                assert (
                                    row["parent"],
                                    row["epoch"],
                                    row["gross_issuance"],
                                ) == (
                                    original["parent"],
                                    original["originEpoch"],
                                    original["grossIssuance"],
                                )
                        elif mode == "batch":
                            for k in ("cold_ns", "warm_ns"):
                                assert len(row[k]) == 11 and min(row[k]) > 0
                                samples[k] = row[k]
                        else:
                            stages = [row[k] for k in STAGES]
                            assert min(stages) > 0
                            if mode == "reopen":
                                samples["reopened"] = stages
                            else:
                                samples.setdefault("continuous", []).append(stages)
                assert seen == payments.keys()
                if blocks is None:
                    blocks = chain
                assert chain == blocks
    assert len(signed_context.keys() & payments.keys()) == 5
    return dict(
        arms=arms,
        epoch_blocks=archive["epoch_blocks"],
        stages=STAGES,
        payments=list(payments.values()),
    )


def priced_batches(data, miss_percent):
    rows = []
    for row in data["payments"]:
        times = {}
        for platform in SYSTEMS:
            sample = row[platform]["candidate"]
            cold, warm = (median(sample[k]) for k in ("cold_ns", "warm_ns"))
            # Current epochs always take the normal path. Hold their timing fixed
            # across the assumed hit rates. Both cold and warm samples have a resident OS cache.
            if row["epoch"] < (row["height"] - 1) // data["epoch_blocks"]:
                cost = round(
                    Fraction(cold * miss_percent + warm * (100 - miss_percent), 100)
                )
            else:
                cost = warm
            times[platform] = [cost]
        rows.append(
            dict(
                height=row["height"],
                epoch=row["epoch"],
                inputs=row["inputs"],
                batch_ns=times,
            )
        )
    return dict(epoch_blocks=data["epoch_blocks"], arms=[dict(payments=rows)])


def study(data, folder):
    samples = diary_samples(folder)
    masses = joint(counts(), 180, 50)
    awards = award_bounds()
    results = []
    for donor, source in enumerate(("lower", "higher")):
        matched = same_invoices(samples, donor)
        for miss in (0, 25, 50, 75, 100):
            for unit in (CENTRAL, CENTRAL // 10):
                for name, floors in ledger_schedules(priced_batches(data, miss), unit):
                    if not name.startswith("ledger_"):
                        continue
                    for rule in ("wealth_factors", "wealth_curve"):
                        metrics, panel = evaluate(
                            portfolio_cells(matched, unit, rule, floors=floors), masses
                        )
                        results.append(
                            dict(
                                invoices=source,
                                miss_percent=miss,
                                unit_pico=unit,
                                schedule=name,
                                rule=rule,
                                floors_pico=floors._asdict(),
                                fee_tag_recall=fee_tag_recall(
                                    panel, metrics["holdout"]
                                ),
                                parity_equal_adoption=[
                                    parity_at_equal_adoption(y, awards)
                                    for y in metrics["years"]
                                ],
                                **metrics,
                            )
                        )
    return dict(years=[2023, 2024, 2025], scenarios=results)


def table(results):
    lines = [
        "| Closed-epoch lookups needing a scan | Older single-input floor (BTH) | Two-input floor (BTH) | Purchases covered, 100 / 200 BTH | Fee burden ratio | Fee/tag guess, equal group weights |",
        "| ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for r in results["scenarios"]:
        if (r["invoices"], r["unit_pico"], r["schedule"], r["rule"]) != (
            "lower",
            CENTRAL,
            "ledger_linux_high",
            "wealth_factors",
        ):
            continue
        y = r["years"][-1]
        coverage = " / ".join(f"{100 * float(x):.2f}%" for x in y["coverage"])
        lines.append(
            f"| {r['miss_percent']}% | {r['floors_pico']['older_change'] / BTH:.5f} | "
            f"{r['floors_pico']['two_inputs'] / BTH:.5f} | {coverage} | {float(y['burden_ratio']):.3f} | "
            f"{100 * float(r['fee_tag_recall']['balanced']):.2f}% |"
        )
    return "\n".join(lines)


def validation_table(data):
    lines = [
        "| Payment height | Inputs | Linux batch, first / repeat (ms) | Linux four stages, before / after (ms) | macOS four stages, before / after (ms) | Linux four stages after reopening (ms) |",
        "| ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for row in data["payments"]:

        def stages(platform):
            return " / ".join(
                f"{median(sum(v) for v in row[platform][version]['continuous']) / 1e6:.1f}"
                for version in VERSIONS
            )

        new = row["linux"]["candidate"]
        batch = " / ".join(
            f"{median(new[k]) / 1e6:.1f}" for k in ("cold_ns", "warm_ns")
        )
        lines.append(
            f"| {row['height']} | {row['inputs']} | {batch} | {stages('linux')} | {stages('darwin')} | {sum(new['reopened']) / 1e6:.1f} |"
        )
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--collect", type=Path)
    mode.add_argument("--write", type=Path, metavar="DIARIES")
    mode.add_argument("--check", type=Path, metavar="DIARIES")
    args = parser.parse_args()
    if args.collect:
        MEASUREMENTS.write_text(
            json.dumps(collect(args.collect), indent=2, sort_keys=True) + "\n"
        )
        return
    data = json.loads(MEASUREMENTS.read_bytes())
    result = study(data, args.write or args.check)
    serialized = json.dumps(result, indent=2, sort_keys=True) + "\n"
    if args.write:
        RESULT.write_text(serialized)
        return
    report = (DATA.parent / "ct-closed-issuance.md").read_text()
    if RESULT.read_text() != serialized or any(
        "\n" + t + "\n" not in report for t in (table(result), validation_table(data))
    ):
        raise SystemExit("Closed-epoch validation or pricing results differ")


if __name__ == "__main__":
    main()
