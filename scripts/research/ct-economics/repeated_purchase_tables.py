"""Check the funded wallet sequences and calculate the published cohort tables."""
import argparse
import csv
import gzip
from collections import Counter, defaultdict
from pathlib import Path

from wallet_fee_visibility import information


BTH = 10**12
UNITS = (250_000_000_000, 125_000_000_000, 25_000_000_000)
STREAM = ("unit_pico", "prior_traffic", "ongoing_origin_traffic", "wealth_bth", "inventory",
          "cadence_blocks", "amount_pico", "cap_pico", "seed")


def read_rows(path):
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt", newline="") as source:
        for row in csv.DictReader(source):
            yield {k: (v if k in ("inventory", "result") else int(v)) for k, v in row.items()}


def first_offer_lookup(path):
    result = {}
    with path.open(newline="") as source:
        for r in csv.DictReader(source):
            key = (int(r["extra_payments_per_block"]), int(r["wealth_bth"]), r["inventory"],
                   int(r["amount_pico"]), int(r["seed"]))
            result[key + (0,)] = (int(r["original_inputs"]), int(r["original_fee_pico"]))
            result[key + (int(r["cap_pico"]),)] = (int(r["candidate_inputs"]), int(r["candidate_fee_pico"]))
    return result


def check(rows, one_shot):
    last = {}
    for r in rows:
        key = tuple(r[k] for k in STREAM)
        round_no, before = last.get(key, (0, r["wealth_bth"] * BTH))
        paid = r["result"] == "paid"
        assert r["round"] == round_no + 1
        assert r["quote_height"] == 17_290 + round_no * r["cadence_blocks"]
        assert r["balance_pico"] == before - int(paid) * (r["amount_pico"] + r["fee_pico"])
        assert 0 <= r["prior_change_inputs"] <= r["inputs"] <= 16
        if paid:
            assert r["inputs"] > 0 and r["fee_pico"] > 0
            assert r["cap_pico"] == 0 or r["fee_pico"] <= r["cap_pico"]
            assert r["change_pico"] <= r["balance_pico"]
        else:
            assert r["result"] in ("over_ceiling", "no_funding_set")
            assert r["fee_pico"] == r["change_pico"] == r["inputs"] == 0
        if round_no == 0 and r["unit_pico"] == UNITS[0]:
            key0 = tuple(r[k] for k in ("prior_traffic", "wealth_bth", "inventory", "amount_pico", "seed", "cap_pico"))
            assert (r["inputs"], r["fee_pico"]) == one_shot[key0]
        last[key] = (round_no + 1, r["balance_pico"])
    assert len(rows) == 92_160 and len(last) == 7_680
    assert all(round_no == 12 for round_no, _ in last.values())


def pooled_cell(panel, wealth):
    cohort = [r for r in panel if r["wealth_bth"] == wealth]
    paid = [r for r in cohort if r["inputs"]]
    volume = sum(r["amount_pico"] for r in paid)
    fee = sum(r["fee_pico"] for r in paid)
    rate = f"{100 * fee / volume:.2f}%" if volume else "—"
    return f"{len(paid):,} / {len(cohort):,}", rate


def cohort_cells(panel):
    small, small_rate = pooled_cell(panel, 100)
    large, large_rate = pooled_cell(panel, 1000)
    observed = [(r["wealth_bth"], (r["fee_pico"], r["inputs"], 1 + int(r["change_pico"] > 0)))
                for r in panel if r["inputs"]]
    bits = f"{information(observed):.3f}" if observed else "—"
    return f"{small} | {large} | {small_rate} | {large_rate} | {bits}"


def price_rows(rows):
    for amount in (BTH, 5 * BTH):
        for unit in UNITS:
            panel = [r for r in rows if r["amount_pico"] == amount and r["cap_pico"] == amount // 10
                     and r["unit_pico"] == unit]
            yield f"| {amount // BTH} BTH | {unit / BTH:g} BTH | {cohort_cells(panel)} |"


def inventory_rows(rows):
    panel = [r for r in rows if r["unit_pico"] == UNITS[-1] and r["amount_pico"] == 5 * BTH
             and r["cap_pico"] == BTH // 2]
    for inventory, label in (("one_output", "One output"), ("ten_equal", "Ten equal outputs"),
                             ("ten_bth_outputs", "10 BTH per output"),
                             ("reserve_and_change", "Ten small receipts and a reserve")):
        part = [r for r in panel if r["inventory"] == inventory]
        a, ar = pooled_cell(part, 100)
        b, br = pooled_cell(part, 1000)
        yield f"| {label} | {a} | {b} | {ar} | {br} |"


def two_inventory_sensitivity(rows):
    totals = defaultdict(Counter)
    for r in rows:
        if r["unit_pico"] == UNITS[-1] and r["amount_pico"] == 5 * BTH and r["cap_pico"] == BTH // 2:
            g = totals[r["wealth_bth"], r["inventory"]]
            g["attempts"] += 1
            g["paid"] += int(r["inputs"] > 0)
            g["fees"] += r["fee_pico"]
    paid_crossing = scheduled_crossing = None
    for share in range(101):
        cohorts = []
        for wealth in (100, 1000):
            single, ten = totals[wealth, "one_output"], totals[wealth, "ten_equal"]
            assert single["attempts"] == ten["attempts"] == 768
            cohorts.append({k: (100 - share) * single[k] + share * ten[k] for k in single})
        low, high = cohorts
        if paid_crossing is None and high["fees"] * low["paid"] > low["fees"] * high["paid"]:
            paid_crossing = share
        if scheduled_crossing is None and high["fees"] > low["fees"]:
            scheduled_crossing = share
    yield f"| Fee percentage on completed purchases | {paid_crossing}% |"
    yield f"| Total fees over the twelve scheduled purchases | {scheduled_crossing}% |"


def history_rows(rows):
    for cap, label in ((0, "No ceiling"), (510_000_000_000, "0.51 BTH")):
        panel = [r for r in rows if r["unit_pico"] == UNITS[0] and r["amount_pico"] == BTH and r["cap_pico"] == cap]
        for first, period in ((True, "First"), (False, "Following eleven")):
            part = [r for r in panel if (r["round"] == 1) == first]
            yield f"| {label} | {period} | {cohort_cells(part)} |"


def charged_units_rows(rows):
    for amount in (BTH, 5 * BTH):
        for unit in UNITS:
            panel = [r for r in rows if r["amount_pico"] == amount and r["cap_pico"] == amount // 10
                     and r["unit_pico"] == unit]
            paid = [r for r in panel if r["inputs"]]
            reasons = Counter(r["result"] for r in panel)
            units = sum(max(r["inputs"], 1 + int(r["change_pico"] > 0)) for r in paid)
            fees = sum(r["fee_pico"] for r in paid)
            surcharge = fees - units * unit
            assert surcharge >= 0
            yield (f"| {amount // BTH} BTH | {unit / BTH:g} BTH | {len(paid):,}"
                   f" | {reasons['over_ceiling']:,} | {reasons['no_funding_set']:,} | {units:,}"
                   f" | {100 * fees / len(panel) / BTH:.3f} | {100 * surcharge / len(panel) / BTH:.3f} |")


def public_observation_rows(rows):
    for unit in UNITS:
        payments = [r for r in rows if r["unit_pico"] == unit and r["amount_pico"] == 5 * BTH
                    and r["cap_pico"] == BTH // 2 and r["inputs"]]
        fee, shape, both = [], [], []
        for r in payments:
            cohort = r["wealth_bth"]
            counts = r["inputs"], 1 + int(r["change_pico"] > 0)
            fee.append((cohort, r["fee_pico"]))
            shape.append((cohort, counts))
            both.append((cohort, (r["fee_pico"], counts)))
        yield (f"| {unit / BTH:g} BTH | {len(payments):,} | {information(fee):.3f} | "
               f"{information(shape):.3f} | {information(both):.3f} |")


def change_rows(rows):
    groups = defaultdict(Counter)
    for r in rows:
        if r["unit_pico"] == UNITS[0] and r["amount_pico"] == BTH:
            group = groups[r["cadence_blocks"], r["ongoing_origin_traffic"], r["cap_pico"]]
            group["attempts"] += 1
            group["paid"] += int(r["inputs"] > 0)
            group["change"] += int(r["prior_change_inputs"] > 0)
    for cadence in (12, 200):
        for traffic in (0, 3):
            cells = []
            for cap in (0, 510_000_000_000):
                g = groups[cadence, traffic, cap]
                assert g["attempts"] == 1536
                cells.extend((f'{g["paid"]:,}', f'{g["change"]:,}'))
            yield f"| {cadence} | {traffic} | " + " | ".join(cells) + " |"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--one-shot", type=Path, default=Path(__file__).resolve().parents[3] /
                        "docs/research/generated/ct-wallet-fee-limit-quotes.csv")
    parser.add_argument("--check-report", type=Path)
    args = parser.parse_args()
    rows = list(read_rows(args.csv))
    check(rows, first_offer_lookup(args.one_shot))
    for generate in (price_rows, inventory_rows, history_rows, change_rows, charged_units_rows,
                     public_observation_rows, two_inventory_sensitivity):
        table = "\n".join(generate(rows))
        print(table, end="\n\n")
        if args.check_report and table not in args.check_report.read_text():
            raise SystemExit("Published repeated-purchase table differs from replay")
