"""Price lottery incidence for mixed-input shopping days under stated ticket ownership.

Repeat the five certified ticket inventories in chronological order. An equal
fraction of the modeled fees funds each block. Enumerate the four distinct
winning tickets per block and convolve the distribution across independent
blocks. The balance groups represent equal numbers of buyer-days.
"""

import argparse
import json
import math
from collections import defaultdict
from fractions import Fraction
from functools import cache
from pathlib import Path

DOCS = Path(__file__).resolve().parents[3] / "docs"
FEES = DOCS / "research/generated/ct-mixed-change.json"
DRAWS = DOCS / "operations/testnet-stress-evidence/2026-12-06-ct-fee-draws.json"
MODELS = (
    "receipts_only",
    "opening_notes",
    "payer_to_lower",
    "supplier_to_higher",
    "equal_tickets",
    "balance_weighted",
)
HORIZONS = (5, 50)
RETURN = 0.8


def inventories(draws, model):
    result = []
    for draw in draws:
        size = draw["members"]
        books = {k: sum(v.values()) for k, v in draw["counts"].items()}
        assert sum(books.values()) == size and books["customer"] == books["fresh"] == 0
        assert len(draw["winners"]) == 4 and draw["paid"] == 4 * draw["fees"] // 5
        pair = {
            "receipts_only": (0, 0),
            "opening_notes": tuple(draw["basketTickets"]),
            "payer_to_lower": (books["payer"], 0),
            "supplier_to_higher": (books["payer"], books["bulk"]),
            "equal_tickets": (size // 2, size // 2),
            "balance_weighted": (size // 3, size - size // 3),
        }[model]
        result.append((*pair, size - sum(pair)))
    return tuple(result)


def one_draw(lower, higher, others):
    size = lower + higher + others
    denominator = math.comb(size, 4)
    ways = defaultdict(int)
    for l in range(min(lower, 4) + 1):
        for h in range(min(higher, 4 - l) + 1):
            rest = 4 - l - h
            if rest <= others:
                ways[2 * l - h] += (
                    math.comb(lower, l) * math.comb(higher, h) * math.comb(others, rest)
                )
    assert sum(ways.values()) == denominator
    return {score: n / denominator for score, n in ways.items()}


@cache
def draws_until(tickets, blocks):
    assert blocks % len(tickets) == 0
    pmf = {0: 1.0}
    for i in range(blocks):
        new = defaultdict(float)
        for increment, p in one_draw(*tickets[i % len(tickets)]).items():
            for score, prob in pmf.items():
                new[score + increment] += p * prob
        pmf = new
    shares = [
        sum(row[k] / sum(row) for row in tickets) / len(tickets) for k in range(2)
    ]
    assert math.isclose(sum(pmf.values()), 1.0, abs_tol=1e-12)
    assert math.isclose(
        sum(s * p for s, p in pmf.items()) / (4 * blocks),
        2 * shares[0] - shares[1],
        abs_tol=1e-12,
    )
    return shares, pmf


def evaluate(row, tickets, n):
    # R = (lower fees / 100 BTH) / (higher fees / 200 BTH).
    ratio = float(row["burden_ratio"])
    total = float(row["gross_fee_per_100_days"])
    lower = total * ratio / (2 + ratio)
    higher = total - lower
    pool = total * RETURN
    shares, pmf = draws_until(tickets, n)
    # A whole winner slot receives pool / (4*n). Compare monetary burdens
    # directly so that rebates larger than fees cause no division by zero.
    # Propagate the half-unit rounding of the published nine-place fee ratio.
    # If it straddles a whole winning slot, the input would need more precision.
    r = Fraction(row["burden_ratio"])
    half_unit = Fraction(1, 2_000_000_000)

    def cutoff(ratio):
        return math.ceil(5 * n * (2 * ratio - 2) / (ratio + 2))

    needed = cutoff(r - half_unit)
    assert needed == cutoff(r + half_unit)
    probability = math.fsum(p for score, p in pmf.items() if score >= needed)
    net = [lower - pool * shares[0], higher - pool * shares[1]]
    # Each group supplies 50 buyer-days at 100 and 200 BTH respectively.
    gap_bp = 10000 * (net[0] / 5000 - net[1] / 10000)
    return dict(
        net_fee_bth=[round(v, 8) for v in net],
        gap_bp=round(gap_bp, 6),
        parity_probability=float(f"{probability:.9g}"),
    )


def study():
    diaries = json.loads(FEES.read_bytes())
    draws = json.loads(DRAWS.read_bytes())["draws"]
    prices = []
    ticket_sets = {k: inventories(draws, k) for k in MODELS}
    for scenario in diaries["scenarios"]:
        for year, row in zip(
            diaries["years"], scenario["independent"]["years"], strict=True
        ):
            outcomes = {
                model: {str(n): evaluate(row, tickets, n) for n in HORIZONS}
                for model, tickets in ticket_sets.items()
            }
            prices.append(
                dict(
                    year=year,
                    unit_pico=scenario["unit_pico"],
                    supply=scenario["supply"],
                    rule=scenario["rule"],
                    tags=scenario["tags"],
                    returns=outcomes,
                )
            )
    return prices


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--output", type=Path, help="write all scenario outcomes as JSON")
    args = cli.parse_args()
    rows = study()
    if args.output:
        args.output.write_text(
            json.dumps(rows, separators=(",", ":"), allow_nan=False) + "\n"
        )
    for row in rows:
        if (row["unit_pico"], row["supply"], row["rule"], row["tags"]) == (
            25_000_000_000,
            "dense",
            "hidden",
            "bands_8",
        ):
            print(row["year"])
            for model, terms in row["returns"].items():
                print(
                    model,
                    terms["5"]["net_fee_bth"],
                    terms["5"]["gap_bp"],
                    terms["5"]["parity_probability"],
                    terms["50"]["parity_probability"],
                )
