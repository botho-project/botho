import unittest
from collections import Counter

from change_reuse import market, price
from checkout_sizes import BTH
from mixed_change import RETENTION, Signal, mixed_quote
from reported_balances import Basket
from reported_fee_refunds import lower_bound, refund_policy
from reported_mixed_inputs import (
    RULES,
    InvoiceMenu,
    Outcomes,
    bands,
    menus,
    priced_intervals,
    population_signal,
    validator_floors,
)
from reported_mixed_rebates import blend_bounds, continuous_bounds
from ring_checkout import checkout
from ring_composition import STATES


class ReportedMixedInputsTest(unittest.TestCase):
    def test_intervals_match_direct_checkout_at_fee_and_funding_boundaries(self):
        floors = validator_floors()
        notes = (5 * BTH, 11 * BTH)
        for state in STATES:
            raw = bands(notes, state, floors, None)
            segments = list(priced_intervals(raw))
            endpoints = {1, *notes, sum(notes)}
            for routes in raw:
                for b, _ in routes:
                    for boundary in (b.low, b.high, 10 * b.fee):
                        endpoints.update((boundary - 1, boundary, boundary + 1))
            for amount in (v for v in endpoints if v > 0):
                actual = self.choices(segments, amount)
                for i, rule in enumerate(RULES):
                    self.assertEqual(
                        actual[i],
                        checkout(amount, notes, 0, state, rule, floors=floors),
                    )

    @staticmethod
    def choices(segments, invoice):
        return next(
            (choices for low, stop, choices in segments if low <= invoice < stop),
            (None,) * len(RULES),
        )

    def test_cap_applies_before_size_charge_on_each_fallback(self):
        floors = validator_floors()
        notes = (48 * BTH, 50 * BTH)
        cap = BTH // 10
        _, _, dest, reward = market()
        state = ("plain", "reward")
        intervals = list(priced_intervals(bands(notes, state, floors, cap)))
        for i, rule in enumerate(RULES[1:], start=1):
            q = mixed_quote(*notes, dest[0], reward, 0, rule, "bands_8")
            fee = floors.two_inputs + min(q.fee, cap)
            maximum = sum(notes) - fee
            expected = Signal(fee, q.older_ppm, 2, (1,))
            self.assertEqual(self.choices(intervals, maximum)[i], expected)
            self.assertIsNone(self.choices(intervals, maximum + 1)[i])
        # The older receipt cannot pay this invoice. Only the newer one can
        # pay without mixing, including the exact drain with its lower size fee.
        for surcharge_cap in (0, cap):
            seg = list(priced_intervals(bands(notes, state, floors, surcharge_cap)))
            newer_fee = floors.single_exact + surcharge_cap
            invoice = notes[1] - newer_fee
            self.assertEqual(
                price(
                    notes[1],
                    invoice,
                    floors.single_exact,
                    reward,
                    dest[1],
                    change_floor=floors.single_change,
                    surcharge_cap=surcharge_cap,
                ),
                (newer_fee, 0),
            )
            self.assertEqual(
                self.choices(seg, invoice),
                (Signal(newer_fee, 0, 1, (1,)),) * len(RULES),
            )

    def test_menu_masses_include_exact_drain_once(self):
        menu = InvoiceMenu(Counter({1: 0.2, 9: 0.3, 10: 0.5}))
        self.assertAlmostEqual(menu.mass(9, 10), 0.3)
        self.assertAlmostEqual(menu.mass(10, 11), 0.5)
        panels = [
            [Basket(20, ((0, 1), (5, 3)), 1.0)],
            [Basket(200, ((0, 9), (5, 3)), 1.0)],
        ]
        for group, _, share, m in menus(panels, "reported_common"):
            self.assertEqual(share, 1.0)
            self.assertAlmostEqual(m.mass(1, 2), 0.5)
        for group, _, _, m in menus(panels, "reported_own"):
            self.assertAlmostEqual(m.mass(1, 2), float(group == 0))

    def test_observer_mixes_offers_before_conditioning_on_payment(self):
        one, two = Outcomes(), Outcomes()
        a, b = Signal(1, 0, 1), Signal(2, 0, 2)
        one.signals[a] = 0.25
        two.signals[b] = 0.75
        self.assertEqual(population_signal(one, two, 0.5), {a: 0.25, b: 0.75})

    def test_parity_and_budget_require_overlapping_population_shares(self):
        # Equal cohort weight. The first regime funds its rebates and needs
        # at least one quarter from the second regime for parity. The second
        # runs a deficit, so at most one half of the population can use it.
        control = [Outcomes(net=2, fees=2), Outcomes(net=1, fees=2)]
        alternative = [
            Outcomes(net=0, fees=2, awards=2),
            Outcomes(net=3, fees=2, awards=2),
        ]
        result = blend_bounds(control, alternative, 0.5, 0)
        self.assertEqual(float(result["min_two_origin_share_both"]), 0.25)
        self.assertEqual(float(result["max_two_origin_share_both"]), 0.5)
        control[0].net = 5
        self.assertEqual(
            blend_bounds(control, alternative, 0.5, 0)["max_two_origin_share_both"], ""
        )

    def test_refund_certificate_accounts_for_bounded_variables_and_delivery(self):
        # 2x >= 0.5, t >= 0.8x + 0.1. With 0 <= x <= 1 the optimum is 0.3.
        rows = {"parity": ({0: 2}, 0, 0.5), "budget": ({0: -0.8}, 1, 0.1)}
        self.assertAlmostEqual(
            lower_bound(rows, {"parity": "0.4", "budget": "1"}, 1), 0.3
        )
        # A positive residual coefficient requires subtracting its maximum
        # possible contribution; omitting it would invalidate the bound.
        self.assertAlmostEqual(
            lower_bound(rows, {"parity": "1", "budget": "2"}, 1), 0.15
        )

    def test_integer_refund_table_preserves_amount_and_net_price_order(self):
        refund = refund_policy({"4": 2, "8": 3}, "both", 0)
        credits = [refund(i) for i in range(12)]
        self.assertEqual(credits[4:9], [2, 2, 2, 3, 3])
        self.assertEqual(credits[9:], [3, 3, 3])
        for i in range(1, len(credits)):
            self.assertLessEqual(credits[i - 1], credits[i])
            self.assertLessEqual(i - 1 - credits[i - 1], i - credits[i])
        with self.assertRaises(AssertionError):
            refund_policy({"4": 0, "5": 5}, "net", 0)
        with self.assertRaises(AssertionError):
            refund_policy({str(BTH): BTH}, "free", 0.03)

    def test_continuous_bounds_detect_crossings_between_fee_levels(self):
        # One small wallet pays 2 from 50, the other pays 3 from 100.
        # Net parity at credit 1; a 50% award fraction funds up to 1.25.
        pair = [Outcomes(), Outcomes()]
        for outcome, fee, opening in zip(pair, (2, 3), (50, 100), strict=True):
            symbol = Signal(fee * BTH, RETENTION, 1)
            outcome.record(symbol, symbol, opening * BTH, 1, 0)
        minimum, maximum = continuous_bounds(pair, 0.5)
        self.assertAlmostEqual(minimum, 1)
        self.assertAlmostEqual(maximum, 1.25)


if __name__ == "__main__":
    unittest.main()
