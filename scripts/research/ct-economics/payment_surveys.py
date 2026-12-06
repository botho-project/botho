"""Rebuild aggregate checking-balance and payment statistics from pinned public surveys."""

import argparse
import csv
import hashlib
import io
import json
import math
import os
import subprocess
import tempfile
import zipfile
from collections import Counter, defaultdict
from datetime import date
from decimal import Decimal
from functools import cache
from pathlib import Path

ATLANTA = "https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/"
BOARD = "https://www.federalreserve.gov/econres/files/"
SOURCES = {
    "diary2023.zip": (
        ATLANTA + "2023/2023-diary-of-consumer-payment-choice.zip",
        "0eebff697b11daa2690f3f78770bf67b97ae93f3ab1aa8a8b8cfb0ff08c9703a",
    ),
    "diary2024.zip": (
        ATLANTA + "2024/2024-diary-of-consumer-payment-choice.zip",
        "9d79244687794da4755494dcf763ddcdb805888ca70ead6edc4fa055717c0a50",
    ),
    "diary2025.zip": (
        ATLANTA + "2025/dcpc-2025-public-csv.zip",
        "75c1456bc4e25761afd157b72e35b362968f07327ebcb1e72fa82c4e6f89e68c",
    ),
    "scfsummary.zip": (
        BOARD + "scfp2025excel.zip",
        "183d1ecb39c83bd3c5bd7d69ee28ae2f96a23c2d8311650126c3c3bdbc126fb8",
    ),
    "scfraw.zip": (
        BOARD + "scf2025ascii.zip",
        "a22070740e1f4e0d11844b9425cabe531dc22dd5b2ca0b8be0915af762a8804f",
    ),
    "scfrep.zip": (
        BOARD + "scf2025rw1s.zip",
        "24a91e287a120e82fc1a1fa5521951dc173c72923ae5ed4d7e5c41d3ccc5c6e4",
    ),
    "scfmap.txt": (
        BOARD + "2025map.txt",
        "a105f8445e8e063d3de02be8c6b217d5c443c6cbb33ec9ee90a1654bd01aa30c",
    ),
}
LOWER = (1, 250, 500, 1000, 2000, 4000, 8000, 16000)
WEIGHTS = ("dow_weight", "daily_weight")
D = Decimal


def band(balance):
    return str(next((low for low in reversed(LOWER) if balance >= low), 0))


def verify(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    if h.hexdigest() != SOURCES[path.name][1]:
        raise ValueError(f"Source checksum mismatch for {path.name}")


def fetch(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for name, (url, _) in SOURCES.items():
        target = folder / name
        if not target.exists():
            with tempfile.TemporaryDirectory(dir=folder) as tmp:
                new = Path(tmp) / name
                subprocess.run(
                    [
                        "curl",
                        "--fail",
                        "--silent",
                        "--show-error",
                        "--location",
                        "--retry",
                        "2",
                        "--max-time",
                        "180",
                        "--output",
                        new,
                        url,
                    ],
                    check=True,
                )
                verify(new)
                os.replace(new, target)
        else:
            verify(target)


def csv_rows(archive, name):
    with archive.open(name) as f:
        yield from csv.DictReader(io.TextIOWrapper(f, encoding="utf-8-sig"))


def number(value):
    return None if value in ("", "NA") else D(value)


def rounded(value):
    return format(value.quantize(D("0.000000001")), "f")


@cache
def qualifying_tail(n, pct, limit):
    """Probability that more than limit of n independent payments qualify."""
    if n <= limit:
        return D(0)
    numerator = sum(
        math.comb(n, i) * pct**i * (100 - pct) ** (n - i)
        for i in range(limit + 1, n + 1)
    )
    return D(numerator) / (100**n)


def diary(path, year):
    with zipfile.ZipFile(path) as z:
        (name,) = [s for s in z.namelist() if "daylevel" in s and s.endswith(".csv")]
        days = list(csv_rows(z, name))
    keyed = {(r["id"], r["diary_day"]): r for r in days}
    assert len(days) == len(keyed)
    counts = Counter()
    all_people = set()
    by_band = defaultdict(list)
    for r in days:
        if r["diary_day"] not in ("2", "3"):
            continue
        current_date = date.fromisoformat(r["date"])
        if (current_date.year, current_date.month) != (year, 10):
            continue
        counts["octoberDays2And3"] += 1
        weights = [number(r[k]) for k in WEIGHTS]
        if any(w is None or w <= 0 for w in weights):
            counts["noPositiveNationalWeight"] += 1
            continue
        prior = keyed.get((r["id"], str(int(r["diary_day"]) - 1)))
        if (
            prior is None
            or (current_date - date.fromisoformat(prior["date"])).days != 1
        ):
            counts["noConsecutivePriorDay"] += 1
            continue
        bal = number(prior["chk_bal"])
        if bal is None:
            counts["missingPriorBalance"] += 1
            continue
        n = number(r["numberofpayments"])
        if n is None:
            counts["missingPaymentCount"] += 1
            continue
        assert n >= 0 and n == int(n)
        answer = number(r["anypayments"])
        assert answer in (None, 0, 1)
        by_band[band(bal)].append((r["id"], bal, n, answer, weights))
        counts["included"] += 1
        all_people.add(r["id"])
    assert (
        counts["octoberDays2And3"] == sum(counts.values()) - counts["octoberDays2And3"]
    )
    result = {}
    for b, cases in by_band.items():
        out = dict(
            days=len(cases),
            respondents=len({r[0] for r in cases}),
            zeroPaymentDays=sum(n == 0 for _, _, n, _, _ in cases),
            missingDirectAnswer=sum(a is None for _, _, _, a, _ in cases),
        )
        for j, label in enumerate(WEIGHTS):
            weight = sum(ws[j] for _, _, _, _, ws in cases)
            measured = sum(ws[j] for _, _, _, a, ws in cases if a is not None)
            frequencies = Counter()
            for _, _, n, _, ws in cases:
                frequencies[int(n)] += ws[j]
            tails = {
                f"{pct}pct": {
                    str(limit): rounded(
                        sum(
                            v * qualifying_tail(n, pct, limit)
                            for n, v in frequencies.items()
                        )
                        / weight
                    )
                    for limit in (0, 2, 4)
                }
                for pct in (1, 10, 100)
            }
            rare = {f"opportunityAt{p}Pct": tails[f"{p}pct"]["0"] for p in (1, 10)}
            out[label] = dict(
                **rare,
                qualifyingTails=tails,
                meanPriorBalance=rounded(
                    sum(ws[j] * bal for _, bal, _, _, ws in cases) / weight
                ),
                paymentsPerDay=rounded(
                    sum(ws[j] * n for _, _, n, _, ws in cases) / weight
                ),
                activeShare=rounded(
                    sum(ws[j] for _, _, n, _, ws in cases if n > 0) / weight
                ),
                directActiveShare=rounded(
                    sum(ws[j] for _, _, _, a, ws in cases if a == 1) / measured
                ),
            )
        result[b] = out
    return dict(counts=dict(counts), respondents=len(all_people), bands=result)


def weighted_median(values):
    ordered = sorted(values)
    total = sum(w for _, w in ordered)
    acc = D(0)
    for x, w in ordered:
        acc += w
        if acc * 2 >= total:
            return x
    raise ValueError("No weighted observations")


def scf(folder):
    # The Fed's extract adds non-money-market accounts and applies the sixth
    # account's type to the residual balance. Verify the raw account map
    # against this independent published total for every family/imputation.
    accounts = [(f"X{x}", f"X{x + 1}") for x in range(3506, 3527, 4)] + [
        ("X3529", "X3527")
    ]
    wanted = {"X3501", "Y1", "YY1"} | {k for pair in accounts for k in pair}
    fields = {}
    for line in (folder / "scfmap.txt").read_text().splitlines():
        name, _, _, width, end = line.split("\t")
        if name in wanted:
            fields[name] = slice(int(end) - int(width), int(end))
    assert fields.keys() == wanted
    primary = {}
    with zipfile.ZipFile(folder / "scfraw.zip") as z, z.open("scf2025.ascii") as f:
        for row in f:
            values = {k: D(row[s].decode().strip()) for k, s in fields.items()}
            own, balance, imp, family = (
                values[k] for k in ("X3501", "X3506", "Y1", "YY1")
            )
            checking = sum(
                max(0, values[amount]) for amount, kind in accounts if values[kind] == 5
            )
            assert own in (1, 5) and balance >= -1
            assert own == 1 or balance == 0
            assert imp not in primary and imp // 10 == family
            primary[imp] = (family, max(0, balance), checking)
    implicates = defaultdict(list)
    cases = defaultdict(set)
    with zipfile.ZipFile(folder / "scfsummary.zip") as z:
        for r in csv_rows(z, "SCFP2025.csv"):
            imp, family = int(r["Y1"]), int(r["YY1"])
            raw_family, balance, checking = primary.pop(imp)
            assert family == raw_family and checking == D(r["CHECKING"])
            w, wealth, spend = (D(r[k]) for k in ("WGT", "NETWORTH", "TOTSPENDNH"))
            assert w > 0 and spend >= 0
            implicates[imp % 10].append((family, balance, w, wealth, spend))
            cases[family].add(imp % 10)
    assert (
        not primary
        and len(cases) == 4360
        and all(v == set(range(1, 6)) for v in cases.values())
    )
    medians = []
    national_nonpositive = []
    estimates = defaultdict(list)
    for rows in implicates.values():
        median = weighted_median([(wealth, w) for _, _, w, wealth, _ in rows])
        medians.append(median)
        national_nonpositive.append(
            sum(w for _, _, w, wealth, _ in rows if wealth <= 0)
            / sum(w for _, _, w, _, _ in rows)
        )
        groups = defaultdict(list)
        for _, balance, w, wealth, spend in rows:
            groups[band(balance)].append((w, wealth, spend))
        for b, g in groups.items():
            estimates[b].append(
                dict(
                    cases=len(g),
                    nonpositive=sum(w for w, wealth, _ in g if wealth <= 0)
                    / sum(w for w, _, _ in g),
                    medianOnePctRate=weighted_median(
                        [
                            (spend / (100 * wealth), w)
                            for w, wealth, spend in g
                            if wealth > 0
                        ]
                    ),
                    aboveMedian=sum(w for w, wealth, _ in g if wealth > median)
                    / sum(w for w, _, _ in g),
                    medianNetWorth=weighted_median([(wealth, w) for w, wealth, _ in g]),
                    medianAnnualSpending=weighted_median(
                        [(spend, w) for w, _, spend in g]
                    ),
                )
            )
    result = {}
    for b, g in estimates.items():
        assert len(g) == 5
        result[b] = {
            k: rounded(sum(D(row[k]) for row in g) / 5)
            for k in (
                "aboveMedian",
                "medianNetWorth",
                "medianAnnualSpending",
                "nonpositive",
                "medianOnePctRate",
            )
        }
        result[b]["familiesPerImplicate"] = [
            min(row["cases"] for row in g),
            max(row["cases"] for row in g),
        ]
    from survey_uncertainty import scf_uncertainty

    comparison = scf_uncertainty(folder / "scfrep.zip", implicates)
    for key, b in (("lowerAbove", "1000"), ("higherAbove", "2000")):
        assert comparison[key]["estimate"] == result[b]["aboveMedian"]
    return dict(
        bandComparison=comparison,
        samplingReplicates=999,
        families=len(cases),
        implicates=len(implicates),
        medianNetWorth=rounded(sum(medians) / 5),
        nonpositive=rounded(sum(national_nonpositive) / 5),
        bands=result,
    )


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("mode", choices=("fetch", "aggregate"))
    ap.add_argument("folder", type=Path)
    args = ap.parse_args()
    if args.mode == "fetch":
        fetch(args.folder)
    else:
        for name in SOURCES:
            verify(args.folder / name)
        data = dict(
            sources={k: {"url": v[0], "sha256": v[1]} for k, v in SOURCES.items()},
            diary={
                str(y): diary(args.folder / f"diary{y}.zip", y)
                for y in (2023, 2024, 2025)
            },
            family=scf(args.folder),
        )
        print(json.dumps(data, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
