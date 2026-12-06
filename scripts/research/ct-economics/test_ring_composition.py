"""Independent small-window checks for the economic ring model."""

import json
import math
import unittest
from decimal import Decimal
from fractions import Fraction
from itertools import product
from math import comb

from mixed_change import RETENTION, Signal
from ring_checkout import SizeFloors, checkout, size_charge
from change_reuse import price
from liquid_wallets import baskets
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
    def test_components_cover_drains_and_change(self):
        notes = (1000, 625)
        for invoice, fee, tag, inputs, floor in [
            (975, 25, RETENTION, 1, 25),
            (590, 35, 0, 1, 25),
            (900, 50, RETENTION, 1, 50),
            (550, 54, 0, 1, 50),
            (1565, 60, RETENTION // 2, 2, 50),
            (1050, 54, RETENTION // 2, 2, 50),
        ]:
            paid = Signal(fee, tag, inputs)
            self.assertEqual(size_charge(paid, notes, invoice, 25), floor)

    def test_independent_output_and_two_input_floors(self):
        # With no origin surcharge the recipient can drain exactly one note.
        self.assertEqual(price(1000, 963, 37, 1000, 1000, change_floor=51), (37, 0))
        self.assertIsNone(price(1000, 962, 37, 1000, 1000, change_floor=51))
        self.assertEqual(price(1000, 948, 37, 1000, 1000, change_floor=51), (51, 1))
        # A paired receipt loses coverage exactly when the two-input floor
        # exceeds either the invoice ceiling or the remaining balance.
        notes = next(baskets(100, 50))
        state = ("plain", "plain")
        invoice = max(notes) + 1
        free = checkout(
            invoice, notes, 0, state, "wealth_factors", floors=SizeFloors(0, 0, 0)
        )
        self.assertIsNotNone(free)
        self.assertEqual(free.inputs, 2)
        cap = min(invoice // 10, sum(notes) - invoice) - free.fee
        accepted = checkout(
            invoice, notes, 0, state, "wealth_factors", floors=SizeFloors(0, 0, cap)
        )
        self.assertEqual(accepted.fee, free.fee + cap)
        self.assertIsNone(
            checkout(
                invoice,
                notes,
                0,
                state,
                "wealth_factors",
                floors=SizeFloors(0, 0, cap + 1),
            )
        )

    def test_historical_lookup_price_changes_selected_receipt(self):
        notes = (10000, 10000)
        invoice = 1000
        for older, chosen_tag, charged in [(100, RETENTION, 100), (101, 0, 25)]:
            floors = SizeFloors(10, 25, 50, older)
            paid = checkout(
                invoice, notes, 10, ("plain", "plain"), "single", floors=floors
            )
            self.assertEqual(
                (paid.inputs, paid.old_ppm, paid.fee), (1, chosen_tag, charged)
            )
            self.assertEqual(
                size_charge(paid, notes, invoice, 10, floors=floors), charged
            )

    def test_charge_breakdown_matches_gross_fees(self):
        result = json.loads((DATA / "ct-ring-checkout.json").read_text())
        shares = []
        for case in result["scenarios"] + result["sensitivity"]:
            for year in case["years"]:
                lower, higher = year["fee_bps_of_opening_per_day"]
                size0, origin0 = Decimal(lower["size"]), Decimal(lower["origin"])
                size1, origin1 = Decimal(higher["size"]), Decimal(higher["origin"])
                low, high = size0 + origin0, size1 + origin1
                self.assertGreaterEqual(min(size0, origin0, size1, origin1), 0)
                self.assertAlmostEqual(
                    low / high, Decimal(year["burden_ratio"]), places=7
                )
                self.assertAlmostEqual(
                    50 * (100 * low + 200 * high) / 10_000,
                    Decimal(year["gross_bth_per_100_days"]),
                    places=7,
                )
                if "older_percent" in case and "lag" not in case:
                    self.assertGreater(low, high)
                    shares.append((size0 - size1) / (low - high))
        self.assertEqual(len(shares), 288)
        report = (DATA.parent / "ct-ring-checkout.md").read_text()
        self.assertIn(f"{min(shares):.2%} to {max(shares):.2%}", report)

    def test_same_invoice_comparisons_in_report(self):
        original = json.loads((DATA / "ct-ring-checkout.json").read_bytes())
        scenarios = [s for s in original["scenarios"] if "older_percent" in s]
        report = (DATA.parent / "ct-ring-checkout.md").read_text()
        for i, year in enumerate(original["years"]):
            higher_rate = 0
            for case in scenarios:
                low, high = map(Decimal, case["years"][i]["fee_share_of_settled_value"])
                higher_rate += low > high
            self.assertIn(f"{higher_rate} of {len(scenarios)} in {year}", report)

        matched = json.loads((DATA / "ct-ring-same-invoices.json").read_bytes())
        ratios = [
            Decimal(y["burden_ratio"])
            for row in matched["results"]
            for y in row["years"]
        ]
        self.assertEqual(len(ratios), 36)
        self.assertIn(f"{min(ratios):.2f}× to {max(ratios):.2f}×", report)
        for row in matched["results"]:
            if row["rule"] != "wealth_factors" or row["unit_pico"] != 25_000_000_000:
                continue
            y = row["years"][-1]
            label = row["invoices"].capitalize() + "-balance diary group"
            fields = [label]
            for key in ("coverage", "fee_share_of_settled_value"):
                fields.append(" / ".join(f"{Decimal(v):.2%}" for v in y[key]))
            fields.append(f"{Decimal(y['burden_ratio']):.3f}×")
            for key in ("full", "prior"):
                fields.append(f"{Decimal(row['holdout'][key]):.2%}")
            self.assertIn("| " + " | ".join(fields) + " |", report)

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
