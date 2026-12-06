import json
import unittest
from collections import Counter
from fractions import Fraction
from itertools import combinations, product

from change_reuse import Day
from checkout_sizes import BTH, D
from second_checkout import (
    EVIDENCE,
    credit_budget,
    inventory,
    outcomes,
    payment_only,
    ring_mix,
)
from second_checkout_traffic import chance, enough, minimum_share, opportunities


class SecondCheckout(unittest.TestCase):
    def test_payment_sibling_is_a_decoy_and_the_real_is_excluded(self):
        # Enumerate the native member count in every possible one-input ring.
        for native in range(4):
            other = [0] * 20 + [1] * native
            sets = list(combinations(other, 19))
            expected = sum(not any(s) for s in sets) / len(sets)
            self.assertAlmostEqual(payment_only(len(other) + 1, 21), expected)

    def test_closed_stock_and_early_activity(self):
        birth, last, history = inventory(json.loads(EVIDENCE.read_bytes()))
        self.assertEqual(ring_mix(birth, last, history, 2039), (0, 0))
        self.assertEqual(ring_mix(birth, last, history, 2040), (0, 1 / 205))
        for per_block, first, numerator, denominator in [
            (1, 100, 3, 11),
            (2, 60, 3, 7),
        ]:
            receipts = history + [
                birth + i for i in range(1, 11) for _ in range(2 * per_block)
            ]
            self.assertEqual(ring_mix(birth, last, receipts, first - 1), (0, 0))
            self.assertEqual(
                ring_mix(birth, last, receipts, first), (numerator / denominator, 0)
            )
            self.assertEqual(ring_mix(birth, last, receipts, 9), (0, 0))

    def test_funding_probability_over_all_cyclic_traffic_starts(self):
        # Real and sibling at the birth. At age 20 examine all three offsets and
        # all three trace phases, then enumerate every traffic assignment.
        birth, trace = 40, [2, 0, 3]
        # Add sixteen existing mature payments, so only one matching transfer is needed.
        payments = [birth] * 18
        samples = opportunities(birth, 0, payments, 20, trace)
        self.assertEqual(samples.total(), 9)
        brute = Fraction()
        for phase, length in product(range(3), range(3)):
            n = sum(trace[(phase + i) % 3] for i in range(length))
            brute += sum(
                any(bits) for bits in product((False, True), repeat=n)
            ) / Fraction(2**n)
        self.assertAlmostEqual(chance(samples, 5000), float(brute / 9))
        self.assertEqual(enough(2, 2, 5000), 0.25)
        self.assertEqual(minimum_share(Counter({(1, 1): 1}), 0.5), 5000)
        self.assertIsNone(minimum_share(Counter({(0, 1): 1}), 0.5))

    def test_one_billed_pair_and_equal_credit(self):
        day = Day("synthetic", 0, D(1), [(0, 25 * BTH), (10, 25 * BTH)])
        first, sig = outcomes([day], {10: (0, 0)}, (4981, 4781), False, False, 0)
        self.assertEqual(first["first_share"], "1.000000000")
        self.assertEqual(first["common_two_purchase_share"], "0.000000000")
        self.assertEqual(sig, [{}, {}])
        funded, _ = outcomes([day], {10: (0, 1)}, (4981, 4781), False, True, 0)
        self.assertEqual(funded["equal_credit_per_wallet_bth"], "1.000000000")
        self.assertEqual(funded["small_common_fee_bps"], "141.231686042")
        self.assertEqual(credit_budget([2 * BTH, BTH], 0), ("", "", ""))
        self.assertEqual(
            credit_budget([BTH, 2 * BTH], BTH)[1:], ("0.000000000", "0.000000000")
        )


if __name__ == "__main__":
    unittest.main()
