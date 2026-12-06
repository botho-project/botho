"""Cover sponsor residuals, exact sweep fees and shared traffic dates."""

import json
from math import comb
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

from recurring_rebate_capacity import GRID, group_laws, paired_capacity
from recurring_rebates import SEED, route
from recurring_rebate_traffic import scheduled_pair
from ring_checkout import SizeFloors
from verify_recurring_rebates import eligible_windows, recipient_trials


class RecurringRebates(unittest.TestCase):
    def setUp(self):
        self.floors = SizeFloors(2, 5, 9, 6)
        # A payment-only ring has no downgrade. Isolate the transfer sizes.
        terms = {"nativeFactor": 1500, "maxWeight": 950000}
        self.terms = dict.fromkeys(
            (
                "current-funding",
                "current-first",
                "current-second",
                "current-sweep",
                "old-funding",
                "old-first",
            ),
            terms,
        )

    def test_treasury_gets_every_unallocated_picocredit(self):
        active = route(self.terms, (11, 17), 30, self.floors, 6, True)
        self.assertEqual(
            active,
            dict(
                funding=5,
                delivery=10,
                sweep=2,
                fees=17,
                returned=SEED - 40,
                locked=0,
                debit=45,
            ),
        )
        closed = route(self.terms, (11, 17), 30, self.floors, 6, False)
        self.assertEqual(closed["locked"], 2 * SEED - 40)
        self.assertEqual(closed["fees"], 22)
        self.assertEqual(closed["debit"], 2 * SEED + 10)

    def test_room_for_exact_sweep(self):
        self.assertIsNone(route(self.terms, (SEED - 19, 7), 30, self.floors, 6, True))
        self.assertEqual(
            route(self.terms, (SEED - 20, 7), 30, self.floors, 6, True)["returned"], 1
        )
        self.assertIsNone(route(self.terms, (SEED - 6, 1), 30, self.floors, 6, False))

    def test_offset_counts_use_distinct_records_and_confirmation_floor(self):
        self.assertEqual(eligible_windows([100, 100], 100, 300)["fundableDraws"], 0)
        heights = sorted([*range(1, 501), 100])
        self.assertEqual(eligible_windows(heights, 100, 300)["fundableDraws"], 21)
        self.assertEqual(eligible_windows(heights, 100, 200)["fundableDraws"], 0)
        self.assertEqual(eligible_windows([100] * 20, 100, 105)["fundableDraws"], 0)

    def test_capacity_conditions_on_two_payable_claims(self):
        cohort = SimpleNamespace(payments=SimpleNamespace(counts={GRID: 0.5}))
        law = group_laws(cohort, cohort, 0.25, 2, lambda fee: fee)
        risk = paired_capacity(
            (law, law), 3 * GRID, (0, 0), lambda a, b: a + b < 3 * GRID
        )
        self.assertAlmostEqual(risk["independent_both_due"], 9 / 16)
        self.assertAlmostEqual(risk["independent_overflow_lower"], 5 / 9)
        self.assertAlmostEqual(risk["independent_overflow_upper"], 5 / 9)
        self.assertAlmostEqual(risk["repeated_both_due"], 1 / 4)
        self.assertEqual(risk["repeated_overflow"], 1)

    def test_wallet_retains_its_portfolio_for_the_whole_window(self):
        a = SimpleNamespace(payments=SimpleNamespace(counts={}))
        b = SimpleNamespace(payments=SimpleNamespace(counts={GRID: 1.0}))
        _, _, positive = group_laws(a, b, 0.25, 14, lambda fee: fee)
        self.assertAlmostEqual(positive, 0.25)

    def test_refused_invoice_must_match_the_requested_amount(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            arms = {"capped": "refused", "open": "refused", "settled": False}
            (root / "recipients.json").write_text(
                json.dumps(dict.fromkeys(("small", "large"), arms))
            )
            refusal = {
                "outcome": "refused",
                "amount": "0.066666666667",
                "reason": "No fundable same-epoch set",
                "approvals": 0,
            }
            for group in ("small", "large"):
                for arm in ("capped", "open"):
                    folder = root / f"invoice-{group}-{arm}"
                    folder.mkdir()
                    (folder / "result.json").write_text(json.dumps(refusal))
                    (folder / "rpc-counts.json").write_text(
                        '{"calls": {"wallet_scanFunding": 1}}'
                    )
            invoices, payments = recipient_trials(root)
            self.assertEqual(payments, [])
            self.assertEqual(invoices["large"]["capped"]["limitPico"], 6_666_666_666)
            refusal["amount"] = "0.066666666666"
            (root / "invoice-large-capped/result.json").write_text(json.dumps(refusal))
            with self.assertRaises(AssertionError):
                recipient_trials(root)

    def test_two_scheduled_windows_share_a_start_date(self):
        traffic = [(i // 11) % 6 for i in range(120)]
        one, both, weighted, weighted_both = scheduled_pair(traffic, 20, 50)

        def chance(birth):
            p = 0
            for right in range(birth, birth + 3):
                n = sum(traffic[right - 2 : right + 1])
                p += sum(comb(n, k) for k in range(9, n + 1)) / 2**n
            return p / 3

        starts = list(range(2, len(traffic) - 22))
        singles = [chance(i) for i in starts]
        pairs = [chance(i) * chance(i + 20) for i in starts]
        for mass, a, b in (
            ([1] * len(starts), one, both),
            ([traffic[i] for i in starts], weighted, weighted_both),
        ):
            self.assertAlmostEqual(
                a, sum(w * p for w, p in zip(mass, singles, strict=True)) / sum(mass)
            )
            self.assertAlmostEqual(
                b, sum(w * p for w, p in zip(mass, pairs, strict=True)) / sum(mass)
            )


if __name__ == "__main__":
    unittest.main()
