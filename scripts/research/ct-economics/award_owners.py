"""Attribute rehearsal awards to the wallets that received the winning outputs."""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
import gzip
import hashlib
import json

from award_adoption import DATA, FIXTURE, load_trace, replay
from award_table import wallet_table, wallet_switch_table

OWNERS = DATA / "ct-award-owners.json.gz"
RESULT = DATA / "ct-award-wallet-routing.json"
GROUP_SIZES = [0, 16, 32, 48, 58, 64]
SEEDS = range(32)


@dataclass
class Transfer:
    rank: int
    sender: int  # -1 is the grant funder
    recipients: list
    amount: int  # per recipient for bootstrap grants
    fee: int
    selected_awards: list


def cohort(size, seed, *, exclude=None):
    def order(wallet):
        label = f"Botho wallet adoption v1/{seed}/{wallet}".encode()
        return hashlib.sha256(label).digest()

    return set(sorted((w for w in range(64) if w != exclude), key=order)[:size])


class Ledger:
    def __init__(self, fixture, blocks):
        self.record = fixture
        self.blocks = blocks
        self.transfers = {r[0]: Transfer(*r) for r in fixture["transfers"]}
        self.owners = {}
        self.fees = [0] * 64
        self.grant_batches = sum(tx.sender == -1 for tx in self.transfers.values())
        self.flows = defaultdict(Counter)
        for height, block in enumerate(blocks):
            self.owners[block.mint * 256] = (-1, "mining")
            for rank, mask in block.transfers:
                tx = self.transfers[rank]
                root = rank * 256
                for index, wallet in enumerate(tx.recipients):
                    self.owners[root + index] = (
                        wallet,
                        "grant" if tx.sender == -1 else "recipient",
                    )
                    self.flows[height][wallet] += tx.amount
                self.owners[root + len(tx.recipients)] = (
                    tx.sender,
                    "funder_change" if tx.sender == -1 else "sender_change",
                )
                if tx.sender != -1:
                    self.fees[tx.sender] += tx.fee
                    self.flows[height][tx.sender] -= tx.amount + tx.fee
                assert all(
                    root + i in self.owners
                    for i in range(mask.bit_length())
                    if mask & (1 << i)
                )
        assert sum(self.fees) == fixture["fees"]

    def run(self, adopters, confidential_grants=False):
        receipts = defaultdict(Counter)
        roots = defaultdict(set)
        wallet_credits = defaultdict(Counter)
        award_outputs = {}

        def on_award(height, outpoint, root, amount):
            wallet, kind = self.owners[root]
            receipts[wallet][kind] += amount
            roots[wallet, kind].add(root)
            if wallet >= 0:
                wallet_credits[height][wallet] += amount
            award_outputs[outpoint] = (wallet, amount)

        def confidential(rank):
            sender = self.transfers[rank].sender
            return confidential_grants if sender == -1 else sender in adopters

        if adopters or confidential_grants:
            run = replay(
                self.blocks, None, confidential=confidential, on_award=on_award
            )
        else:
            run = replay(self.blocks, 0, on_award=on_award)
        assert sum(acc.total() for acc in receipts.values()) == run["total"]["payout"]
        assert (
            run["closing_pool"] + run["total"]["payout"] + run["total"]["burn"]
            == run["total"]["fees"]
        )

        # Keep the observed payment schedule. Test end-of-block cash balances
        # and whether historical award inputs still pay the owner the same amount.
        balances = [0] * 64
        negative = set()
        for height in range(len(self.blocks)):
            for wallet in self.flows[height].keys() | wallet_credits[height].keys():
                balances[wallet] += (
                    self.flows[height][wallet] + wallet_credits[height][wallet]
                )
                if balances[wallet] < 0:
                    negative.add(wallet)
        changed = Counter()
        for tx in self.transfers.values():
            if any(
                award_outputs.get(key) != (tx.sender, amt)
                for key, amt in tx.selected_awards
            ):
                changed[tx.sender] += 1
        if not adopters and not confidential_grants:
            assert balances == self.record["closing"]
            assert (
                sum(receipts[i].total() for i in range(64))
                == self.record["wallet_awards"]
            )
            assert not negative and not changed
        return (
            receipts,
            roots,
            negative,
            changed,
            run["total"].get("ct_payments", 0)
            - (self.grant_batches if confidential_grants else 0),
        )


def summarize(wallets, fees, receipts, roots, original, negative, changed):
    gross = sum(fees[i] for i in wallets)
    result = {
        kind: sum(receipts[i][kind] for i in wallets)
        for kind in ("grant", "recipient", "sender_change")
    }
    paid = sum(result.values())
    return dict(
        awards=result,
        gross_fees=gross,
        net_fees=gross - paid,
        all_native_awards_for_same_wallets=sum(original[i].total() for i in wallets),
        linked_roots={
            kind: sum(len(roots[i, kind]) for i in wallets) for kind in result
        },
        wallets_below_zero=len(negative & wallets),
        transactions_with_changed_award_inputs=sum(changed[i] for i in wallets),
    )


def individual_switches(ledger, confidential_grants):
    """Change only the named wallet's route, holding the other 63 fixed."""
    pairs = []
    for wallet in range(64):
        peers = cohort(32, wallet, exclude=wallet)
        pair = {
            "wallet": wallet,
            "gross_fees": ledger.fees[wallet],
            "confidential_grants": confidential_grants,
        }
        for label, group in (("before", peers), ("after", peers | {wallet})):
            receipts, roots, _, changed, _ = ledger.run(group, confidential_grants)
            pair[label] = {
                "awards": dict(receipts[wallet]),
                "linked_ordinary_roots": sum(
                    len(roots[wallet, k]) for k in ("recipient", "sender_change")
                ),
                "payments_with_changed_award_inputs": changed[wallet],
            }
        pairs.append(pair)
    return pairs


def study(blocks, fixture):
    ledger = Ledger(fixture, blocks)
    base = ledger.run(set())
    original = base[0]
    cases = []
    for confidential_grants in (False, True):
        for size in GROUP_SIZES:
            for seed in SEEDS if 0 < size < 64 else (0,):
                adopters = cohort(size, seed)
                receipts, roots, negative, changed, count = (
                    ledger.run(adopters, confidential_grants)
                    if adopters or confidential_grants
                    else base
                )
                cases.append(
                    dict(
                        confidential_grants=confidential_grants,
                        confidential_wallets=size,
                        seed=seed,
                        confidential_payments=count,
                        adopters=summarize(
                            adopters,
                            ledger.fees,
                            receipts,
                            roots,
                            original,
                            negative,
                            changed,
                        ),
                        others=summarize(
                            set(range(64)) - adopters,
                            ledger.fees,
                            receipts,
                            roots,
                            original,
                            negative,
                            changed,
                        ),
                        external_awards=dict(receipts[-1]),
                    )
                )
    return dict(
        wallets=64,
        opening_per_wallet=fixture["opening"][0],
        ordinary_payments=len(fixture["transfers"]) - ledger.grant_batches,
        original_payments_spending_awards=sum(
            bool(t.selected_awards) for t in ledger.transfers.values()
        ),
        original_award_inputs=sum(
            len(t.selected_awards) for t in ledger.transfers.values()
        ),
        native_wallet_awards=fixture["wallet_awards"],
        native_wallet_fees=fixture["fees"],
        external_funding_fees=sum(b.fees for b in blocks) - fixture["fees"],
        runs=cases,
        individual_switches=[
            p for private in (False, True) for p in individual_switches(ledger, private)
        ],
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    with gzip.open(OWNERS, "rt") as src:
        results = study(load_trace(FIXTURE), json.load(src))
    data = json.dumps(results, indent=2, sort_keys=True) + "\n"
    if args.write:
        RESULT.write_text(data)
    else:
        if RESULT.read_text() != data:
            raise SystemExit("Wallet routing results differ")
        report = (DATA.parent / "ct-award-wallet-routing.md").read_text()
        if any(
            "\n" + table(results) + "\n" not in report
            for table in (wallet_table, wallet_switch_table)
        ):
            raise SystemExit("Published wallet routing table differs")


if __name__ == "__main__":
    main()
