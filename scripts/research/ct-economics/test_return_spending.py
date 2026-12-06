from fractions import Fraction as F
import json
from itertools import product
import unittest

from fee_return_budget import DATA
from return_delivery_cost import constraints, period_bounds
from return_participation import allowed
from return_spending import spent_by_age


class ReturnSpending(unittest.TestCase):
    def test_spend_followup_and_tip_censoring(self):
        born = {1: (0, 0, 3), 2: (6, 1, 5), 3: (7, 1, 11), 4: (1, 0, 7)}
        spent = {1: 4, 2: 10, 4: 6}
        self.assertEqual(
            spent_by_age(born, spent, 10, 4),
            dict(
                blocks=4,
                eligible=3,
                spent=2,
                eligible_pico=15,
                spent_pico=8,
                wallets_observed=2,
                wallets_spending_all=1,
                lowest_wallet_value_fraction=[3, 10],
                highest_wallet_value_fraction=[5, 5],
            ),
        )
        self.assertEqual(
            spent_by_age(born, spent, 10, 5),
            dict(
                blocks=5,
                eligible=2,
                spent=2,
                eligible_pico=10,
                spent_pico=10,
                wallets_observed=1,
                wallets_spending_all=1,
                lowest_wallet_value_fraction=[10, 10],
                highest_wallet_value_fraction=[10, 10],
            ),
        )

    def test_net_fees_equal_direct_assignments_after_delivery(self):
        network = F(4, 5)
        awards = [(F(12, 100), F(17, 100)), (F(15, 100), F(9, 100))]
        worst = (
            min(2 * a - b for a, b in awards),
            max(a for a, b in awards),
            max(b for a, b in awards),
        )
        for s, q, delivery, usable in product(
            (F(41, 100), F(46, 100)),
            (F(1, 2), F(53, 100)),
            (F(0), F(1, 9)),
            ((F(1), F(1)), (F(4, 5), F(1)), (F(3, 4), F(3, 4))),
        ):
            lo, hi = allowed(
                [constraints(network, worst, s, q, delivery, r, usable) for r in (0, 1)]
            )
            for r in {F(n, 25) for n in range(26)} | {lo, hi}:
                if not 0 <= r <= 1:
                    continue
                available = r * network - delivery
                small = available * q * usable[0]
                large = available * (1 - q) * usable[1]
                unused = available * (q * (1 - usable[0]) + (1 - q) * (1 - usable[1]))
                self.assertEqual(
                    (1 - r) * network + delivery + small + large + unused, network
                )
                expected = available >= 0 and all(
                    0 <= 2 * (s - (1 - r) * a - small) <= 1 - s - (1 - r) * b - large
                    for a, b in awards
                )
                self.assertEqual(expected, lo <= r <= hi)

    def test_weekly_usable_value_against_household_bills(self):
        # Pay each of the two wallets once per week in BTH and apply the
        # historical award assignments directly to their individual bills.
        trace = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
        ranked = json.loads((DATA / "ct-award-wallet-incidence.json").read_bytes())
        panels = json.loads((DATA / "ct-closed-issuance-incidence.json").read_bytes())
        assignments = []
        for row in ranked["ranked_awards_pico"]:
            groups = [sorted(row[key]) for key in ("adopters", "others")]
            lo = sum(sum(g[:16]) for g in groups)
            hi = sum(sum(g[16:]) for g in groups)
            assignments.extend([(lo, hi), (hi, lo)])
        self.assertEqual(len(assignments), 128)
        gross = trace["fees_pico"]
        checks = {F(9962, 10000): [], F(9963, 10000): []}
        for panel in panels["scenarios"]:
            if (panel["rule"], panel["schedule"], panel["unit_pico"]) != (
                "wealth_factors",
                "ledger_linux_low",
                2_500_000_000,
            ):
                continue
            delivery = F(panel["floors_pico"]["single_change"], 10**12)
            for year in panel["years"]:
                weekly = [
                    7 * balance * sum(map(F, fees.values())) / 10000
                    for balance, fees in zip(
                        (100, 200), year["fee_bps_of_opening_per_day"], strict=True
                    )
                ]
                total = sum(weekly)
                remaining = (
                    F(9, 10) * total * trace["awards_pico"] / gross - 2 * delivery
                )
                a, b = map(F, year["coverage"])
                for usable, cases in checks.items():
                    returns = [
                        usable * remaining * a / (a + b),
                        remaining * b / (a + b),
                    ]
                    for history in assignments:
                        bills = [
                            fee - value - total * share / (10 * gross)
                            for fee, value, share in zip(
                                weekly, returns, history, strict=True
                            )
                        ]
                        cases.append(remaining >= 0 and 0 <= 2 * bills[0] <= bills[1])
        self.assertEqual(len(checks[F(9963, 10000)]), 30 * 128)
        self.assertFalse(all(checks[F(9962, 10000)]))
        self.assertTrue(all(checks[F(9963, 10000)]))

    def test_minimum_integer_period_matches_direct_search(self):
        worst = (F(1, 50), F(17, 100), F(14, 100))
        panels = [(F(43, 100), F(1, 2), F(9, 10)), (F(41, 100), F(49, 100), F(1, 3))]
        for r in (F(2, 5), F(7, 10), F(4, 5), F(9, 10), F(1)):
            days = period_bounds(panels, F(4, 5), worst, r)
            direct = next(
                (
                    d
                    for d in range(1, 201)
                    if all(
                        min(constraints(F(4, 5), worst, s, q, c / d, r)) >= 0
                        for s, q, c in panels
                    )
                ),
                None,
            )
            self.assertEqual(days, direct)


if __name__ == "__main__":
    unittest.main()
