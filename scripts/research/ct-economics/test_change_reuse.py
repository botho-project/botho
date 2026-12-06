import unittest
from collections import Counter

from change_privacy import minimum_guess
from change_reuse import market, price, timed_days, trajectory
from checkout_sizes import D, Purchase, Totals
from invoice_access import BTH, UNIT


class ConfirmedChange(unittest.TestCase):
    def test_privacy_minima_across_burden_compatible_assignments(self):
        def compare(low_start, low_end):
            def totals(fee, observed):
                return Totals(fees=D(fee), visible=Counter({observed: 1}))

            endpoints = (
                (totals(low_start, "older"), totals(2, "newer")),
                (totals(low_end, "newer"), totals(2, "older")),
            )
            return minimum_guess(endpoints, (D(1), D(1)))

        for fees, alignment, accuracy in [((1, 1), 50, "0.5"), ((4, 0), 75, "0.75")]:
            result = compare(*fees)
            for row in result.values():
                self.assertEqual(D(row["alignment_pct"]), alignment)
                self.assertEqual(D(row["visible_guess"]), D(accuracy))
                self.assertEqual(D(row["advantage"]), D(accuracy) - D("0.5"))
        self.assertIsNone(compare(2, 2))

    def test_privacy_advantage_accounts_for_the_mix_of_covered_purchases(self):
        # Both groups publish the same fee. The group with more checkouts
        # changes across the interval, and the fee adds no information.
        low = Totals(fees=D(1), visible=Counter({"same": 3}))
        high = Totals(fees=D(2), visible=Counter({"same": 1}))
        switched = (
            Totals(fees=D(1), visible=Counter({"same": 1})),
            Totals(fees=D(2), visible=Counter({"same": 3})),
        )
        result = minimum_guess(((low, high), switched), (D(1), D(1)))
        self.assertEqual(D(result["minimum_accuracy"]["alignment_pct"]), 50)
        self.assertEqual(D(result["minimum_advantage"]["advantage"]), 0)
        self.assertEqual(D(result["minimum_advantage"]["prior_guess"]), D("0.75"))

    def test_maturity_counts_from_creation_in_the_next_block(self):
        # At minute 15 the prior receipt's parent age is 179. At minute 16
        # it is 191. A declined checkout leaves it available for later use.
        led = trajectory(
            [(0, 5 * BTH), (15, 5 * BTH), (16, 5 * BTH)],
            20 * BTH,
            BTH,
            UNIT,
            (180, None),
            True,
        )
        self.assertEqual(
            [p for _, p in led], [(0, 2 * UNIT, False), None, (0, 2 * UNIT, True)]
        )

    def test_returned_change_depletes_and_waits_again_after_every_spend(self):
        led = trajectory(
            [(1, 6 * BTH), (2, 6 * BTH), (2, 6 * BTH), (3, 6 * BTH), (4, 6 * BTH)],
            20 * BTH,
            BTH,
            UNIT,
            (10, None),
            True,
        )
        self.assertEqual([bool(p) for _, p in led], [True, True, False, True, False])
        # Exact drain creates no change; being past the time threshold cannot restore it.
        led = trajectory(
            [(0, 6 * BTH), (10, 6 * BTH)], 6 * BTH + UNIT, BTH, UNIT, (10, 10), False
        )
        self.assertEqual([p for _, p in led], [(0, UNIT, False), None])

    def test_public_reward_changes_the_quote_at_fixed_amount_and_origin(self):
        _, _, factors, reward = market()
        regular = price(50 * BTH, 8 * BTH, UNIT, reward, factors[1])
        self.assertEqual(regular[0], 603_079_215_104)
        self.assertEqual(
            price(50 * BTH, 8 * BTH, UNIT, factors[1], factors[1])[0], 2 * UNIT
        )
        for fee, remainder in (
            regular,
            price(50 * BTH, 8 * BTH, UNIT, factors[1], factors[1]),
        ):
            self.assertEqual(fee + remainder + 8 * BTH, 50 * BTH)

    def test_reported_minutes_preserve_ties_and_reject_uncalibrated_times(self):
        base = Purchase(0, D(12), D(1500), D(1), "test", "2", "1", "12:00")
        _, gaps = timed_days([base, base._replace(sequence="2")])
        self.assertEqual(gaps[0], 1)
        with self.assertRaises(ValueError):
            timed_days([base._replace(local_time="NA:NA")])
        with self.assertRaises(AssertionError):
            timed_days([base, base._replace(sequence="2", local_time="11:00")])


if __name__ == "__main__":
    unittest.main()
