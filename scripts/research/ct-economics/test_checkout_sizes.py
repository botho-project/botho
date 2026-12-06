"""Controls for invoice boundaries, observable selection and diary-day matching."""

import csv
import io
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from checkout_sizes import BTH, D, UNIT, Totals, diary, menus, metrics, quote


class Pricing(unittest.TestCase):
    def test_repriced_single_note_boundaries(self):
        for unit in (UNIT, UNIT // 2, UNIT // 10):
            older = [o for o in menus(unit, "single")[0] if o.origin == "older"]
            # Independently balance the one-output and two-output transaction.
            for principal in (
                1,
                BTH - 2 * unit - 1,
                BTH - 2 * unit,
                BTH - unit - 1,
                BTH - unit,
                BTH - unit + 1,
            ):
                expected = (
                    unit
                    if principal + unit == BTH
                    else 2 * unit
                    if principal + 2 * unit < BTH
                    else None
                )
                o = quote(older, principal, None)
                self.assertEqual(o.band.fee if o else None, expected)
            self.assertIsNone(quote(older, 0, None))

    def test_mixed_fallback_and_exact_percentage_ceiling(self):
        offers = menus(UNIT, "hidden")[0]
        self.assertEqual(quote(offers, 45 * BTH, 10).origin, "newer")
        self.assertEqual(quote(offers, 50 * BTH, 1).origin, "mixed")
        self.assertIsNone(quote(offers, 50 * BTH - 1, 1))
        self.assertIsNone(quote(menus(UNIT, "maximum")[0], 50 * BTH, None))
        self.assertEqual(quote(offers, 51 * BTH - 2 * UNIT, 10).origin, "mixed")
        self.assertIsNone(quote(offers, 51 * BTH - 2 * UNIT + 1, None))

    def test_observer_and_demand_use_different_denominators(self):
        small, large = Totals(), Totals()
        low_offer = quote(menus(UNIT, "single")[0], 10 * BTH, 10)
        high_offer = quote(menus(UNIT, "single")[1], 10 * BTH, 10)
        self.assertNotEqual(low_offer.origin, high_offer.origin)
        small.add(10 * BTH, D(2), low_offer)
        small.add(BTH, D(2), None)
        large.add(10 * BTH, D(3), high_offer)
        result = metrics([small, large], [D(2), D(3)])
        self.assertEqual(D(result["prior_guess"]), D(".5"))
        self.assertEqual(D(result["visible_guess"]), 1)
        self.assertEqual(D(result["visible_bits"]), 1)
        self.assertEqual(D(result["lower_paid_share"]), D(".5"))
        self.assertAlmostEqual(D(result["lower_value_share"]), D(10) / 11, places=8)
        self.assertEqual(D(result["input_rings_per_100_days"]), 100)
        self.assertEqual(D(result["payments_per_100_days"]), 100)


class Diary(unittest.TestCase):
    def test_dates_reconciliation_and_nonshopping_days(self):
        def sheet(header, rows):
            output = io.StringIO()
            w = csv.writer(output)
            w.writerow(header.split())
            w.writerows(rows)
            return output.getvalue()

        days, payments = [], []
        for who, count in (
            ("ok", 1),
            ("none", 0),
            ("late", 1),
            ("prior_late", 1),
            ("bad_count", 2),
            ("dupe", 2),
        ):
            prior_login = "2025-10-02" if who == "prior_late" else "2025-10-01"
            days += [
                (who, 1, "2025-10-01", prior_login, 1500, 1, 0),
                (who, 2, "2025-10-02", "2025-10-02", 1500, 1, count),
            ]
            if count:
                day = "2025-10-03" if who == "late" else "2025-10-02"
                payments.append((who, 2, day, 1, 1, 0, 3, 25))
                if who == "dupe":
                    payments.append(payments[-1])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "diary2025.zip"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr(
                    "daylevel.csv",
                    sheet(
                        "id diary_day date login_date chk_bal dow_weight numberofpayments",
                        days,
                    ),
                )
                archive.writestr(
                    "tranlevel.csv",
                    sheet("id diary_day date tran payment bill merch amnt", payments),
                )
            with patch("checkout_sizes.verify"):
                records, people, counts = diary(path, 2025, True)
                loose, _, _ = diary(path, 2025, False)
        self.assertEqual(set(people), {"ok", "none"})
        self.assertEqual([r.person for r in records], ["ok"])
        self.assertEqual({r.person for r in loose}, {"ok", "late", "prior_late"})
        self.assertEqual(
            (
                counts["count_mismatch"],
                counts["ambiguous_key"],
                counts["timing_excluded"],
            ),
            (1, 1, 2),
        )


if __name__ == "__main__":
    unittest.main()
