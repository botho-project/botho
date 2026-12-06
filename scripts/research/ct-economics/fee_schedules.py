"""Price matched purchases using public fee schedules fitted to the 5 BTH purchase."""
import argparse
import csv
from collections import Counter, defaultdict
from dataclasses import dataclass
from itertools import combinations
from pathlib import Path

from incidence_summary import PICO, SHARES, information, read_cells, rounded

POOLS = (100_000, 10_000_000)
SIZES = (100, 105, 110, 125, 150, 200, 800, 900, 1000, 1100, 1200, 10_000)


@dataclass(frozen=True)
class Band:
    low: int
    high: int
    mean: int


def fit_schedules(fees):
    """At each price count minimize total upward adjustment over 19 equally likely mixes."""
    mass = Counter(fees)
    levels = sorted(mass)
    best = {}
    for prices in range(1, len(levels) + 1):
        for cuts in combinations(range(1, len(levels)), prices - 1):
            ends = (0, *cuts, len(levels))
            bands = []
            extra = 0
            for start, stop in zip(ends, ends[1:]):
                group = levels[start:stop]
                count = sum(mass[value] for value in group)
                total = sum(value * mass[value] for value in group)
                mean = (2 * total + count) // (2 * count)
                assert abs(count * mean - total) * 2 <= count
                bands.append(Band(group[0], group[-1], mean))
                extra += group[-1] * count - total
            # On equal cost choose the lexicographically earliest cuts.
            if prices not in best or extra < best[prices][0]:
                best[prices] = (extra, bands)
    return {prices: bands for prices, (_, bands) in best.items()}


def public_fee(original, bands, policy):
    for band in bands:
        if band.low <= original <= band.high:
            return getattr(band, policy)
    return original


def load_quotes(path, catalogue):
    data = defaultdict(dict)
    with path.open(newline="") as source:
        for row in csv.DictReader(source):
            key = (int(row["pool_bth"]), int(row["principal_pico"]))
            mix = int(row["domestic_permille"])
            if mix in data[key]:
                raise ValueError(f"duplicate quote {key} {mix}")
            data[key][mix] = int(row["fee_pico"])
    assert set(data) == {(pool, n * PICO // 100) for pool in POOLS for n in SIZES}
    for fees in data.values():
        assert set(fees) == set(range(1, 1000)) and min(fees.values()) >= PICO // 2
    for pool in POOLS:
        for principal in (1, 8, 9, 10, 11, 12, 100):
            original = catalogue[pool, principal, 2, "distinct", "mature_reset", "hidden_factors", 2]
            for share in SHARES:
                assert original[share].fee == data[pool, principal * PICO][10 * share]
    return data


def evaluate(data, bands, policy, pool, sizes, mixes, size_fee=PICO // 2):
    """Equal frequency per principal. A funded payment must leave positive change."""
    fees, spending, changes = [0, 0], [0, 0], [0, 0]
    shares, cohorts = Counter(), Counter()
    funded_cases = gained = lost = baseline_revenue = 0
    funded_weight = [0, 0]
    known_information = 0.0
    for size in sizes:
        by_size = Counter()
        principal = size * PICO // 100
        recipient = principal // 2
        for share in mixes:
            quote = data[pool, principal][share]
            # The fitted surcharge boundaries stay fixed when the public size fee changes.
            original = quote - PICO // 2 + size_fee
            fee = public_fee(quote, bands, policy) - PICO // 2 + size_fee
            assert fee >= size_fee
            if policy == "high":
                assert fee >= original
            if policy == "low":
                assert fee <= original
            if original < recipient:
                baseline_revenue += original * 1000  # total mass of both cohorts per mix
            gained += fee < recipient <= original
            lost += original < recipient <= fee
            if fee >= recipient:
                continue
            funded_cases += 1
            for tier, weight in enumerate((1000 - share, share)):
                funded_weight[tier] += weight
                fees[tier] += fee * weight
                changes[tier] += (fee - original) * weight
                spending[tier] += recipient * weight
                shares[share, fee] += weight
                by_size[share, fee] += weight
                cohorts[tier, fee] += weight
        if by_size:
            known_information += sum(by_size.values()) * information(by_size)
    total_weight = sum(shares.values())
    rates = [100 * fee / paid if paid else None for fee, paid in zip(fees, spending)]
    cases = len(sizes) * len(mixes)
    assert sum(mixes) * 2 == 1000 * len(mixes)  # equally likely cohorts
    return {
        "sizeShareCases": cases,
        "twoInputSizeFeeBth": size_fee / PICO,
        "fundedCases": funded_cases,
        "smallFundedPct": rounded(100 * funded_weight[0] / (cases * 500)),
        "largeFundedPct": rounded(100 * funded_weight[1] / (cases * 500)),
        "newlyFunded": gained,
        "newlyUnfunded": lost,
        "paidFeeLevels": len({fee for _, fee in shares}),
        "meanFeeCollectedBthPerAttempt": rounded(sum(fees) / (cases * 1000 * PICO)),
        "feeRevenueChangePct": rounded(100 * (sum(fees) - baseline_revenue) / baseline_revenue)
        if baseline_revenue else None,
        "smallFeePctOfPurchases": rounded(rates[0]),
        "largeFeePctOfPurchases": rounded(rates[1]),
        "gapPercentagePoints": rounded(rates[1] - rates[0]) if total_weight else None,
        "meanFeeChangeBthOnFundedCases":
            rounded(sum(changes) / (total_weight * PICO)) if total_weight else None,
        "shareBits": rounded(information(shares)),
        "shareBitsGivenSize": rounded(known_information / total_weight) if total_weight else None,
        "wealthTierBits": rounded(information(cohorts)),
    }


def study(data):
    coarse, fine = range(50, 1000, 50), range(1, 1000)
    small = (10_000_000, (100, 105, 110, 125, 150, 200), fine)
    calibration = data[10_000_000, 10 * PICO]
    schedules = fit_schedules(calibration[mix] for mix in coarse)
    panels = {
        "calibration5Bth": (10_000_000, (1000,), coarse),
        "fine5Bth": (10_000_000, (1000,), fine),
        "heldOut4To6Bth": (10_000_000, (800, 900, 1100, 1200), fine),
        "smallerOriginPool5Bth": (100_000, (1000,), fine),
        "halfToOneBth": small,
        "halfToOneBthQuarterBase": (*small, PICO // 4),
        "halfToOneBthFiveCentBase": (*small, PICO // 20),
        "fiftyBth": (10_000_000, (10_000,), fine),
    }
    for prices, bands in schedules.items():
        outcomes = {}
        for policy in ("low", "mean", "high"):
            outcomes[policy] = {
                name: evaluate(data, bands, policy, *panel)
                for name, panel in panels.items()
            }
            if prices == len(schedules):
                for name, panel in panels.items():
                    assert outcomes[policy][name] == evaluate(data, [], policy, *panel)
        ceiling = outcomes["high"]["calibration5Bth"]
        floor = outcomes["low"]["calibration5Bth"]
        mean = outcomes["mean"]["calibration5Bth"]
        assert ceiling["fundedCases"] == mean["fundedCases"] == floor["fundedCases"] == len(SHARES)
        assert ceiling["shareBits"] == mean["shareBits"] == floor["shareBits"]
        assert ceiling["wealthTierBits"] == mean["wealthTierBits"] == floor["wealthTierBits"]
        assert mean["paidFeeLevels"] == prices
        assert mean["meanFeeChangeBthOnFundedCases"] == 0
        yield prices, bands, outcomes


def verify_report(rows, report):
    lines = report.read_text().splitlines()
    labels = {"low": "Band minimum", "mean": "Band mean", "high": "Band maximum"}
    counts = defaultdict(dict)
    for row in rows:
        if row["calibrationPrices"] == 8 and row["price"] == "mean":
            label = "Original hidden-weight fee"
        elif row["calibrationPrices"] == 2:
            label = labels[row["price"]]
        else:
            continue
        if row["panel"] in ("halfToOneBth", "halfToOneBthQuarterBase", "halfToOneBthFiveCentBase"):
            counts[row["twoInputSizeFeeBth"]][label] = row["fundedCases"]
        revenue = row["feeRevenueChangePct"]
        signed = (f"{revenue:+.2f}" if revenue else "0.00").replace("-", "−")
        if row["panel"] == "fine5Bth":
            values = [f"{row['smallFeePctOfPurchases']:.2f}%", f"{row['largeFeePctOfPurchases']:.2f}%",
                      f"{row['gapPercentagePoints']:+.2f}", f"{row['shareBits']:.2f}"]
        elif row["panel"] == "halfToOneBth":
            values = [f"{row[k]:,}" for k in ("fundedCases", "newlyUnfunded", "newlyFunded")]
        else:
            continue
        line = "| " + " | ".join([label, *values, f"{signed}%"]) + " |"
        if line not in lines:
            raise ValueError(f"published price schedule result differs: {line}")
    for base, cases in counts.items():
        values = [f"{cases[label]:,}" for label in ("Original hidden-weight fee", *labels.values())]
        line = f"| {base:.2f} BTH | " + " | ".join(values) + " |"
        if line not in lines:
            raise ValueError(f"published size fee result differs: {line}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalogue", type=Path)
    parser.add_argument("fine_quotes", type=Path)
    parser.add_argument("output_dir", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    rows, ranges = [], []
    for prices, bands, outcomes in study(load_quotes(args.fine_quotes, read_cells(args.catalogue))):
        for band in bands:
            ranges.append(dict(calibrationPrices=prices, lowPico=band.low, meanPico=band.mean, highPico=band.high))
        for policy, panels in outcomes.items():
            for name, metrics in panels.items():
                rows.append(dict(calibrationPrices=prices, price=policy, panel=name, **metrics))
    for filename, records in (("ct-fee-schedule-bands.csv", ranges), ("ct-fee-schedule-results.csv", rows)):
        with (args.output_dir / filename).open("w", newline="") as dest:
            writer = csv.DictWriter(dest, fieldnames=records[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(records)
    if args.check_report:
        verify_report(rows, args.check_report)


if __name__ == "__main__":
    main()
