import csv
from fractions import Fraction as F
from itertools import product
import unittest

from fee_return_budget import SETTINGS, feasible_interval
from return_participation import (
    allowed,
    count_distribution,
    count_score,
    margins,
    study,
)


class Delivery(unittest.TestCase):
    def test_incidence_matches_each_wallet_assignment(self):
        s, q, budget = F(43, 100), F(51, 100), F(4, 5)
        awards = [(F(1, 10), F(1, 5)), (F(7, 50), F(1, 10))]
        worst = (
            min(2 * a - b for a, b in awards),
            max(a for a, b in awards),
            max(b for a, b in awards),
        )
        for small, large in product((F(0), F(9, 10), F(1)), repeat=2):
            lo, hi = allowed(
                [margins(s, q, budget, worst, r, small, large) for r in (0, 1)]
            )
            if small == large == 1:
                self.assertEqual((lo, hi), feasible_interval(s, q, budget, worst))
            for r in {F(i, 50) for i in range(51)} | {lo, hi}:
                if not 0 <= r <= 1:
                    continue
                received_small = r * budget * q * small
                received_large = r * budget * (1 - q) * large
                reserve = r * budget * (q * (1 - small) + (1 - q) * (1 - large))
                self.assertEqual(
                    budget, (1 - r) * budget + received_small + received_large + reserve
                )
                direct = []
                for a, b in awards:
                    net_small = s - (1 - r) * a - received_small
                    net_large = 1 - s - (1 - r) * b - received_large
                    direct.append(0 <= 2 * net_small <= net_large)
                self.assertEqual(lo <= r <= hi, all(direct))

    def test_count_models_match_direct_enumeration(self):
        c, p, n = F(3, 4), F(2, 3), 4
        for persistent in (False, True):
            actual = [F(0)] * (n + 1)
            for purchases in product((0, 1), repeat=n):
                probability = c ** sum(purchases) * (1 - c) ** (n - sum(purchases))
                for choices in product((0, 1), repeat=1 if persistent else n):
                    weight = p ** sum(choices) * (1 - p) ** (
                        len(choices) - sum(choices)
                    )
                    paid = choices * n if persistent else choices
                    actual[
                        sum(a * b for a, b in zip(purchases, paid, strict=True))
                    ] += weight * probability
            self.assertEqual(actual, count_distribution(c, p, persistent, n))
            self.assertEqual(sum(actual), 1)
            self.assertEqual(sum(i * x for i, x in enumerate(actual)), n * c * p)
            self.assertEqual(
                count_score((c, c), (c, c), (p, p), persistent, n), F(1, 2)
            )

    def test_full_delivery_reproduces_all_previous_fixed_prices(self):
        with SETTINGS.open() as src:
            original = {
                (r["rule"], r["schedule"], r["unit_pico"]): r
                for r in csv.DictReader(src)
                if r["policy"] == "purchase"
            }
        rows, thresholds = study()
        self.assertEqual(len(rows), 64)
        self.assertEqual(len(thresholds), 32)
        for r in rows:
            if r["small_delivery"] == r["large_delivery"] == "1.000000000":
                old = original.pop((r["rule"], r["schedule"], str(r["unit_pico"])))
                self.assertEqual(str(r["feasible"]), old["feasible"])
                self.assertEqual(
                    r["min_award_fraction"], old["min_award_fraction_to_replace"]
                )
                self.assertEqual(
                    r["max_award_fraction"], old["max_award_fraction_to_replace"]
                )
                for key in (
                    "worst_independent_count_balanced",
                    "worst_persistent_count_balanced",
                ):
                    self.assertEqual(r[key], old["worst_claim_count_30_balanced_2025"])
        self.assertFalse(original)


if __name__ == "__main__":
    unittest.main()
