import itertools
import unittest

from checkout_sizes import Offer
from invoice_access import Band
from shopping_day import spend_day


class ShoppingDayControls(unittest.TestCase):
    def setUp(self):
        self.menu = [
            Offer(Band(1, 10, 1), "older"),
            Offer(Band(5, 20, 2), "newer"),
            Offer(Band(1, 30, 3), "mixed"),
        ]

    def test_rejected_purchase_preserves_both_inputs(self):
        fresh, paid, bound = spend_day(self.menu, [100, 10, 20], 10)
        self.assertEqual(fresh, paid)
        self.assertEqual(
            [o.origin if o else None for o in paid], [None, "older", "newer"]
        )
        self.assertEqual(bound, 2)

    def test_spending_both_receipts_once_removes_them_for_the_day(self):
        fresh, paid, bound = spend_day(self.menu, [30, 10, 20], 10)
        self.assertEqual(sum(bool(o) for o in fresh), 3)
        self.assertEqual([o.origin if o else None for o in paid], ["mixed", None, None])
        self.assertEqual(bound, 2)
        fresh, paid, _ = spend_day(self.menu, [20, 20], 10)
        self.assertEqual(sum(bool(o) for o in fresh), 2)
        self.assertEqual(sum(bool(o) for o in paid), 1)

    def test_planning_ceiling_matches_independent_matching(self):
        # One payment can take either or both inputs. Two require distinct
        # invoices and opposite single-receipt assignments.
        for prices in itertools.product([0, 5, 10, 20, 30, 31], repeat=3):
            eligible = [
                {
                    o.origin
                    for o in self.menu
                    if o.band.low <= price <= o.band.high and o.band.fee * 10 <= price
                }
                for price in prices
            ]
            distinct = any(
                i != j and "older" in a and "newer" in b
                for i, a in enumerate(eligible)
                for j, b in enumerate(eligible)
            )
            expected = 2 if distinct else int(any(eligible))
            self.assertEqual(spend_day(self.menu, prices, 10)[2], expected)


if __name__ == "__main__":
    unittest.main()
