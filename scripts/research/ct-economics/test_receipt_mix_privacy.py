from fractions import Fraction as F
import unittest

from receipt_mix_privacy import BTH, analyze, equal_credit, reprice


class ReceiptMixPrivacy(unittest.TestCase):
    def test_public_price_sensitivities(self):
        size = BTH // 2
        origin = 4 * BTH + 3 * BTH // 4
        options = reprice(1, size + origin)
        self.assertEqual(options[0], (1, size + origin // 4))
        self.assertEqual(
            [fee - size for n, fee in options[1:-1]],
            [origin, 9 * BTH // 2, 4 * BTH, 4 * BTH, 4 * BTH, 0],
        )
        self.assertEqual(options[-1], (1, size))
        self.assertEqual(set(reprice(3, 3 * BTH // 4)), {(3, 3 * BTH // 4)})

    def test_common_checkout_costs_and_visibility(self):
        # The wealthier account can fund one additional offer. Only the common
        # offer enters the fee and equal-credit results.
        cells = {("flat", 1, seed): ((1, BTH), (1, BTH)) for seed in (0, 1)}
        cells.update({("flat", 2, seed): (None, (2, 2 * BTH)) for seed in (0, 1)})
        r = analyze(cells, F(4, 5))
        self.assertEqual(
            (r["small_completed"], r["large_completed"], r["common_paid"]), (2, 4, 2)
        )
        self.assertEqual(r["identical_signals_on_common"], 2)
        self.assertEqual(F(r["exact_balanced_accuracy"]), F(3, 4))
        self.assertEqual(F(r["nearest_balanced_accuracy"]), F(3, 4))
        self.assertEqual(F(r["common_mean_large_fee_bth"]), 1)
        self.assertEqual(F(r["fraction_of_common_fees_needed"]), 1)
        self.assertEqual(r["within_matched_awards"], 0)
        self.assertEqual(equal_credit(F(1), F(10)), 0)
        self.assertEqual(equal_credit(F(1), F(4)), F(2, 3))
        self.assertIsNone(equal_credit(F(2), F(1)))


if __name__ == "__main__":
    unittest.main()
