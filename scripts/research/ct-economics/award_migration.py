"""Project the lifetime of November payment families under two continuation policies."""

import argparse
from bisect import bisect_left, insort
from collections import Counter, defaultdict
from copy import deepcopy
import hashlib
import json
from struct import iter_unpack
from typing import NamedTuple

from award_adoption import (
    BASE_FEE,
    DATA,
    FIXTURE,
    MATURITY,
    MAX_CANDIDATES,
    WINDOW,
    load_trace,
    winners,
)
from award_fixture import MIN_VALUE, offset
from award_table import span

PREFIXES = DATA / "ct-award-key-prefixes.bin"
RESULTS = DATA / "ct-award-migration.json"
MINING = -1
NEW_PAYMENT = -2
PERIODS = 3
SEEDS = 4


class Draw(NamedTuple):
    seed: bytes
    start: int


class Inventory:
    """Track ticket age and the first transfer or mining reward in its family."""

    def __init__(self):
        self.by_height = defaultdict(list)
        self.eligible = []
        self.roots = {}
        self.reserve = 0

    def add(self, height, ticket, root):
        assert ticket not in self.roots
        self.by_height[height].append(ticket)
        self.roots[ticket] = root

    def distribute(self, height, draw, mint, fees, reward, emission):
        active = self.eligible
        for ticket in self.by_height.pop(height - WINDOW - 1, ()):
            pos = bisect_left(active, ticket)
            assert active[pos] == ticket
            active.pop(pos)
            del self.roots[ticket]
        for ticket in self.by_height.get(height - MATURITY, ()):
            insort(active, ticket)

        pool = fees * 800 // 1000
        self.reserve += pool + emission
        payout = min(self.reserve, min(len(active), MAX_CANDIDATES) * BASE_FEE, reward)
        selected = list(winners(active, draw)) if payout else []
        self.reserve -= payout
        counts = Counter(fees=fees, payout=payout, burn=fees - pool, emission=emission)
        awards, old_roots = [], []
        for ordinal, ticket in enumerate(selected, 1):
            amount, dust = divmod(payout, len(selected))
            if ordinal == len(selected):
                amount += dust
            root = self.roots[ticket]
            if root == MINING:
                counts["mining"] += amount
            elif root == NEW_PAYMENT:
                counts["new_payments"] += amount
            else:
                counts["old_payments"] += amount
                old_roots.append(root)
                if ticket == root:
                    counts["old_direct"] += amount
            if amount >= MIN_VALUE:
                self.add(height, mint * 256 + ordinal, root)
            awards.append((ticket, amount))
        if reward - emission >= MIN_VALUE:
            self.add(height, mint * 256, MINING)
        return counts, awards, old_roots

    def add_transfer(self, height, prefix, mask, historic):
        for i in range(mask.bit_length()):
            if mask & (1 << i):
                ticket = prefix * 256 + i
                self.add(height, ticket, ticket if historic else NEW_PAYMENT)


def opening(blocks, prefixes):
    """Reprice all archived draws using the actual first eight bytes of each key."""
    inventory = Inventory()
    known = set(prefixes)
    assert len(prefixes) == len(known) and prefixes == sorted(known)
    totals = Counter()
    for height, block in enumerate(blocks):
        start = int.from_bytes(offset(block.seed, height)[:8], "big")
        assert start not in known and bisect_left(prefixes, start) == block.start
        accounting, awards, _ = inventory.distribute(
            height,
            Draw(block.seed, start),
            prefixes[block.mint],
            block.fees,
            block.reward,
            block.emission,
        )
        original = [
            (prefixes[ticket // 256] * 256 + ticket % 256, amount)
            for ticket, amount in block.awards
        ]
        assert awards == original and accounting["payout"] == block.paid
        assert accounting["burn"] == block.burn
        for rank, mask in block.transfers:
            inventory.add_transfer(height, prefixes[rank], mask, historic=True)
        totals.update(accounting)
    assert inventory.reserve == 0
    assert (totals["old_payments"], totals["mining"]) == (
        3_141_760_000_000,
        3_031_704_438_113,
    )
    return inventory


def continuation(initial, blocks, prefixes, salt):
    arms = [deepcopy(initial), deepcopy(initial)]
    known = set(prefixes)
    past = len(blocks)
    tape = blocks[past // 2 + 1 :]
    phase = salt * len(tape) // SEEDS
    results = []
    for period in range(PERIODS):
        opening_reserves = [arm.reserve for arm in arms]
        accounts = [Counter(), Counter()]
        linked = [set(), set()]
        for step in range(WINDOW):
            age = WINDOW * period + step
            height = past + age
            block = tape[(phase + age) % len(tape)]
            run = (
                b"botho/award-migration/v1"
                + bytes([salt])
                + height.to_bytes(8, "little")
            )
            seed = hashlib.sha256(b"draw" + run).digest()
            start = int.from_bytes(offset(seed, height)[:8], "big")
            assert start not in known

            def new_prefix(ordinal):
                data = b"output" + run + ordinal.to_bytes(4, "little")
                key = int.from_bytes(hashlib.sha256(data).digest()[:8], "big")
                assert key not in known
                known.add(key)
                return key

            mint = new_prefix(0)
            for index, wallet in enumerate(arms):
                counts, _, roots = wallet.distribute(
                    height,
                    Draw(seed, start),
                    mint,
                    block.fees,
                    block.reward,
                    block.emission,
                )
                accounts[index].update(counts)
                linked[index].update(roots)
            for i, (_, mask) in enumerate(block.transfers, 1):
                arms[0].add_transfer(height, new_prefix(i), mask, historic=False)
        for i, mode in enumerate(("native", "confidential")):
            ledger = accounts[i]
            assert opening_reserves[i] + ledger["fees"] + ledger["emission"] == (
                ledger["payout"] + ledger["burn"] + arms[i].reserve
            )
            assert (
                ledger["old_payments"] + ledger["new_payments"] + ledger["mining"]
                == ledger["payout"]
            )
            # The last original payment was born at past-1. Period two starts at past+WINDOW.
            if period:
                assert ledger["old_direct"] == 0
            if i:
                assert ledger["new_payments"] == 0
            results.append(
                dict(
                    salt=salt,
                    phase=phase,
                    window=period + 1,
                    mode=mode,
                    **ledger,
                    old_roots_paid=len(linked[i]),
                    reserve=arms[i].reserve,
                )
            )
    return results


def table(results):
    lines = [
        "| Blocks after the switch | Old payment families, native payments continue | Old payment families, all new payments confidential | Direct awards to old payment outputs, all new payments confidential | Distinct old payment outputs whose families win, confidential case |",
        "|---:|---:|---:|---:|---:|",
    ]

    for period in range(1, PERIODS + 1):
        rows = [r for r in results if r["window"] == period]

        def share(mode, field):
            return span(
                [
                    100 * r.get(field, 0) / r["payout"]
                    for r in rows
                    if r["mode"] == mode
                ],
                1,
            )

        roots = span([r["old_roots_paid"] for r in rows if r["mode"] == "confidential"])
        lines.append(
            f"| {(period - 1) * WINDOW + 1:,}–{period * WINDOW:,} | {share('native', 'old_payments')}% | "
            f"{share('confidential', 'old_payments')}% | {share('confidential', 'old_direct')}% | {roots} |"
        )
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--output", action="store_true")
    args = parser.parse_args()
    blocks = load_trace(FIXTURE)
    prefixes = [x for (x,) in iter_unpack(">Q", PREFIXES.read_bytes())]
    initial = opening(blocks, prefixes)
    result = [
        r
        for salt in range(SEEDS)
        for r in continuation(initial, blocks, prefixes, salt)
    ]
    data = json.dumps(result, indent=2, sort_keys=True) + "\n"
    if args.check:
        assert data == RESULTS.read_text()
        assert (
            "\n" + table(result) + "\n"
            in (DATA.parent / "ct-award-adoption.md").read_text()
        )
    else:
        RESULTS.write_text(data)


if __name__ == "__main__":
    main()
