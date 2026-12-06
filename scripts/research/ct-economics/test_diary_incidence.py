"""Check the optional-purchase model against explicit daily outcomes."""

import unittest
from fractions import Fraction as F
from itertools import product

from diary_incidence import assignment, incidence, observer, prices


class DiaryIncidence(unittest.TestCase):
    def test_optional_checkouts_and_common_awards(self):
        activity = (F(7, 10), F(4, 5))
        for cost in prices().values():
            gross, returns, _ = cost
            for aligned in (True, False):
                order = (0, 1) if aligned else (1, 0)
                total = [F(0), F(0)]
                for buying in product((False, True), repeat=2):
                    p = (activity[0] if buying[0] else 1 - activity[0]) * (
                        activity[1] if buying[1] else 1 - activity[1]
                    )
                    rebate = sum(returns[j] for i, j in enumerate(order) if buying[i])
                    for i, j in enumerate(order):
                        total[i] += p * ((gross[j] if buying[i] else 0) - rebate)
                self.assertEqual(tuple(total), assignment(cost, activity, aligned))
            threshold, _ = incidence(cost, activity, F(2))
            reverse, straight = (assignment(cost, activity, a) for a in (False, True))
            for i in range(50, 101):
                q = F(i, 100)
                x, y = ((1 - q) * a + q * b for a, b in zip(reverse, straight))
                self.assertEqual(2 * x <= y, threshold is not None and q >= threshold)

    def test_random_checkout_has_an_activity_weighted_prior(self):
        activity = (F(1, 2), F(1))
        self.assertEqual(observer(activity, F(1, 2), True), (F(2, 3), F(2, 3)))
        self.assertEqual(observer(activity, F(9, 10), False), (F(2, 3), F(2, 3)))
        self.assertEqual(observer(activity, F(9, 10), True), (F(2, 3), F(9, 10)))


if __name__ == "__main__":
    unittest.main()
