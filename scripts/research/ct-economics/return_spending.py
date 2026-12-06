"""Reconcile household awards with later spends and price separate CT deliveries."""

import argparse
from collections import Counter
from fractions import Fraction
import gzip
import json

from award_adoption import BASE_FEE, DATA, FIXTURE, load_trace, replay
from award_owners import Ledger, OWNERS
from fee_return_budget import TRACE

RESULT = DATA / "ct-return-spending.json"
HORIZONS = (10, 30, 100, 360, 720, 1440, 2880)


def census(blocks, owners):
    ledger = Ledger(owners, blocks)
    created = {}

    def credit(height, point, root, amount):
        wallet, _ = ledger.owners[root]
        if wallet >= 0:
            assert point not in created
            created[point] = (height, wallet, amount)

    replay(blocks, 0, on_award=credit)
    spent = {}
    for height, block in enumerate(blocks):
        for rank, _ in block.transfers:
            tx = ledger.transfers[rank]
            for point, amount in tx.selected_awards:
                birth, wallet, value = created[point]
                assert wallet == tx.sender and value == amount and height > birth
                assert point not in spent
                spent[point] = height
    paid_counts, paid, used_counts, used = Counter(), Counter(), Counter(), Counter()
    for point, (_, wallet, value) in created.items():
        paid_counts[wallet] += 1
        paid[wallet] += value
        if point in spent:
            used_counts[wallet] += 1
            used[wallet] += value
    assert paid.total() == owners["wallet_awards"]
    assert used_counts.total() == len(spent)
    assert set(paid_counts) == set(range(len(owners["opening"])))
    return dict(
        closing_height=len(blocks) - 1,
        awards=len(created),
        spent=len(spent),
        paid_pico=paid.total(),
        spent_pico=used.total(),
        shortest_observed_spend_lag=min(h - created[k][0] for k, h in spent.items()),
        wallets_awarded=len(paid_counts),
        wallets_observed_spending=len(used_counts),
        wallet_award_ranges=[min(paid.values()), max(paid.values())],
        horizons=[
            spent_by_age(created, spent, len(blocks) - 1, lag) for lag in HORIZONS
        ],
    )


def spent_by_age(created, spent, closing, lag):
    # Exclude outputs that lack the full observation interval at the chain tip.
    paid, used = Counter(), Counter()
    eligible_count = spent_count = 0
    for point, (birth, wallet, value) in created.items():
        if birth + lag > closing:
            continue
        paid[wallet] += value
        eligible_count += 1
        if point in spent and spent[point] - birth <= lag:
            used[wallet] += value
            spent_count += 1
    # Report each endpoint as an integer numerator and denominator to preserve
    # the actual weighted share without rounding small payments.
    rates = sorted(paid, key=lambda w: (Fraction(used[w], paid[w]), w))
    return dict(
        blocks=lag,
        eligible=eligible_count,
        spent=spent_count,
        eligible_pico=paid.total(),
        spent_pico=used.total(),
        wallets_observed=len(paid),
        wallets_spending_all=sum(used[w] == paid[w] for w in paid),
        lowest_wallet_value_fraction=[used[rates[0]], paid[rates[0]]]
        if rates
        else None,
        highest_wallet_value_fraction=[used[rates[-1]], paid[rates[-1]]]
        if rates
        else None,
    )


def transport(trace):
    wallets = trace["wallets"]
    actual = [w["return_pico"]["purchase"] for w in wallets]
    own = [w["wallet_financed_return_pico"]["purchase"] for w in wallets]
    assert (
        sum(actual) == trace["awards_pico"]
        and sum(own) == trace["wallet_financed_awards_pico"]
    )
    # Current CT1 prepares one recipient plus optional change. Its size floor
    # is UNIT * max(number of real inputs, number of outputs), before origin charges.
    return dict(
        network_awards_pico=sum(actual),
        wallet_financed_awards_pico=sum(own),
        ordinary_purchases=sum(w["sends"] for w in wallets),
        wallets=len(wallets),
        network_return_range_pico=[min(actual), max(actual)],
        wallet_financed_return_range_pico=[min(own), max(own)],
        unit_pico=BASE_FEE,
        minimum_separate_fees_per_purchase_pico=trace["ordinary_sends"] * BASE_FEE,
        minimum_separate_fees_per_wallet_pico=len(wallets) * BASE_FEE,
        minimum_separate_fees_with_change_per_wallet_pico=len(wallets) * 2 * BASE_FEE,
        returns_covering_one_input_size_unit=sum(p >= BASE_FEE for p in actual),
    )


def study():
    with gzip.open(OWNERS, "rt") as src:
        owners = json.load(src)
    return {
        "historical_native_awards": census(load_trace(FIXTURE), owners),
        "modeled_confidential_returns": transport(json.loads(TRACE.read_bytes())),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--write", action="store_true")
    modes.add_argument("--check", action="store_true")
    args = parser.parse_args()
    rendered = json.dumps(study(), indent=2) + "\n"
    if args.write:
        RESULT.write_text(rendered)
    elif RESULT.read_text() != rendered:
        raise SystemExit("Published return-spending figures differ")
