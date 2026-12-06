"""Check the optional-purchase model against explicit daily outcomes."""

import unittest
from fractions import Fraction as F
from itertools import product

from payment_surveys import qualifying_tail
from diary_incidence import assignment, background_bounds, incidence, observer, prices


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

    def test_count_tail_matches_enumerated_opportunities(self):
        for n in (0, 1, 3, 5, 8):
            for pct in (1, 10, 100):
                p = F(pct, 100)
                for cap in (0, 2, 4):
                    expected = sum(
                        p ** sum(outcome) * (1 - p) ** (n - sum(outcome))
                        for outcome in product((0, 1), repeat=n)
                        if sum(outcome) > cap
                    )
                    self.assertEqual(F(qualifying_tail(n, pct, cap)), expected)

    def test_random_checkout_has_an_activity_weighted_prior(self):
        activity = (F(1, 2), F(1))
        self.assertEqual(observer(activity, F(1, 2), True), (F(2, 3), F(2, 3)))
        self.assertEqual(observer(activity, F(9, 10), False), (F(2, 3), F(2, 3)))
        self.assertEqual(observer(activity, F(9, 10), True), (F(2, 3), F(9, 10)))

    def test_selective_spending_against_counted_buyer_days(self):
        # Every arrangement in this 24-pair market can be enumerated. One
        # basket costs 1 and the other costs 4. Eighteen of each group shop.
        possible, certain, accuracies = [], [], []
        for aligned in range(12, 25):
            outcomes = []
            for x, y in product(range(19), repeat=2):
                if max(x, y) > aligned or max(18 - x, 18 - y) > 24 - aligned:
                    continue
                low_fees = x + 4 * (18 - x)
                high_fees = (18 - y) + 4 * y
                fair = 2 * low_fees <= high_fees
                outcomes.append(fair)
                if fair:
                    accuracies.append(F(max(x, 18 - y) + max(18 - x, y), 36))
            if any(outcomes):
                possible.append(F(aligned, 24))
            if all(outcomes):
                certain.append(F(aligned, 24))
        cost = ((1, 4), (0, 0), True)
        self.assertEqual(
            background_bounds(cost, (F(3, 4), F(3, 4)), F(2)),
            (min(possible), min(certain), min(accuracies)),
        )


if __name__ == "__main__":
    unittest.main()
