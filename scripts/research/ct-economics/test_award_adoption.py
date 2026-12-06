import unittest
from dataclasses import replace
from decimal import Decimal
from fractions import Fraction
from itertools import combinations

from award_adoption import Block, MAX_CANDIDATES, payment_share_needed, replay, winners
from award_fixture import MIN_VALUE
from award_wallet_incidence import allocations, compare
from award_migration import Draw, Inventory
from hashlib import sha256


def empty():
    return Block(0, bytes(32), 0, 0, 0, 0, 0, 0, [], [])


class TestAwardAdoption(unittest.TestCase):
    def test_rotation_cap_and_sampling_without_replacement(self):
        for size in (1, 3, 7, MAX_CANDIDATES + 37):
            tickets = [i * 256 for i in range(size)]
            for start in (0, size - 1, size):
                block = replace(empty(), start=start)
                window = (tickets[start:] + tickets[:start])[:MAX_CANDIDATES]
                expected = []
                for ordinal in range(min(4, size)):
                    digest = sha256(block.seed + ordinal.to_bytes(8, "little")).digest()
                    rank = int.from_bytes(digest[:16], "little") % len(window)
                    expected.append(window.pop(rank))
                self.assertEqual(list(winners(tickets, block)), expected)

    def test_maturity_expiry_dust_and_carry(self):
        blocks = [empty()] * 10002
        blocks[0] = replace(empty(), mint=20, reward=MIN_VALUE, transfers=[[10, 1]])
        for h in (719, 720, 10000, 10001):
            # The tiny reward caps the draw but cannot make a new ticket.
            blocks[h] = replace(empty(), mint=h, reward=7, fees=10)
        result = replay(blocks, 100)
        self.assertEqual(result["total"]["draws"], 2)
        self.assertEqual(result["total"]["mint_pico"], 14)
        self.assertEqual(result["total"]["burn"], 8)
        self.assertEqual(result["closing_pool"], 18)

    def test_award_child_can_pay_after_original_transfer_expires(self):
        inventory = Inventory()
        original = 37 * 256
        inventory.add(0, original, original)
        # At height 720 the only mature ticket is the original. Its award
        # and that block's coinbase can both win after the original expires.
        draw = Draw(bytes(32), 0)
        for height in range(1, 10002):
            payouts = height in (720, 10001)
            counts, _, roots = inventory.distribute(
                height,
                draw,
                100 + height,
                2 * MIN_VALUE if payouts else 0,
                MIN_VALUE if payouts else 0,
                0,
            )
            if height == 720:
                self.assertEqual(counts["old_direct"], MIN_VALUE)
        self.assertEqual(roots, [original])
        self.assertEqual(counts["old_direct"], 0)
        self.assertEqual(counts["old_payments"], MIN_VALUE // 2)
        self.assertNotIn(original, inventory.roots)

    def test_award_bounds_and_parity_against_every_assignment(self):
        private, native = [0, 1, 4, 7], [1, 2, 5, 5]
        pool, calculated = allocations(private, native)
        small_fee, large_fee = 15, 22
        total = small_fee + large_fee
        gap = Fraction(2 * small_fee - large_fee, total)
        counts = compare([(pool, calculated)], total, gap)[
            "parity_seeds_by_private_smaller_count"
        ]
        for k, bounds in enumerate(calculated):
            totals = [
                sum(a) + sum(b)
                for a in combinations(private, k)
                for b in combinations(native, 4 - k)
            ]
            actual = (min(totals), Fraction(sum(totals), len(totals)), max(totals))
            self.assertEqual(actual, bounds)
            for key, award in zip(("least", "mean", "most"), actual, strict=True):
                meets_parity = 2 * (small_fee - award) <= large_fee - (pool - award)
                self.assertEqual(counts[key][k], int(meets_parity))

    def test_household_parity_by_direct_balance(self):
        for small_fee, large_fee, pool in ((5, 6, 4), (3, 2, 1)):
            ratio = Decimal(2 * small_fee) / large_fee
            share = Decimal(pool) / (small_fee + large_fee)
            q = payment_share_needed(ratio, share)
            self.assertAlmostEqual(
                (small_fee - q * pool) / 100, (large_fee - (1 - q) * pool) / 200
            )
        self.assertIsNone(payment_share_needed(Decimal(2), Decimal(0)))


if __name__ == "__main__":
    unittest.main()
