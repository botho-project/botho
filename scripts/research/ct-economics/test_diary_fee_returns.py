"""Check the finite payout distribution independently of its convolution."""

import itertools
import json
import math
import unittest
from collections import Counter
from fractions import Fraction

from diary_fee_returns import DRAWS, draws_until, evaluate, inventories, one_draw, study


class DiaryReturnsTest(unittest.TestCase):
    def test_published_annual_results(self):
        rows = study()
        self.assertEqual(len(rows), 576)
        by_year = Counter(
            r["year"]
            for r in rows
            if r["returns"]["equal_tickets"]["50"]["gap_bp"] <= 0
        )
        self.assertEqual(by_year, {2023: 192, 2024: 40, 2025: 192})
        (focal,) = (
            r
            for r in rows
            if (r["year"], r["unit_pico"], r["supply"], r["rule"], r["tags"])
            == (2025, 25_000_000_000, "dense", "hidden", "bands_8")
        )
        self.assertAlmostEqual(
            focal["returns"]["equal_tickets"]["50"]["parity_probability"], 0.690189107
        )
        self.assertEqual(
            focal["returns"]["opening_notes"]["50"]["parity_probability"], 0
        )

    def test_every_possible_pair_of_draws(self):
        # Explicitly choose individual tickets twice for two different inventories.
        books = [(2, 1, 3), (1, 3, 1)]
        outcomes = []
        for lower, higher, other in books:
            tickets = [2] * lower + [-1] * higher + [0] * other
            outcomes.append([sum(draw) for draw in itertools.combinations(tickets, 4)])
        frequencies = Counter(map(sum, itertools.product(*outcomes)))
        _, model = draws_until(tuple(books), 2)
        self.assertEqual(frequencies.keys(), model.keys())
        for score, n in frequencies.items():
            self.assertAlmostEqual(n / frequencies.total(), model[score])

    def test_balance_weighted_refunds_preserve_expected_rate_gap(self):
        fees = dict(burden_ratio="1.641000000", gross_fee_per_100_days="6.94")
        no_returns = evaluate(fees, ((0, 0, 12),), 5)
        proportional = evaluate(fees, ((4, 8, 0),), 5)
        self.assertEqual(no_returns["gap_bp"], proportional["gap_bp"])
        self.assertEqual(no_returns["parity_probability"], 0)
        self.assertGreater(proportional["parity_probability"], 0)

    def test_one_ticket_each_cannot_win_parity_on_focal_portfolio(self):
        tickets = inventories(json.loads(DRAWS.read_text())["draws"], "opening_notes")
        fees = dict(burden_ratio="1.641066628", gross_fee_per_100_days="6.935696")
        for n in [5, 50]:
            # Two of the five ticket sets include one eligible ticket per group.
            # Even awarding both opportunities to the lower group falls short.
            best = sum(max(one_draw(*t)) for t in tickets) * n // len(tickets)
            need = math.ceil(
                5
                * n
                * 2
                * (Fraction(fees["burden_ratio"]) - 1)
                / (Fraction(fees["burden_ratio"]) + 2)
            )
            self.assertLess(best, need)
            self.assertEqual(evaluate(fees, tickets, n)["parity_probability"], 0)


if __name__ == "__main__":
    unittest.main()
