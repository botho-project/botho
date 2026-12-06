"""Reconcile test wallet balances and the funds available for alternative fee returns."""

from collections import Counter
from fractions import Fraction
import json

from award_adoption import DATA
from award_owners import Transfer


def apportion(pico, weights):
    """Largest remainders at one picocredit, with fixture wallet number breaking ties."""
    total = sum(weights)
    if pico < 0 or min(weights) < 0 or total == 0:
        raise ValueError("Invalid rebate budget or weights")
    totals, residues = zip(*(divmod(pico * w, total) for w in weights))
    result = list(totals)
    order = sorted(range(len(weights)), key=lambda i: (-residues[i], i))
    for wallet in order[: pico - sum(result)]:
        result[wallet] += 1
    assert sum(result) == pico
    return result


def cashflow(blocks, owners):
    """Hold grants and sends fixed, withhold awards through the last transfer."""
    wallets = len(owners["opening"])
    balance = [0] * wallets
    fees = [0] * wallets
    sends = [0] * wallets
    deficits = Counter()
    min_after_debit = None
    original_award_spends = 0
    transfers = {r[0]: Transfer(*r) for r in owners["transfers"]}
    for block in blocks:
        block_fees = 0
        for rank, _ in block.transfers:
            tx = transfers.pop(rank)
            block_fees += tx.fee
            w = tx.sender
            if w >= 0:
                assert len(tx.recipients) == 1
                balance[w] -= tx.amount + tx.fee
                fees[w] += tx.fee
                sends[w] += 1
                if balance[w] < 0:
                    deficits[w] += 1
                if min_after_debit is None or balance[w] < min_after_debit:
                    min_after_debit = balance[w]
                original_award_spends += bool(tx.selected_awards)
            for recipient in tx.recipients:
                balance[recipient] += tx.amount
        assert block_fees == block.fees
    assert not transfers and sum(fees) == owners["fees"]
    assert sum(balance) == sum(owners["opening"]) - sum(fees)
    assert sum(balance) + owners["wallet_awards"] == sum(owners["closing"])
    gross = sum(b.fees for b in blocks)
    pool = sum(b.paid for b in blocks)
    burn = sum(b.burn for b in blocks)
    assert sum(b.emission for b in blocks) == 0 and gross == pool + burn
    # For the second funding case, outside fees retain their pro rata share.
    wallet_funded = pool * sum(fees) // gross
    refund_weights = (("wallet", [1] * wallets), ("purchase", sends), ("fees", fees))
    refunds = {name: apportion(pool, weights) for name, weights in refund_weights}
    from_wallets = {
        name: apportion(wallet_funded, weights) for name, weights in refund_weights
    }
    return dict(
        wallet_financed_awards_pico=wallet_funded,
        outside_financed_awards_pico=pool - wallet_funded,
        blocks=len(blocks),
        fees_pico=gross,
        burn_pico=burn,
        awards_pico=pool,
        household_fees_pico=sum(fees),
        ordinary_sends=sum(sends),
        original_award_spending_sends=original_award_spends,
        negative_sender_debits=sum(deficits.values()),
        wallets_with_deficits=len(deficits),
        minimum_balance_after_sender_debit_pico=min_after_debit,
        wallets=[
            dict(
                wallet=i,
                sends=sends[i],
                fees_pico=fees[i],
                before_return_pico=balance[i],
                return_pico={name: amounts[i] for name, amounts in refunds.items()},
                wallet_financed_return_pico={
                    name: amounts[i] for name, amounts in from_wallets.items()
                },
            )
            for i in range(wallets)
        ],
    )


def historical_budgets(trace, routing):
    """Separate wallets from other recipients. Check the total for every assignment."""
    assert trace["ordinary_sends"] == routing["ordinary_payments"]
    assert (
        trace["original_award_spending_sends"]
        == routing["original_payments_spending_awards"]
    )
    gross = trace["fees_pico"]
    assert gross == routing["native_wallet_fees"] + routing["external_funding_fees"]
    budgets = {k: [] for k in ("native", "confidential")}
    ranked = json.loads((DATA / "ct-award-wallet-incidence.json").read_bytes())
    assert ranked["gross_fee_bases_pico"]["all_fees"] == gross
    by_assignment = {(r["grants"], r["seed"]): r for r in ranked["ranked_awards_pico"]}
    bounds = []
    for row in routing["runs"]:
        if row["confidential_wallets"] * 2 != routing["wallets"]:
            continue
        household = sum(
            sum(row[key]["awards"].values()) for key in ("adopters", "others")
        )
        assert household + sum(row["external_awards"].values()) == trace["awards_pico"]
        # Equal adoption leaves 16 smaller wallets in each route. Put them at
        # either end of each ranked list to bound every possible assignment.
        ranked = by_assignment.pop((row["confidential_grants"], row["seed"]))
        small_min = small_max = 0
        for group in ("adopters", "others"):
            amounts = ranked[group]
            assert len(amounts) == 32 and sorted(amounts) == amounts
            assert sum(amounts) == sum(row[group]["awards"].values())
            small_min += sum(amounts[:16])
            small_max += sum(amounts[16:])
        assert small_min + small_max == household
        bounds.append(
            tuple(
                Fraction(v, gross)
                for v in (3 * small_min - household, small_max, household - small_min)
            )
        )
        budgets["confidential" if row["confidential_grants"] else "native"].append(
            Fraction(household, gross)
        )
    assert all(len(group) == 32 for group in budgets.values())
    assert not by_assignment
    worst = (
        min(b[0] for b in bounds),
        max(b[1] for b in bounds),
        max(b[2] for b in bounds),
    )
    return Fraction(trace["awards_pico"], gross), budgets, worst
