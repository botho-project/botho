import unittest
from collections import Counter

from checkout_rebate_caps import (
    MILLIBTH,
    DeliveryCosts,
    access,
    evaluate,
    expensive_share,
    terms,
    train,
)

from checkout_sizes import BTH
from reported_balance_resampling import estimates
from reported_balances import (
    Basket,
    Bills,
    common_marginals,
    equalizing_credit,
    offers,
    omission_ranges,
    training_price,
)
from second_checkout import accepted


class ReportedBalancesTest(unittest.TestCase):
    def test_crossed_bootstrap_reweights_the_same_person_on_both_sides(self):
        # One respondent has weights in both panels. Resampling that person twice
        # changes both the menu probabilities and the opening balance probabilities.
        weights = [[0.5, 0.5], [0.25, 0.75]]
        matrices = []
        for g in range(2):
            for k in range(2):
                matrix = []
                for i in range(2):
                    row = []
                    for j in range(2):
                        mass = weights[g][i] * weights[k][j]
                        row.append(
                            (
                                j,
                                mass * (1 + i) * (2 + j) * (g + 1),
                                mass * (i + 1),
                                mass * (j + 2),
                                mass * (1 - g),
                                mass,
                            )
                        )
                    matrix.append((i, row))
                matrices.append(matrix)
        copies = [2, 1]
        # Rebuild each empirical distribution explicitly with duplicate records.
        means = [
            [
                sum(weights[g][i] * (i + offset) for i in (0, 0, 1))
                / sum(weights[g][i] for i in (0, 0, 1))
                for offset in (1, 2)
            ]
            for g in range(2)
        ]
        menu = (means[0][1] + means[1][1]) / 2
        gap, small_return, cash, accuracy = estimates(matrices, weights, copies)
        self.assertAlmostEqual(gap, (means[0][0] - 2 * means[1][0]) * menu)
        self.assertAlmostEqual(small_return, means[0][0])
        self.assertAlmostEqual(cash, menu)
        self.assertAlmostEqual(accuracy, 0.5)

    def test_rebate_ceiling_cannot_pay_more_than_the_customer_spent(self):
        small, large = Bills(), Bills()
        small.record(100 * BTH, 1, MILLIBTH, [(1, 5 * MILLIBTH)])
        large.record(200 * BTH, 1, 6 * MILLIBTH, [(1, 6 * MILLIBTH)])
        result = terms((small, large), 2 * MILLIBTH, 0.8)
        self.assertAlmostEqual(result["net_small_bps"], 0.3)
        self.assertAlmostEqual(result["net_large_bps"], 0.4)
        self.assertAlmostEqual(result["fee_fraction_returned"], 7 / 18)
        self.assertTrue(result["passed"])
        sensitivity = access((small, large), result, 0.01)
        self.assertAlmostEqual(float(sensitivity["min_equal_usable_share"]), 0)
        self.assertAlmostEqual(
            float(sensitivity["min_small_usable_share_if_large_uses_all"]), 2 / 3
        )
        self.assertEqual(sensitivity["offered_days_per_example_delivery"], 3)
        self.assertFalse(terms((small, large), 6 * MILLIBTH, 0.8)["passed"])

    def test_one_grid_interval_and_untouched_holdout(self):
        def pair(fees):
            bills = [Bills(), Bills()]
            for b, balance, fee in zip(bills, (100, 200), fees, strict=True):
                b.record(balance * BTH, 1, fee * MILLIBTH, [])
            return bills

        historical = pair((5, 8))
        self.assertEqual(train([historical], 0.8), [[2, 5]])
        cases = {
            ("reported_common", "price", False): [historical, historical, pair((5, 5))]
        }
        (row,) = evaluate(cases, 0.8, {"price": DeliveryCosts(0.001, 0.001, 0.001)})
        self.assertEqual(row["selected_ceiling_pico"], 3 * MILLIBTH)
        self.assertEqual(row["passed"], 0)

    def test_delivery_mix_must_cover_even_the_cheapest_receipt(self):
        self.assertEqual(expensive_share(0.01, 0.02, 0.04), "")
        self.assertEqual(expensive_share(0.03, 0.02, 0.04), "0.500000000")
        self.assertEqual(expensive_share(0.02, 0.02, 0.02), "1.000000000")

    def test_same_menu_preserves_weights_and_breaks_pairing(self):
        a, b = ((0, 10), (5, 20)), ((0, 30), (5, 40))
        panels = [[Basket(100, a, 0.25), Basket(150, b, 0.75)], [Basket(250, a, 1)]]
        menus, balances = common_marginals(panels)
        self.assertEqual(menus, {a: 0.625, b: 0.375})
        self.assertEqual(balances, [{100: 0.25, 150: 0.75}, {250: 1}])
        for group in range(2):
            receipts = Counter()
            invoices = Counter()
            for offer in offers("reported_common", group, panels, menus, balances):
                receipts[offer.opening] += offer.mass
                invoices[offer.timed] += offer.mass
            self.assertEqual(invoices, menus)
            self.assertEqual(receipts, balances[group])
            self.assertEqual(
                list(offers("reported_own", group, panels, menus, balances)),
                panels[group],
            )

    def test_capping_origin_charge_recomputes_change_and_sender_ceiling(self):
        note = 100 * BTH
        floors = (BTH // 10, BTH // 5)
        expected = BTH // 4 + floors[1]
        quote = accepted(
            note, 5 * BTH, 6000, 1000, True, floors, surcharge_cap=BTH // 4
        )
        self.assertEqual(quote, (expected, note - 5 * BTH - expected))
        self.assertIsNone(accepted(note, 5 * BTH, 6000, 1000, True, floors))
        drain = floors[0] + BTH // 4
        self.assertEqual(
            accepted(
                note, note - drain, 6000, 1000, True, floors, surcharge_cap=BTH // 4
            ),
            (drain, 0),
        )

    def test_flat_fee_and_refusal_count(self):
        bills = [Bills(), Bills()]
        bills[0].record(50 * BTH, 0.5, BTH, [(1, BTH)])
        bills[0].record(150 * BTH, 0.5, None, [(1, BTH)])
        bills[1].record(200 * BTH, 1, BTH, [(1, BTH)])
        self.assertAlmostEqual(bills[0].fee_bps, 10000 * (0.5 * 2 / 50 + 0.5 / 150))
        self.assertAlmostEqual(bills[0].pairs.total(), 0.5)
        self.assertEqual(bills[0].paid, 1.5)
        self.assertEqual(training_price([bills]), BTH)
        self.assertAlmostEqual(equalizing_credit(*bills), 1)
        self.assertEqual(bills[0].signal(True), bills[1].signal(True))

    def test_drop_respondent_from_both_panels(self):
        people = [{}, {}]
        totals = [Bills(), Bills()]
        for group, face in enumerate((100, 200)):
            for person, fee in (("both", 2), (str(group), 1)):
                part = people[group][person] = Bills()
                for bills in (part, totals[group]):
                    bills.record(face * BTH, 0.5, fee * BTH, [(1, fee * BTH)])
        low, high, _, _ = omission_ranges([totals] * 3, people)
        # Dropping the shared respondent leaves both groups paying two BTH.
        # Dropping only the smaller group's cheaper buyer gives 400 - 150.
        self.assertEqual(low, 100)
        self.assertEqual(high, 250)


if __name__ == "__main__":
    unittest.main()
