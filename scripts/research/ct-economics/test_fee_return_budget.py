"""Compare the return-budget bounds with direct net-fee accounting."""

from fractions import Fraction as F
from itertools import combinations, product
import unittest

from fee_return_budget import (
    count_accuracy,
    feasible_interval,
    replacement,
    required_budget,
)
from fee_return_cashflow import apportion


class ReturnBudget(unittest.TestCase):
    def test_threshold_matches_direct_fee_debits(self):
        for s, q in product(
            (F(1, 4), F(1, 3), F(7, 16), F(1, 2)), (F(1, 4), F(1, 3), F(1, 2), F(3, 5))
        ):
            threshold = required_budget(s, q)
            if s <= F(1, 3):
                self.assertEqual(threshold, 0)
                continue
            if threshold is None:
                self.assertGreater(2 * (s - q), 1 - s - (1 - q))
                continue
            self.assertEqual(2 * (s - threshold * q), 1 - s - threshold * (1 - q))
            before = threshold - F(1, 10**12)
            self.assertGreater(2 * (s - before * q), 1 - s - before * (1 - q))
            self.assertEqual(required_budget(s, s), 1)

    def test_partial_replacement_and_no_subsidy(self):
        # In each route two of four wallets belong to the smaller group.
        routes = ([1, 3, 4, 8], [2, 3, 6, 7])
        small_awards = [
            F(sum(a) + sum(b), 100)
            for a, b in product(combinations(routes[0], 2), combinations(routes[1], 2))
        ]
        h = F(sum(map(sum, routes)), 100)
        worst = 3 * min(small_awards) - h, max(small_awards), h - min(small_awards)
        network = F(4, 5)
        for s, q in product((F(1, 4), F(2, 5), F(9, 20)), (F(1, 3), F(1, 2), F(4, 5))):
            lo, hi = feasible_interval(s, q, network, worst)
            for x in {F(i, 100) for i in range(101)} | {lo, hi}:
                if not 0 <= x <= 1:
                    continue

                def direct(old):
                    small_net = s - (1 - x) * old - x * network * q
                    large_net = 1 - s - (1 - x) * (h - old) - x * network * (1 - q)
                    return (
                        small_net >= 0 and large_net >= 0 and 2 * small_net <= large_net
                    )

                self.assertEqual(lo <= x <= hi, all(map(direct, small_awards)))
            threshold = replacement(s, q, h, network)
            if threshold is not None and threshold > 0:
                x = threshold
                small_net = s - (1 - x) * h / 2 - x * network * q
                large_net = 1 - s - (1 - x) * h / 2 - x * network * (1 - q)
                self.assertEqual(2 * small_net, large_net)

    def test_held_out_claim_counts(self):
        for n in (1, 7, 30):
            self.assertEqual(count_accuracy((F(0), F(1)), (F(0), F(1)), n), 1)
            self.assertEqual(count_accuracy((F(0), F(1)), (F(1), F(0)), n), 0)
            self.assertEqual(
                count_accuracy((F(2, 3), F(2, 3)), (F(1, 5), F(3, 5)), n), F(1, 2)
            )
        # Check seven independent draws by enumerating sequences directly.
        train, test = (F(3, 8), F(5, 8)), (F(2, 5), F(2, 3))
        score = F(0)
        for seq in product((0, 1), repeat=7):

            def chance(rate):
                probability = F(1)
                for result in seq:
                    probability *= rate if result else 1 - rate
                return probability

            label = int(chance(train[1]) > chance(train[0]))
            score += chance(test[label]) / 2
        self.assertEqual(count_accuracy(train, test, 7), score)

    def test_rounding_conserves_each_budget(self):
        for pool in (0, 1, 7, 8, 10**14 + 7):
            for weights in ([1, 1, 1], [0, 3, 11], [1, 7, 41]):
                awards = apportion(pool, weights)
                self.assertEqual(sum(awards), pool)
                for amt, w in zip(awards, weights, strict=True):
                    self.assertLess(abs(amt - F(pool * w, sum(weights))), 1)
        self.assertEqual(apportion(2, [1, 1, 1]), [1, 1, 0])
        for pool, weights in ((1, [0]), (1, [1, -1]), (-1, [1])):
            with self.assertRaises(ValueError):
                apportion(pool, weights)


if __name__ == "__main__":
    unittest.main()
