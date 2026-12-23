"""Matched synthetic payment incidence and incremental public disclosure."""
import argparse
import csv
import json
import math
from collections import Counter, defaultdict
from dataclasses import dataclass
from fractions import Fraction
from itertools import product
from pathlib import Path
from statistics import mean

from incidence_circulation import CHECKPOINTS, LOTS_PER_OWNER, OWNERS_PER_TIER, SEEDS, circulate

PICO = 10**12
SHARES = range(5, 100, 5)
RULES = {
    "wealth_curve": "Wealth average, then protocol 10 curve",
    "hidden_factors": "Factors weighted by hidden amounts",
    "bucket_factors": "Factors weighted by public amount buckets",
    "declared_split": "Factors weighted by declared class proportions",
    "equal_inputs": "Equal weight per input",
    "maximum": "Maximum across inputs",
    "per_input": "Charge each input separately, then sum",
    "base_only": "Size fee alone",
}
POOLS = (100_000, 10_000_000)
PRINCIPALS = (1, 8, 9, 10, 11, 12, 100)
COUNTS = (2, 8, 16)
RINGS = ("distinct", "both_high")
TERMS = ("mature_reset", "young_reset", "young_retain")
BITS = (0, 2, 4)


@dataclass(frozen=True)
class Quote:
    fee: int
    pool: int
    disclosure: str


def read_cells(path):
    cells = defaultdict(dict)
    with path.open(newline="") as source:
        for row in csv.DictReader(source):
            key = (int(row["pool_bth"]), int(row["principal_bth"]), int(row["inputs"]),
                   row["rings"], row["terms"], row["rule"], int(row["bits"]))
            share = int(row["share"])
            if share in cells[key]:
                raise ValueError(f"duplicate quote {(key, share)}")
            fee = int(row["fee_pico"])
            pool = int(row["pool_pico"])
            if not 0 <= pool <= fee:
                raise ValueError("invalid fee split")
            cells[key][share] = Quote(fee, pool, row["disclosure"])
    expected = product(POOLS, PRINCIPALS, COUNTS, RINGS, TERMS, RULES, BITS)
    if set(cells) != set(expected) or any(set(q) != set(SHARES) for q in cells.values()):
        raise ValueError("catalogue does not cover the paired grid")
    return cells


def cohort_weight(share, association, richer):
    # Each cohort has total mass 190, with 19 shares on a five-point grid.
    index = share // 5
    if association == "independent":
        return 10
    if association not in ("aligned", "reversed"):
        raise ValueError(association)
    return index if richer == (association == "aligned") else 20 - index


def information(joint):
    """Empirical mutual information in bits for a weighted discrete joint law."""
    first, second = Counter(), Counter()
    total = sum(joint.values())
    if not total:
        return None
    for (a, b), mass in joint.items():
        first[a] += mass
        second[b] += mass
    return max(0.0, sum(m / total * math.log2(m * total / (first[a] * second[b]))
                        for (a, b), m in joint.items() if m))


def rounded(value):
    return None if value is None else round(value, 6)


def measure(quotes, recipient, association):
    """One known public context. Included fees are conditional on funding."""
    # All cells fix the intended recipient at half the input principal.
    fee_totals, funded = [0, 0], [0, 0]
    fee_share, observed_share, observed_owner = Counter(), Counter(), Counter()
    exact_spend = [0, 0]
    for share, quote in quotes.items():
        if quote.fee == recipient:
            for tier in range(2):
                exact_spend[tier] += cohort_weight(share, association, bool(tier))
        if quote.fee >= recipient:  # A second, strictly positive change output is required.
            continue
        observation = (quote.fee, quote.disclosure)
        for tier in range(2):
            weight = cohort_weight(share, association, bool(tier))
            funded[tier] += weight
            fee_totals[tier] += weight * quote.fee
            fee_share[share, quote.fee] += weight
            observed_share[share, observation] += weight
            observed_owner[tier, observation] += weight
    rates = [100 * fees / mass / recipient if mass else None
             for fees, mass in zip(fee_totals, funded)]
    gap = None if None in rates else rates[1] - rates[0]
    return {
        "lower_fee_pct": rounded(rates[0]), "higher_fee_pct": rounded(rates[1]),
        "gap_pp": rounded(gap),
        "lower_funded_pct": rounded(100 * funded[0] / 190),
        "higher_funded_pct": rounded(100 * funded[1] / 190),
        "lower_exact_spend_pct": rounded(100 * exact_spend[0] / 190),
        "higher_exact_spend_pct": rounded(100 * exact_spend[1] / 190),
        "share_fee_bits": rounded(information(fee_share)),
        "share_public_bits": rounded(information(observed_share)),
        "owner_public_bits": rounded(information(observed_owner)),
    }


def unknown_size(cells, rule):
    # Equal prior on nearby principals, independent of cohort and share. Public
    # ring composition, input/output counts, rates, age and output class fixed.
    fees, observations, owners = Counter(), Counter(), Counter()
    known_bits = []
    for principal in (8, 9, 10, 11, 12):
        quotes = cells[10_000_000, principal, 2, "distinct", "mature_reset", rule, 2]
        known_bits.append(measure(quotes, principal * PICO // 2, "aligned")["share_public_bits"])
        for share, quote in quotes.items():
            assert quote.fee < principal * PICO // 2  # same 2-output shape throughout
            observation = (quote.fee, quote.disclosure)
            for tier in range(2):
                mass = cohort_weight(share, "aligned", bool(tier))
                fees[share, quote.fee] += mass
                observations[share, observation] += mass
                owners[tier, observation] += mass
    return {"share_fee_bits": rounded(information(fees)),
            "share_public_bits": rounded(information(observations)),
            "owner_public_bits": rounded(information(owners)),
            "share_public_bits_if_size_known": rounded(sum(known_bits) / len(known_bits))}


def spending_panel(cells):
    """Matched ticket and matched fraction of wealth, with a size-fee sensitivity."""
    result = {}
    for unit in (0, PICO // 40, PICO // 8, PICO // 4):
        schedules = {}
        for mode, principals in [("equal_ticket", (10, 10)), ("equal_fraction", (10, 100))]:
            tiers = []
            for tier, principal in enumerate(principals):
                quotes = cells[10_000_000, principal, 2, "distinct", "mature_reset", "hidden_factors", 2]
                adjusted = {s: q.fee - 2 * (PICO // 4 - unit) for s, q in quotes.items()}
                assert all(0 <= fee < principal * PICO // 2 for fee in adjusted.values())
                # Divide after summing integer fees so comparisons use unrounded rates.
                fees = sum(cohort_weight(s, "aligned", bool(tier)) * fee
                           for s, fee in adjusted.items())
                rate = 100 * fees / (190 * principal * PICO // 2)
                tiers.append({"fee_pct_of_payment": rate, "fee_pct_of_wealth":
                             rounded(rate * (principal / 2) / (100, 1000)[tier])})
            schedules[mode] = {"lower": tiers[0], "higher": tiers[1],
                               "gap_pp": rounded(tiers[1]["fee_pct_of_payment"]
                                                 - tiers[0]["fee_pct_of_payment"])}
            for tier in tiers:
                tier["fee_pct_of_payment"] = rounded(tier["fee_pct_of_payment"])
        result[str(unit)] = schedules
    return result


def net_incidence(cells):
    """Funded two-cohort trade, followed by a sensitivity to fee-pool ownership."""
    result = {}
    wealth = [OWNERS_PER_TIER * v * PICO for v in (100, 1000)]
    for mode, principals in [("equal_ticket", (10, 10)), ("equal_fraction", (10, 100))]:
        rules = {}
        for rule in RULES:
            fees = [0, 0]
            pool = 0
            for tier, principal in enumerate(principals):
                quotes = cells[10_000_000, principal, 2, "distinct", "mature_reset", rule, 2]
                for share, q in quotes.items():
                    assert q.fee < principal * PICO // 2
                    owners = cohort_weight(share, "aligned", bool(tier))
                    fees[tier] += owners * q.fee
                    pool += owners * q.pool
            burned = sum(fees) - pool
            # Equality of (fees - payout) / opening wealth across tiers.
            equalizing_share = Fraction(wealth[1] * fees[0] + wealth[0] * (pool - fees[1]),
                                        sum(wealth) * pool)
            def burden(share):
                awards = [share * pool, (1 - share) * pool]
                net = [f - a for f, a in zip(fees, awards)]
                assert sum(net) == burned
                return [100 * n / w for n, w in zip(net, wealth)]

            assert burden(equalizing_share)[0] == burden(equalizing_share)[1]
            outcomes = {}
            for name, share in [("equal_records", Fraction(1, 2)),
                                ("wealth_proportional_records", Fraction(wealth[0], sum(wealth)))]:
                lo, hi = burden(share)
                outcomes[name] = {"lower_net_pct_of_wealth": rounded(float(lo)),
                                  "higher_net_pct_of_wealth": rounded(float(hi))}
            rules[rule] = {"pool_bth": rounded(pool / PICO), "burn_bth": rounded(burned / PICO),
                           "lower_payout_pct_for_equal_burden": rounded(float(100 * equalizing_share)),
                           "outcomes": outcomes}
        result[mode] = rules
    return result


def circulation_panel(cells):
    initial = []
    for tier, width in enumerate(LOTS_PER_OWNER):
        for share in SHARES:
            initial.extend([share] * width * cohort_weight(share, "aligned", bool(tier)))
    assert len(initial) == sum(LOTS_PER_OWNER) * OWNERS_PER_TIER
    rules = ("wealth_curve", "hidden_factors")
    tables = {r: cells[10_000_000, 10, 2, "distinct", "mature_reset", r, 2] for r in rules}
    recipient = 5 * PICO
    assert all(q.fee < recipient for quotes in tables.values() for q in quotes.values())
    summary = {}
    for mode, exchanges in [("equal_volume", (1, 1)), ("equal_turnover", (1, 10))]:
        samples = defaultdict(list)
        for seed in SEEDS:
            for week, inventory in circulate(initial, exchanges, seed):
                for rule, quotes in tables.items():
                    rates = []
                    owner_public = Counter()
                    for tier, counts in enumerate(inventory):
                        n = sum(counts.values())
                        rates.append(100 * sum(c * quotes[s].fee for s, c in counts.items())
                                     / (recipient * n))
                        for share, c in counts.items():
                            # Choose either household tier with equal probability,
                            # then choose one lot uniformly within that tier.
                            owner_public[tier, quotes[share].fee] += c / n
                    samples[week, rule].append((rates[1] - rates[0], information(owner_public)))
        # Conditional expectation of each tier's mean fee after one uniform
        # shuffle is linear. The expected gap contracts by this factor per swap.
        a, b = exchanges
        contraction = 1 - a * b / (a + b) * sum(1 / w for w in LOTS_PER_OWNER)
        checkpoints = {}
        for week in CHECKPOINTS:
            values = {}
            for rule in rules:
                gaps, owner_bits = zip(*samples[week, rule])
                values[rule] = {
                    "mean_gap_pp": rounded(mean(gaps)), "seed_min_pp": rounded(min(gaps)),
                    "seed_max_pp": rounded(max(gaps)),
                    "expected_gap_pp": rounded(samples[0, rule][0][0] * contraction**week),
                    "mean_owner_public_bits": rounded(mean(owner_bits)),
                }
            checkpoints[str(week)] = values
        summary[mode] = checkpoints
    return summary


def summarize(cells):
    def panel(pool=10_000_000, principal=10, count=2, rings="distinct",
              terms="mature_reset", rule="hidden_factors", bits=2, association="aligned"):
        key = pool, principal, count, rings, terms, rule, bits
        return measure(cells[key], principal * PICO // 2, association)

    headline = {rule: panel(rule=rule) for rule in RULES}
    for rule, result in headline.items():
        known = cells[10_000_000, 10, 2, "distinct", "mature_reset", rule, 2]
        grouped = Counter((q.fee, q.disclosure) for q in known.values())
        result["distinct_public_outcomes"] = len(grouped)
        result["shares_identified_exactly"] = sum(n == 1 for n in grouped.values())
    rounding = {rule: {str(bits): panel(rule=rule, bits=bits) for bits in BITS}
                for rule in ("wealth_curve", "hidden_factors", "bucket_factors", "declared_split")}
    associations = {association: {rule: panel(rule=rule, association=association) for rule in RULES}
                    for association in ("independent", "reversed")}
    amounts = {str(p): {str(c): panel(principal=p, count=c) for c in COUNTS} for p in (1, 10, 100)}
    sensitivities = {setting: {rule: panel(rule=rule, **kwargs) for rule in RULES}
                     for setting, kwargs in [("smaller_pool", {"pool": 100_000}),
                                              ("both_high", {"rings": "both_high"}),
                                              ("young_reset", {"terms": "young_reset"}),
                                              ("young_retain", {"terms": "young_retain"})]}
    return {"quote_count": sum(map(len, cells.values())), "matched": headline, "rounding": rounding,
            "association": associations, "principal_and_input_count": amounts,
            "sensitivity": sensitivities,
            "unknown_principal": {rule: unknown_size(cells, rule) for rule in RULES},
            "spending": spending_panel(cells), "net_incidence": net_incidence(cells),
            "circulation": circulation_panel(cells)}


def verify(cells):
    # Check every quote for each cell, including cases that could not be funded.
    for (pool, principal, count, rings, terms, rule, bits), quotes in cells.items():
        if rule == "base_only":
            assert {q.fee for q in quotes.values()} == {count * PICO // 4}
        if rule == "hidden_factors":
            declared = cells[pool, principal, count, rings, terms, "declared_split", bits]
            assert all(q.fee == declared[s].fee for s, q in quotes.items())
        exact = cells[pool, principal, count, rings, terms, rule, 0]
        assert all(q.fee >= exact[s].fee for s, q in quotes.items())
        if bits == 2:
            finer = cells[pool, principal, count, rings, terms, rule, 4]
            assert all(q.fee >= finer[s].fee for s, q in quotes.items())
        recipient = principal * PICO // 2
        indep = measure(quotes, recipient, "independent")
        assert indep["gap_pp"] in (None, 0) and indep["owner_public_bits"] in (None, 0)
        aligned = measure(quotes, recipient, "aligned")
        rev = measure(quotes, recipient, "reversed")
        assert aligned["lower_fee_pct"] == rev["higher_fee_pct"]
        assert aligned["higher_funded_pct"] == rev["lower_funded_pct"]
        assert aligned["owner_public_bits"] == rev["owner_public_bits"]
        if aligned["share_public_bits"] is not None:
            assert aligned["share_public_bits"] >= aligned["share_fee_bits"]
    hidden = cells[10_000_000, 10, 2, "distinct", "mature_reset", "hidden_factors", 0]
    # Same factor and charge kernel as the published 1/9 row, on 10 BTH gross
    # principal instead of its 9 BTH output sum, plus the 0.5 BTH size fee.
    assert hidden[10].fee == 500_000_000_000 + 94_800_000_000


def check_published_table(result, report):
    rows = set(report.read_text().splitlines())
    for rule, label in RULES.items():
        row = result["matched"][rule]
        gap = row["gap_pp"]
        difference = f"{gap:+.2f}" if gap else "0.00"
        expected = (f"| {label} | {row['lower_fee_pct']:.2f}% | {row['higher_fee_pct']:.2f}%"
                    f" | {difference} | {row['share_public_bits']:.2f} |")
        if expected not in rows:
            raise ValueError(f"published fee comparison differs from measurement: {expected}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalogue", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--check-report", type=Path, help="check the published fee comparison table")
    args = parser.parse_args()
    cells = read_cells(args.catalogue)
    verify(cells)
    result = summarize(cells)
    if args.check_report:
        check_published_table(result, args.check_report)
    args.output.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
