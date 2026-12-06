import csv
import json
import unittest
from collections import Counter

from checkout_sizes import DATA, D
from change_reuse import market
from invoice_access import BTH, UNIT
from mixed_change import BANDS, RETENTION, SUPPLY, Signal, mixed_quote, trajectory
from mixed_change_study import Portfolio, interval, observer


class MixedPayments(unittest.TestCase):
    def test_output_bands_use_the_hidden_fraction_before_rounding(self):
        for tag, n in BANDS.items():
            # Test immediately below, at, and above each internal boundary.
            for i in range(1, n):
                for delta in (-1, 0, 1):
                    total = n * BTH
                    a = i * BTH + delta
                    q = mixed_quote(a, total - a, 4781, 2688, UNIT, "hidden", tag)
                    expected = i - (delta < 0)
                    self.assertEqual(
                        q.older_ppm, RETENTION * (2 * expected + 1) // (2 * n)
                    )
                    self.assertLessEqual(
                        abs(q.older_ppm - RETENTION * a // total),
                        (RETENTION + 2 * n - 1) // (2 * n),
                    )
                    self.assertEqual(q.disclosure, ())

    def test_control_arms_reproduce_single_origin_and_frozen_change_studies(self):
        def rows(filename):
            return json.loads((DATA / filename).read_bytes())["scenarios"]

        single = {
            (r["unit_pico"], r["wait"], r["year"]): r["assignments"]["50"]
            for r in rows("ct-change-reuse.json")
            if r["newer_change_reward"]
        }
        closed = {
            (r["unit_pico"], r["rule"], r["year"]): r["assignments"]["50"]
            for r in rows("ct-shopping-day.json")
        }
        checked = 0
        for r in rows("ct-mixed-change.json"):
            for year, result in zip(
                (2023, 2024, 2025), r["independent"]["years"], strict=True
            ):
                prior = []
                if r["rule"] == "single":
                    prior.append(single[r["unit_pico"], r["supply"], year])
                if (
                    r["supply"] == "closed"
                    and r["tags"] == "equal_tags"
                    and r["rule"] in ("single", "hidden", "maximum")
                ):
                    prior.append(closed[r["unit_pico"], r["rule"], year])
                for comparison in prior:
                    self.assertEqual(result["burden_ratio"], comparison["burden_ratio"])
                    self.assertEqual(
                        result["coverage"],
                        [comparison[k + "_paid_share"] for k in ("lower", "higher")],
                    )
                    checked += 1
        self.assertEqual(checked, 45)

    def test_reference_prices_agree_on_both_output_policies(self):
        with (DATA / "ct-mixed-invoice-prices.csv").open() as stream:
            for row in csv.DictReader(stream):
                if row["output_policy"] not in ("equal_tags", "proportional"):
                    continue
                rule = "wealth_curve" if row["rule"] == "curve_proxy" else row["rule"]
                q = mixed_quote(
                    int(row["old_pico"]),
                    int(row["new_pico"]),
                    int(row["old_factor"]),
                    int(row["new_factor"]),
                    UNIT,
                    rule,
                    row["output_policy"],
                )
                self.assertEqual(
                    (q.older_ppm, q.fee),
                    (int(row["old_ppm"]), int(row["input_total_fee"])),
                )

    def test_exact_drain_and_public_disclosures(self):
        args = (BTH, 50 * BTH, 4781, 2688, UNIT)
        exact = mixed_quote(*args, "declared", "equal_tags")
        hidden = mixed_quote(*args, "hidden", "equal_tags")
        self.assertEqual(hidden.fee, exact.fee)
        self.assertEqual(hidden.disclosure, ())
        self.assertEqual(exact.disclosure, (1, 50))
        self.assertEqual(
            mixed_quote(*args, "bucket", "equal_tags").disclosure,
            (1 << (BTH.bit_length() - 1), 1 << ((50 * BTH).bit_length() - 1)),
        )
        p, after = trajectory(
            [(0, 51 * BTH - exact.fee), (2, 8 * BTH)],
            BTH,
            50 * BTH,
            UNIT,
            "hidden",
            "equal_tags",
            SUPPLY["dense"],
        )
        self.assertEqual(p.signal.inputs, 2)
        self.assertEqual(p.net_mixed_value, 51 * BTH - exact.fee)
        self.assertIsNone(after)

    def test_mixed_change_obeys_its_own_maturity_and_preserves_its_tags(self):
        older = market()[0][-1]
        times = [(0, 51 * BTH), (0, 8 * BTH), (1, 8 * BTH), (2, 8 * BTH), (16, 8 * BTH)]

        def run(name, tags):
            return trajectory(
                times, older, 50 * BTH, UNIT // 10, "hidden", tags, SUPPLY[name]
            )

        fast = run("dense", "equal_tags")
        self.assertEqual([p.signal.inputs if p else 0 for p in fast], [2, 0, 1, 1, 1])
        self.assertEqual({p.signal.old_ppm for p in fast if p}, {475000})
        self.assertGreater(fast[0].old_shift_pico_ppm, 0)
        self.assertEqual(run("dense", "proportional")[0].old_shift_pico_ppm, 0)
        slow = run("mixed_180", "equal_tags")
        self.assertEqual([bool(p) for p in slow], [True, False, False, False, True])
        self.assertEqual(
            [bool(p) for p in run("mixed_closed", "equal_tags")],
            [True, False, False, False, False],
        )

    def test_training_bounds_and_unseen_disclosures(self):
        self.assertEqual(interval([(D(-1), D(3)), (D(-2), D(2))]), (0, D(".25")))
        self.assertIsNone(interval([(D(1), D(-1)), (D(-1), D(3))]))

        def group(counts):
            return Portfolio(signals=Counter(counts))

        a = Signal(5, 123, 2, (1, 3))
        b = Signal(6, 234, 2, (1, 4))
        train = [group({a: 2}), group({b: 5})]
        # An unseen amount ratio can still use a previously observed fee and tag.
        held = [group({Signal(5, 123, 2, (2, 7)): 2}), group({b: 1})]
        found = observer([train, train, held])
        self.assertEqual(D(found["full"]), 1)
        self.assertAlmostEqual(float(found["unseen_full"]), 2 / 3)
        self.assertAlmostEqual(float(found["prior"]), 1 / 3)


if __name__ == "__main__":
    unittest.main()
