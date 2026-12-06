"""Reconcile the funded market and summarize paid fees, access and public observations."""
import argparse
import csv
import gzip
from collections import Counter
from itertools import groupby
from pathlib import Path

from wallet_fee_visibility import information

BTH = 10**12
AMOUNT = 5 * BTH
CAP = AMOUNT // 10
UNITS = (250_000_000_000, 125_000_000_000, 25_000_000_000)
INVENTORIES = (("one_output", "One output"), ("ten_equal", "Ten equal outputs"),
               ("ten_bth_outputs", "10 BTH per output"))
MARKET = ("unit_pico", "inventory", "recycle", "batch", "small_cap_pico", "large_cap_pico", "seed")


def load(path):
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt", newline="") as f:
        return [{k: (v if k in {"inventory", "result"} else int(v)) for k, v in row.items()}
                for row in csv.DictReader(f)]


def check(rows):
    markets = set()
    for key, group in groupby(rows, key=lambda row: tuple(row[k] for k in MARKET)):
        assert key not in markets
        markets.add(key)
        unit, inventory, recycle, batch, small_cap, large_cap, seed = key
        assert unit in UNITS and inventory in dict(INVENTORIES)
        assert recycle in (0, 1) and batch in (0, 1) and small_cap in (0, CAP) and large_cap in (0, CAP) and 0 <= seed < 8
        balances = [100 * BTH, 1000 * BTH] * 8
        issued = sum(balances)
        fees = merchant = 0
        rounds = []
        for turn, data in groupby(group, key=lambda row: row["round"]):
            orders = list(data)
            rounds.append(turn)
            assert [r["wallet"] for r in orders] == list(range(16))
            shift = 1 + (turn - 1 + seed) % 15
            for w, r in enumerate(orders):
                assert r["wealth_bth"] == (100 if w % 2 == 0 else 1000)
                slot = (w - (turn - 1) - seed) % 16
                assert r["height"] == 17_290 + 80 * (turn - 1) + (0 if batch else 5 * slot)
                cap = (small_cap, large_cap)[w % 2]
                paid = r["result"] == "paid"
                assert paid == (r["inputs"] > 0)
                assert r["payment_inputs"] + r["change_inputs"] <= r["inputs"] <= 16
                if paid:
                    assert r["fee_pico"] >= unit * max(r["inputs"], 1 + (r["change_pico"] > 0))
                    assert not cap or r["fee_pico"] <= cap
                else:
                    assert r["result"] in ("no_funding_set", "over_ceiling")
                    assert r["fee_pico"] == r["change_pico"] == 0
                buyer = orders[(w - shift) % 16]
                incoming = AMOUNT if recycle and buyer["result"] == "paid" else 0
                assert r["received_pico"] == incoming
                assert recycle or r["payment_inputs"] == 0
                balances[w] += incoming - paid * AMOUNT - r["fee_pico"]
                assert balances[w] == r["balance_pico"] >= 0
                fees += r["fee_pico"]
                merchant += (not recycle) * paid * AMOUNT
            assert all(r["market_fees_pico"] == fees and r["merchant_receipts_pico"] == merchant
                       for r in orders)
            assert sum(balances) + fees + merchant == issued
        assert rounds == list(range(1, 13))
    assert len(markets) == 1152 and len(rows) == 221_184


def access_table(rows):
    for unit in UNITS:
        for batch in (0, 1):
            panel = [r for r in rows if r["unit_pico"] == unit and r["small_cap_pico"] == r["large_cap_pico"] == CAP and r["batch"] == batch]
            flows = [[r for r in panel if r["recycle"] == v] for v in (0, 1)]
            assert [len(g) for g in flows] == [4608, 4608]
            outside, inside = [sum(r["result"] == "paid" for r in g) for g in flows]
            spent_receipts = sum(r["payment_inputs"] > 0 for r in flows[1])
            spent_change = sum(r["change_inputs"] > 0 for r in flows[1])
            differences = [sum((1 if r["recycle"] else -1) for r in panel
                               if r["seed"] == s and r["result"] == "paid") for s in range(8)]
            timing = "Same block" if batch else "Five blocks apart"
            yield (f"| {unit / BTH:g} | {timing} | {outside:,} | {inside:,} | {spent_receipts:,} | {spent_change:,} | "
                   f"{min(differences):+d} to {max(differences):+d} |")


def incidence_table(rows):
    for unit in UNITS:
        for inventory, label in INVENTORIES:
            panel = [r for r in rows if r["unit_pico"] == unit and r["small_cap_pico"] == r["large_cap_pico"] == CAP
                     and r["recycle"] and r["inventory"] == inventory]
            cells = []
            observed = []
            for wealth in (100, 1000):
                cohort = [r for r in panel if r["wealth_bth"] == wealth]
                assert len(cohort) == 1536
                paid = [r for r in cohort if r["inputs"]]
                rate = sum(r["fee_pico"] for r in paid) / (AMOUNT * len(paid)) if paid else None
                cells += [f"{len(paid):,}", f"{rate:.2%}" if rate is not None else "—"]
                observed.extend((wealth, (r["fee_pico"], r["inputs"], 1 + (r["change_pico"] > 0))) for r in paid)
            fees = [(wealth, counts[0]) for wealth, counts in observed]
            for view in (fees, observed):
                cells.append(f"{information(view):.3f}" if view else "—")
            yield f"| {unit / BTH:g} | {label} | " + " | ".join(cells) + " |"


def held_out_scores(panel, observe):
    """Each seed is evaluated once using frequencies learned on the other seven."""
    folds = [Counter() for _ in range(8)]
    for row in panel:
        key = observe(row)
        folds[row["seed"]][key, row["wealth_bth"]] += 1
    all_counts = sum(folds, Counter())
    # Balance the cohorts so that a difference in completion rates alone gives
    # no advantage. Give half-credit to ties, including unseen public values.
    scores = []
    for test in folds:
        train = all_counts - test
        trained = {group: sum(n for (_, wealth), n in train.items() if wealth == group)
                   for group in (100, 1000)}
        tested = Counter()
        credits = Counter()
        for (key, group), count in test.items():
            small = train[key, 100] * trained[1000]
            large = train[key, 1000] * trained[100]
            credit = 0.5 if small == large else (group == 100) == (small > large)
            tested[group] += count
            credits[group] += count * credit
        scores.append(sum(credits[group] / tested[group] for group in (100, 1000)) / 2)
    return sum(scores) / len(scores)


def prediction_table(rows):
    # The pooled case never exposes the household's inventory category.
    groups = [*INVENTORIES, (None, "All three pooled")]
    for name, label in groups:
        cells = []
        for unit in (UNITS[0], UNITS[-1]):
            panel = [r for r in rows if r["unit_pico"] == unit and r["inputs"] and r["recycle"]
                     and r["small_cap_pico"] == r["large_cap_pico"] == CAP
                     and (name is None or r["inventory"] == name)]
            for observe in (lambda r: r["fee_pico"],
                            lambda r: (r["fee_pico"], r["inputs"], 1 + (r["change_pico"] > 0))):
                cells.append(f"{held_out_scores(panel, observe):.2%}")
        yield f"| {label} | " + " | ".join(cells) + " |"


def counterparty_table(rows):
    for flow in (0, 1):
        destination = "Participating wallets" if flow else "Passive merchants"
        for small_cap, large_cap, label in ((0, 0, "Neither"), (CAP, 0, "Smaller"),
                                           (0, CAP, "Larger"), (CAP, CAP, "Both")):
            panel = [r for r in rows if r["unit_pico"] == UNITS[-1] and r["recycle"] == flow
                     and r["small_cap_pico"] == small_cap and r["large_cap_pico"] == large_cap]
            cells = []
            for wealth in (100, 1000):
                outcomes = Counter(r["result"] for r in panel if r["wealth_bth"] == wealth)
                assert sum(outcomes.values()) == 4608
                cells.extend(f"{outcomes[k]:,}" for k in ("paid", "over_ceiling", "no_funding_set"))
            yield f"| {destination} | {label} | " + " | ".join(cells) + " |"


def first_block_table(rows):
    # Passive merchants isolate the effect of other wallets on public ring
    # members. Pair each opening inventory and random draw across the two arms.
    selected = [r for r in rows if r["unit_pico"] == UNITS[-1] and r["inventory"] == "one_output"
                and r["batch"] and not r["recycle"] and not r["small_cap_pico"]]
    for seed in range(8):
        cells = []
        for cap in (0, CAP):
            funded = [r for r in selected if r["seed"] == seed and r["large_cap_pico"] == cap and r["inputs"]]
            outputs = sum(1 + (r["change_pico"] > 0) for r in funded if r["round"] == 1)
            second = sum(r["round"] == 2 and r["wealth_bth"] == 100 for r in funded)
            cells.extend((str(outputs), str(second)))
        yield f"| {seed} | " + " | ".join(cells) + " |"


def balances_table(rows):
    for inventory, label in INVENTORIES:
        for batch in (0, 1):
            panel = [r for r in rows if r["unit_pico"] == UNITS[-1] and r["small_cap_pico"] == r["large_cap_pico"] == CAP
                     and r["recycle"] and r["inventory"] == inventory and r["batch"] == batch]
            fees = sum(r["fee_pico"] for r in panel) / BTH / 8
            cells = []
            for wealth in (100, 1000):
                cohort = [r for r in panel if r["wealth_bth"] == wealth]
                outgoing = sum(AMOUNT for r in cohort if r["inputs"])
                incoming = sum(r["received_pico"] for r in cohort)
                change = sum(r["balance_pico"]-wealth*BTH for r in cohort if r["round"] == 12)
                cohort_fees = sum(r["fee_pico"] for r in cohort)
                assert incoming - outgoing - cohort_fees == change
                cells += [f"{(incoming-outgoing)/BTH/8:+.2f}", f"{cohort_fees/BTH/8:.2f}"]
            timing = "Same block" if batch else "Five blocks apart"
            yield f"| {label} | {timing} | " + " | ".join(cells) + f" | {fees:.2f} |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    rows = load(args.csv)
    check(rows)
    for make in (access_table, incidence_table, counterparty_table, first_block_table, balances_table, prediction_table):
        result = "\n".join(make(rows))
        print(result, end="\n\n")
        if args.check_report and result not in args.check_report.read_text():
            raise SystemExit("Published funded-market table differs from replay")
