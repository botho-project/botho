"""Independent small-window checks for the economic ring model."""

import json
import math
import unittest
from fractions import Fraction
from itertools import product
from math import comb

from ring_composition import DATA, supplier_receipts, width, window


class RingComposition(unittest.TestCase):
    def test_one_real_and_one_sibling(self):
        self.assertEqual(window(8, 0, 100), (1, 0, 0))
        self.assertEqual(window(9, 0, 100), (0, 1, 0))
        self.assertEqual(window(0, 18, 0), (0, 0, 1))
        self.assertAlmostEqual(window(9, 1, 100)[1], 1 / 20)

    def test_single_output_at_reward_threshold(self):
        self.assertEqual(window(0, 18, 50, outputs=1), (1, 0, 0))
        self.assertEqual(window(0, 19, 50, outputs=1), (0, 0, 1))
        self.assertEqual(window(18, 0, 100, outputs=1), (1, 0, 0))
        self.assertEqual(window(19, 0, 100, outputs=1), (0, 1, 0))

    def test_each_origin_assignment_and_uniform_ring(self):
        for rewards in (0, 2, 6, 20):
            exact = [Fraction(0)] * 3
            for flags in product((0, 1), repeat=9):
                ordinary = 1 + 2 * sum(flags)
                total = ordinary + rewards
                weight = Fraction(1, 3) ** sum(flags) * Fraction(2, 3) ** (
                    9 - sum(flags)
                )
                if total < 19:
                    exact[0] += weight
                else:
                    plain = Fraction(comb(ordinary, 19), comb(total, 19))
                    exact[1] += weight * plain
                    exact[2] += weight * (1 - plain)
            for actual, expected in zip(window(9, rewards, 100 / 3), exact):
                self.assertAlmostEqual(actual, float(expected), places=12)

    def test_offset_count_and_certified_supplier_rings(self):
        self.assertEqual([width(x) + 1 for x in (12, 36, 180, 720)], [1, 3, 19, 73])
        observed = supplier_receipts()
        self.assertEqual(list(observed["reward_counts"].values()), [17, 17])
        for name, cases in observed["draws"].items():
            for case in cases:
                p = case["probabilities"]
                self.assertEqual(sum(map(Fraction, p.values())), 1)
                if case["height"] == 18111:
                    if name == "older_sale":
                        self.assertEqual(p, {"missing": "1"})
                    else:
                        self.assertEqual(set(p), {"16", "17", "18", "19"})

    def test_tiny_tail_and_large_window(self):
        for age in (12, 720):
            for share in (10, 50, 90):
                p = window(1000, width(age) + 1, share)
                self.assertTrue(all(0 <= v <= 1 for v in p))
                self.assertTrue(math.isclose(sum(p), 1, abs_tol=1e-12))


class ReportTables(unittest.TestCase):
    def test_reference_rows(self):
        result = json.loads((DATA / "ct-ring-checkout.json").read_text())
        report = (DATA.parent / "ct-ring-checkout.md").read_text()
        for ring in result["rings"]:
            if ring.get("older_percent") != 50:
                continue
            states = list(map(float, ring["states"]))
            older = sum(states[3:])
            newer = states[1] + states[2] + states[4] + states[5]
            has_reward = (states[2] + states[5]) / newer
            self.assertIn(
                f"| {ring['newer_age']} blocks | {older:.2%} | {newer:.2%} | {has_reward:.2%} |",
                report,
            )
        labels = {
            "single": "Single-origin payments",
            "hidden": "Mixed, hidden weights on measured epoch factors",
            "wealth_curve": "Mixed, apply the calibrated wealth curve after averaging wealth",
            "wealth_factors": "Mixed, apply the same curve to each input before averaging factors",
        }
        matched = set()
        for case in result["scenarios"]:
            if (
                case.get("older_percent"),
                case.get("newer_age"),
                case["unit_pico"],
            ) != (50, 180, 25_000_000_000):
                continue
            latest, heldout = case["years"][-1], case["holdout"]
            low, high = map(float, latest["coverage"])
            burden = float(latest["burden_ratio"])
            score, prior = float(heldout["full"]), float(heldout["prior"])
            matched.add(case["rule"])
            self.assertIn(
                f"| {labels[case['rule']]} | {low:.2%} | {high:.2%} | {burden:.3f}× | {score:.2%} | {prior:.2%} |",
                report,
            )
        self.assertEqual(matched, set(labels))


if __name__ == "__main__":
    unittest.main()
