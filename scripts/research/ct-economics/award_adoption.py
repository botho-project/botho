"""Replay ranked native tickets while varying which payments deliver CT receipts."""

import argparse
from bisect import bisect_left, insort
from collections import Counter, defaultdict
from dataclasses import dataclass
from decimal import Decimal
import gzip
import hashlib
import json
from pathlib import Path

from award_fixture import MIN_VALUE
from award_table import table, reference_table

DATA = Path(__file__).resolve().parents[3] / "docs/research/generated"
FIXTURE = DATA / "ct-award-tickets.jsonl.gz"
RESULTS = DATA / "ct-award-adoption.json"
MATURITY = 720
WINDOW = 10_000
MAX_CANDIDATES = 10_000
BASE_FEE = 250_000_000_000
SWITCH = 3887
SEEDS = range(32)


@dataclass(frozen=True)
class Block:
    mint: int
    seed: bytes
    start: int
    reward: int
    emission: int
    fees: int
    burn: int
    paid: int
    transfers: list
    awards: list


def load_trace(path):
    blocks = []
    with gzip.open(path, "rt") as src:
        for line in src:
            mint, seed, start, *rest = json.loads(line)
            blocks.append(Block(mint, bytes.fromhex(seed), start, *rest))
    return blocks


def adoption_bucket(rank, salt):
    key = salt.to_bytes(4, "little") + rank.to_bytes(4, "little")
    sample = hashlib.sha256(b"botho/award-adoption/v1" + key).digest()[:8]
    return int.from_bytes(sample, "little") * 100 // (1 << 64)


def winners(eligible, block):
    size = min(len(eligible), MAX_CANDIDATES)
    start = bisect_left(eligible, block.start * 256)
    used = []
    for ordinal in range(min(4, size)):
        digest = hashlib.sha256(block.seed + ordinal.to_bytes(8, "little")).digest()
        index = int.from_bytes(digest[:16], "little") % (size - ordinal)
        for earlier in used:
            if earlier <= index:
                index += 1
        insort(used, index)
        yield eligible[(start + index) % len(eligible)]


def replay(blocks, percent, salt=0, switch=0, *, confidential=None, on_award=None):
    """Use either transaction-level adoption or an explicit routing decision."""
    assert (percent is None) == (confidential is not None)
    pending = defaultdict(list)
    eligible = []
    # A ticket keeps its family's original source, including awards on awards.
    family = {}
    linked_payments = set()
    mature_native_payments = 0
    mature_original_payments = 0
    total = Counter()
    after = Counter()
    last = Counter()
    carry = 0
    for height, block in enumerate(blocks):
        if height > WINDOW:
            for ticket in pending.pop(height - WINDOW - 1, []):
                eligible.pop(bisect_left(eligible, ticket))
        for ticket in pending.get(height - MATURITY, ()):
            insort(eligible, ticket)
        nominal = block.fees * 800 // 1000
        burn = block.fees - nominal
        carry += nominal + block.emission
        cap = min(MAX_CANDIDATES, len(eligible)) * BASE_FEE
        payout = min(carry, cap, block.reward)
        actual = list(winners(eligible, block)) if payout else []
        carry -= payout
        accounting = Counter(
            fees=block.fees,
            burn=burn,
            emission=block.emission,
            payout=payout,
            draws=int(bool(actual)),
            awards=len(actual),
        )
        if percent == 0:
            assert burn == block.burn and payout == block.paid, (
                height,
                "allocation",
                payout,
                block.paid,
            )
        events = []
        for i, ticket in enumerate(actual):
            amount, dust = divmod(payout, len(actual))
            if i == len(actual) - 1:
                amount += dust
            root, root_id, depth = family[ticket]
            if root == "payment":
                linked_payments.add(root_id)
            accounting[root + "_pico"] += amount
            accounting[root + "_count"] += 1
            if depth:
                accounting["nested_count"] += 1
                accounting["nested_pico"] += amount
            events.append([ticket, amount])
            award = block.mint * 256 + i + 1
            if on_award is not None:
                on_award(height, award, root_id, amount)
            if amount >= MIN_VALUE:
                pending[height].append(award)
                family[award] = (root, root_id, depth + 1)
        if percent == 0:
            assert events == block.awards, (height, "winners", events, block.awards)
        if block.reward - block.emission >= MIN_VALUE:
            mint = block.mint * 256
            pending[height].append(mint)
            family[mint] = ("mint", mint, 0)
        for rank, mask in block.transfers:
            accounting["payments"] += 1
            matures = height + MATURITY < len(blocks)
            if matures:
                mature_original_payments += mask.bit_count()
            if height >= switch and (
                confidential(rank)
                if confidential is not None
                else adoption_bucket(rank, salt) < percent
            ):
                accounting["ct_payments"] += 1
                continue
            if matures:
                mature_native_payments += mask.bit_count()
            for index in range(mask.bit_length()):
                if mask & (1 << index):
                    ticket = rank * 256 + index
                    pending[height].append(ticket)
                    family[ticket] = ("payment", ticket, 0)
        total.update(accounting)
        if height >= SWITCH:
            after.update(accounting)
        if height >= len(blocks) - MATURITY:
            last.update(accounting)
    assert total["payout"] + total["burn"] + carry == total["emission"] + total["fees"]
    assert total["payout"] == total["payment_pico"] + total["mint_pico"]
    assert len(linked_payments) <= mature_native_payments <= mature_original_payments
    return dict(
        linked_payment_outputs=len(linked_payments),
        original_payment_outputs_mature=mature_original_payments,
        native_payment_outputs_mature=mature_native_payments,
        percent=percent,
        salt=salt,
        switch=switch,
        total=dict(total),
        after_switch=dict(after),
        last_720=dict(last),
        closing_pool=carry,
    )


def payment_share_needed(ratio, pool):
    """Two equal-sized groups with balances 1 and 2, both sharing the whole pool.

    ratio = smaller/larger gross fee per unit of opening balance.
    pool = total payment-root awards divided by the groups' combined gross fees.
    """
    gap = 2 * (ratio - 1) / (ratio + 2)  # (2 F_small - F_large) / combined F
    return (1 + gap / pool) / 3 if pool else None


def return_share(totals):
    return Decimal(totals.get("payment_pico", 0)) / totals["fees"]


def parity(totals, ratios):
    pool = return_share(totals)
    valid = [payment_share_needed(r, pool) for r in ratios] if pool else []
    return {
        "possible": sum(q <= 1 for q in valid),
        "at_equal_shares": sum(q <= Decimal("0.5") for q in valid),
        "min_share": f"{min(valid):.8f}" if valid else None,
        "max_share": f"{max(valid):.8f}" if valid else None,
    }


def gross_ratio(year):
    small, large = [
        sum(map(Decimal, pair.values())) for pair in year["fee_bps_of_opening_per_day"]
    ]
    return small / large


def reference_cases(annual, runs):
    cases = []
    for scenario in annual["results"]:
        if scenario["unit_pico"] != 25_000_000_000:
            continue
        year = scenario["years"][annual["years"].index(2025)]
        case = dict(
            invoices=scenario["invoices"],
            rule=scenario["rule"],
            coverage=year["coverage"],
            classifier=scenario["holdout"]["fee_tags"],
        )
        for period in ("total", "last_720"):
            shares = [
                payment_share_needed(gross_ratio(year), return_share(r[period]))
                for r in runs
                if r["percent"] == 90
            ]
            case[period] = [f"{min(shares):.8f}", f"{max(shares):.8f}"]
        cases.append(case)
    return cases


def study(blocks):
    annual = json.loads((DATA / "ct-ring-same-invoices.json").read_bytes())
    # Reconstruct gross rates from the two fee components on each checkout path.
    ratios = [
        gross_ratio(year)
        for scenario in annual["results"]
        for year in scenario["years"]
    ]
    assert len(ratios) == 36 and min(ratios) > 1
    rows = []
    for pct in (0, 25, 50, 75, 90, 100):
        for salt in SEEDS if 0 < pct < 100 else [0]:
            row = replay(blocks, pct, salt)
            for period in ("total", "last_720"):
                row["parity_" + period] = parity(row[period], ratios)
            rows.append(row)
    base = rows[0]["total"]
    assert (base["payments"], base["awards"], base["draws"], base["payout"]) == (
        22_411,
        25_326,
        6333,
        6_173_464_438_113,
    )
    assert (base["mint_count"], base["payment_count"], base["nested_count"]) == (
        5263,
        20063,
        5930,
    )
    assert (base["mint_pico"], base["payment_pico"]) == (
        3_031_704_438_113,
        3_141_760_000_000,
    )
    assert rows[-1]["total"].get("payment_pico", 0) == 0
    return dict(
        runs=rows,
        halfway=replay(blocks, 100, switch=SWITCH),
        reference_2025=reference_cases(annual, rows),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", type=Path, default=FIXTURE)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path)
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    results = study(load_trace(args.fixture))
    data = json.dumps(results, indent=2, sort_keys=True) + "\n"
    if args.check:
        if data != RESULTS.read_text():
            raise SystemExit("Award adoption results differ")
        report = (DATA.parent / "ct-award-adoption.md").read_text()
        if any(
            "\n" + t + "\n" not in report
            for t in (table(results), reference_table(results))
        ):
            raise SystemExit("Published award table differs")
    else:
        args.output.write_text(data)


if __name__ == "__main__":
    main()
