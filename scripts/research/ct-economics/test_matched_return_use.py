import csv
from fractions import Fraction as F
import json
import unittest

from return_invoice_privacy import distribution, held_out
from matched_return_use import (
    check_customer_inventory,
    BINS,
    EVIDENCE,
    BTH,
    capacities,
    eligible,
    menu,
    prices,
)
from return_redemption_cost import COST, DATA, FREQUENCY


class MatchedReturns(unittest.TestCase):
    def test_extra_recovered_funds_invalidate_the_paired_comparison(self):
        evidence = json.loads(EVIDENCE.read_bytes())
        inventory = {}
        for group, wallet in evidence["wallets"].items():
            for view, keys in (
                ("principal", ["principal"]),
                ("default", ["principal", "return"]),
            ):
                notes = [dict(**wallet[k], index=0) for k in keys]
                inventory[f"{group}-{view}"] = dict(
                    nativeRewards=0,
                    confidentialReceipts=len(notes),
                    valuePico=sum(n["amount"] for n in notes),
                    notes=notes,
                )
        check_customer_inventory(evidence["wallets"], inventory)
        inventory["small-principal"]["nativeRewards"] = 17_000
        with self.assertRaises(ValueError):
            check_customer_inventory(evidence["wallets"], inventory)
        inventory["small-principal"]["nativeRewards"] = 0
        inventory["large-default"]["notes"][1]["index"] = 1
        with self.assertRaises(ValueError):
            check_customer_inventory(evidence["wallets"], inventory)

    def test_price_discontinuity(self):
        evidence = json.loads(EVIDENCE.read_bytes())
        choices = menu(
            [
                evidence["wallets"]["small"][k]["amount"]
                for k in ("principal", "return")
            ],
            prices(evidence)[200, "small"],
            (BTH // 4, BTH // 2, BTH // 2),
        )
        change, drain = capacities(choices, 1)
        with_return, combined_drain = capacities(choices, 7)
        self.assertEqual(drain, combined_drain)
        self.assertEqual(with_return - change, 96_599_173_762)
        cases = [
            (change, 5),
            (change + 1, 4),
            (99_090_000_000_000, 4),
            (with_return, 4),
            (with_return + 1, 4),
            (with_return + 2, 0),
            (drain - 1, 0),
            (drain, 1),
            (drain + 1, 0),
        ]
        for invoice, routes in cases:
            for capped in (False, True):
                self.assertEqual(eligible(invoice, choices, capped), routes)
        self.assertEqual(eligible(BTH, choices, True), 0)
        self.assertEqual(eligible(BTH, choices, False), 5)

    def test_signal_routing_and_holdout(self):
        choices = [(100, 15, 20), (5, 1, 2), (105, 19, 19)]
        masks = {7: 2, 3: 1}
        weights = list(map(F, [0, 0, 0, 1, 0, 2, 0, 0]))
        self.assertEqual(
            distribution(weights, masks, choices, 7, "principal_first"), {(20, 1): F(1)}
        )
        self.assertEqual(
            distribution(weights, masks, choices, 7, "lowest_fee"),
            {(2, 1): F(1, 3), (19, 2): F(4, 9), (20, 1): F(2, 9)},
        )
        test = [{"shared": F(1, 4), "s": F(3, 4)}, {"shared": F(1, 4), "l": F(3, 4)}]
        self.assertEqual(held_out([test, test], test), F(7, 8))
        self.assertIsNone(held_out([test, test], [{}, test[1]]))

    def test_same_invoice_offers_and_weights(self):
        bins = json.loads(BINS.read_bytes())
        reference = {}
        for options in bins:
            self.assertEqual(len(options["years"]), 6)
            for entry in options["years"]:
                key = entry["year"], entry["panel"]
                all_weights, capped = [list(map(F, row)) for row in entry["weights"]]
                self.assertEqual(sum(all_weights), sum(capped))
                observed = entry["offers"], sum(all_weights)
                self.assertEqual(reference.setdefault(key, observed), observed)
        self.assertEqual(sum(n for n, _ in reference.values()), 2228)

    def test_cost_of_spending_against_individual_bills(self):
        trace = json.loads((DATA / "ct-fee-return-cashflow.json").read_bytes())
        ranked = json.loads((DATA / "ct-award-wallet-incidence.json").read_bytes())
        data = json.loads((DATA / "ct-closed-issuance-incidence.json").read_bytes())
        assignments = []
        for row in ranked["ranked_awards_pico"]:
            groups = [sorted(row[k]) for k in ("adopters", "others")]
            lower = sum(sum(g[:16]) for g in groups)
            higher = sum(sum(g[16:]) for g in groups)
            assignments.extend([(lower, higher), (higher, lower)])
        self.assertEqual(len(assignments), 128)
        price_key = "wealth_factors", "ledger_linux_low", 2_500_000_000

        def selected(r):
            return (r["rule"], r["schedule"], int(r["unit_pico"])) == price_key

        with COST.open() as src:
            rows = {
                (r["small_base"], r["large_base"], int(r["days"])): r
                for r in csv.DictReader(src)
                if selected(r)
            }
        with FREQUENCY.open() as src:
            minimum = {
                (r["small_base"], r["large_base"]): int(r["fewest_whole_days"])
                for r in csv.DictReader(src)
                if selected(r) and F(r["redirected"]) == F(9, 10)
            }
        for bases, first in minimum.items():
            checks = {
                (7, F(9, 10)): False,
                (first - 1, F(9, 10)): False,
                (first, F(9, 10)): True,
            }
            month = rows[bases + (30,)]
            # Test either side of the published lower bound with distinct, rounded bills.
            cutoff = int(F(month["min_redirected"]) * 10_000)
            checks[30, F(cutoff, 10_000)] = False
            checks[30, F(cutoff + 1, 10_000)] = True
            passed = {point: True for point in checks}
            panels = 0
            for case in data["scenarios"]:
                if not selected(case):
                    continue
                shape = case["floors_pico"]
                transfer = F(shape["single_change"], BTH)
                delta = [
                    F(
                        shape["two_inputs"]
                        - shape[
                            {"active": "single_change", "closed": "older_change"}[k]
                        ],
                        BTH,
                    )
                    for k in bases
                ]
                for year in case["years"]:
                    panels += 1
                    daily = [
                        balance * sum(map(F, bps.values())) / 10_000
                        for balance, bps in zip(
                            (100, 200), year["fee_bps_of_opening_per_day"], strict=True
                        )
                    ]
                    a, b = map(F, year["coverage"])
                    for days, redirected in checks:
                        gross = days * sum(daily)
                        avail = (
                            gross
                            * redirected
                            * trace["awards_pico"]
                            / trace["fees_pico"]
                            - 2 * transfer
                        )
                        values = [
                            avail * share / (a + b) - cost
                            for share, cost in zip((a, b), delta, strict=True)
                        ]
                        bills = [
                            days * fee - value
                            for fee, value in zip(daily, values, strict=True)
                        ]
                        kept = gross * (1 - redirected) / trace["fees_pico"]
                        passes = (
                            avail >= 0
                            and min(values) >= 0
                            and all(
                                0
                                <= 2 * (bills[0] - kept * old_small)
                                <= bills[1] - kept * old_large
                                for old_small, old_large in assignments
                            )
                        )
                        passed[days, redirected] &= passes
            self.assertEqual(panels, 30)
            self.assertEqual(passed, checks)


if __name__ == "__main__":
    unittest.main()
