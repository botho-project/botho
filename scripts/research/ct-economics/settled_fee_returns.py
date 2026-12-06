"""Reconcile certified rehearsal awards and model equal purchases on the observed draws."""

import argparse
import csv
import json
from collections import Counter
from fractions import Fraction
from pathlib import Path

from merchant_incidence import (
    BTH,
    DIRECTIONS,
    LATER,
    OUTPUTS,
    UNIT,
    exact_invoice,
    read,
    validate,
)

DOCS = Path(__file__).resolve().parents[3] / "docs"
DATA = DOCS / "operations/testnet-stress-evidence"
STUDIES = DOCS / "research/generated"
PREFIX = "2026-12-06-ct-"
BILL = 45 * BTH
OLD = (BTH, 48_293_841_569_792)
BUDGET = [50 * BTH + old for old in OLD]
ROLES = ("payer", "customer", "fresh", "bulk")
HEIGHTS = (17889, 17890, 17891, 18112, 18114)
CAPSULE = DATA / (PREFIX + "fee-draws.json")


def evidence(name):
    return json.loads((DATA / (PREFIX + name + ".json")).read_bytes())


def baskets():
    index = validate(
        read(STUDIES / "ct-merchant-respend.csv.gz"),
        STUDIES / "ct-mixed-invoice-prices.csv",
    )
    for dest in DIRECTIONS:
        for policy in (*OUTPUTS, "flat"):
            checkout, forwarding = [], []
            for old in OLD:
                if policy == "flat":
                    first, second = 2 * UNIT, UNIT
                else:
                    row = index[old, policy, "hidden", BILL, LATER, "same_tags", dest]
                    first = row["checkout_quote_pico"]
                    second = (
                        exact_invoice(
                            BILL, row["ring_factor"], row["destination_factor"]
                        )
                        - BILL
                    )
                assert BILL + first + second < old + 50 * BTH
                checkout.append(first)
                forwarding.append(second)
            yield dest, policy, checkout + forwarding


def fee_menu():
    return sorted({f for _, _, legs in baskets() for f in legs})


def transfers():
    first = evidence("epoch-inventories")["reviewedPayment"]
    yield (
        first["settledHeight"],
        first["tx"],
        "payer",
        "customer",
        first["principalPico"],
        first["feePico"],
    )
    for part in evidence("mixed-invoice")["result"]["parts"]:
        opened = part["verified"]["opened"]
        principal = sum(o["amount"] for o in opened if o["wallet"] == "customer")
        yield (
            part["height"],
            part["tx"],
            "payer",
            "customer",
            principal,
            part["verified"]["fee"],
        )
    merchant = evidence("merchant-incidence")["result"]
    for p in (merchant["payment"], merchant["ordinaryControl"]["payment"]):
        yield (
            p["height"],
            p["tx"],
            p["sender"],
            p["recipient"],
            p["quote"]["amount"],
            p["quote"]["fee"],
        )


def outpoint(tx, index):
    return tx + index.to_bytes(4, "little").hex()


def opening_notes(path):
    rings = evidence("invoice-rings")["rings"]
    native = next(r for r in rings if r["height"] == 17282)
    catalog = {outpoint(m["id"], m["index"]) for m in native["members"]}
    with path.open() as f:
        rows = list(csv.DictReader(f))
    pairs = []
    for i, old in enumerate(OLD):
        note = next(r for r in rings if r["notePico"] == old)
        native_h = native["height"] + i
        pair = []
        for r in rows:
            key = outpoint(r["id"], int(r["index"]))
            if key == outpoint(note["real"]["id"], note["real"]["index"]):
                assert (int(r["epoch"]), int(r["height"]), int(r["amount_pico"])) == (
                    0,
                    note["height"],
                    old,
                )
                pair.append(("receipt", key))
            if int(r["height"]) == native_h and key in catalog:
                assert (int(r["epoch"]), int(r["amount_pico"])) == (1, 50 * BTH)
                pair.append(("reward", key))
        assert len(pair) == 2 and len(dict(pair)) == 2
        pairs.append(dict(pair))
    assert len({k for p in pairs for k in p.values()}) == 4
    return pairs


def extract(raw):
    owners = json.loads((raw / "owners.json").read_bytes())
    draws = json.loads((raw / "draws.json").read_bytes())
    pairs = opening_notes(raw / "payer.csv")
    fees = fee_menu()
    assert [d["height"] for d in draws] == list(HEIGHTS)
    result = []
    seen = set()
    for d, (h, tx, sender, recipient, principal, fee) in zip(
        draws, transfers(), strict=True
    ):
        assert (d["height"], d["tx"], d["fees"]) == (h, tx, fee)
        assert int(d["reserve"]) == d["emission"] == int(d["carry"]) == 0
        assert int(d["beforeCap"]) == d["paid"] < d["cap"]
        assert d["paid"] == fee * 4 // 5 and fee == d["burn"] + d["paid"]
        members = set(d["members"])
        assert len(members) == len(d["members"])
        counts = Counter()
        for key in members:
            o = owners[key]
            assert 720 <= h - o["height"] <= 10_000 and o["owner"] in ROLES
            counts[o["owner"], o["kind"]] += 1
        seen.update(members)
        wins = []
        for w in d["winners"]:
            source, award = owners[w["source"]], owners[w["award"]]
            assert w["source"] in members and w["award"] not in members
            assert (
                award["kind"],
                award["height"],
                award["amount"],
                award["owner"],
            ) == ("award", h, w["pico"], source["owner"])
            seen.add(w["award"])
            wins.append(dict(**w, owner=award["owner"], sourceKind=source["kind"]))
        assert len({w["source"] for w in wins}) == len(wins) == 4
        for pair in pairs:
            assert owners[pair["reward"]]["amount"] == 50 * BTH
            assert (
                owners[pair["reward"]]["owner"] == "payer"
                and owners[pair["reward"]]["kind"] == "reward"
            )
            assert pair["receipt"] not in members
        assert sorted(map(int, d["repriced"])) == fees
        result.append(
            dict(
                height=h,
                tx=tx,
                block=d["tip"],
                seed=d["seed"],
                sender=sender,
                recipient=recipient,
                principal=principal,
                fees=fee,
                paid=d["paid"],
                burn=d["burn"],
                members=len(members),
                cap=d["cap"],
                counts={
                    role: {
                        kind: counts[role, kind]
                        for kind in ("reward", "award", "nativePayment")
                    }
                    for role in ROLES
                },
                winners=wins,
                repriced=d["repriced"],
                basketTickets=[int(p["reward"] in members) for p in pairs],
            )
        )
    assert seen == set(owners)
    return dict(
        opening=17885,
        closing=18114,
        baskets=pairs,
        uniqueOutpoints=len(seen),
        draws=result,
    )


def percentage(x):
    return f"{float(x) * 100:.3f}%"


def tables(data):
    draws = data["draws"]
    assert [d["height"] for d in draws] == list(HEIGHTS)
    assert [d["basketTickets"] for d in draws] == [[0, 0]] * 3 + [[1, 1]] * 2
    assert len({v for pair in data["baskets"] for v in pair.values()}) == 4
    paid_by, awards, wins = Counter(), Counter(), Counter()
    for d, (h, tx, sender, recipient, principal, fee) in zip(
        draws, transfers(), strict=True
    ):
        assert (
            d["height"],
            d["tx"],
            d["sender"],
            d["recipient"],
            d["principal"],
            d["fees"],
        ) == (h, tx, sender, recipient, principal, fee)
        assert sum(sum(c.values()) for c in d["counts"].values()) == d["members"]
        assert (
            fee == d["paid"] + d["burn"]
            and sum(w["pico"] for w in d["winners"]) == d["paid"]
        )
        assert (
            len({w["award"] for w in d["winners"]})
            == len({w["source"] for w in d["winners"]})
            == 4
        )
        assert d["cap"] == 50 * BTH and d["paid"] == fee * 4 // 5
        per_winner, remainder = divmod(d["paid"], 4)
        assert [w["pico"] for w in d["winners"]] == [per_winner] * 3 + [
            per_winner + remainder
        ]
        paid_by[sender] += fee
        for w in d["winners"]:
            awards[w["owner"]] += w["pico"]
            wins[w["owner"]] += 1
    assert sum(paid_by.values()) - sum(awards.values()) == sum(d["burn"] for d in draws)
    yield "| Rehearsal wallet | Fees paid (BTH) | Awards | Awards recovered (BTH) | Fees less awards (BTH) |"
    yield "|---|---:|---:|---:|---:|"
    for r in ROLES:
        yield f"| {r} | {paid_by[r] / BTH:.9f} | {wins[r]} | {awards[r] / BTH:.9f} | {(paid_by[r] - awards[r]) / BTH:.9f} |"
    yield ""
    yield "| Block | Fee (BTH) | Eligible tickets | Original buyer's tickets | Supplier-miner's tickets | Awards to buyer / supplier-miner |"
    yield "|---:|---:|---:|---:|---:|---:|"
    for d in draws:
        n = Counter(w["owner"] for w in d["winners"])
        yield f"| {d['height']} | {d['fees'] / BTH:.9f} | {d['members']} | {sum(d['counts']['payer'].values())} | {sum(d['counts']['bulk'].values())} | {n['payer']} / {n['bulk']} |"
    yield ""
    yield "| Supplier tags | Checkout tags | Smaller budget net rate | Larger budget net rate | Expected award per buyer (BTH) | Extra share of other awards needed for parity |"
    yield "|---|---|---:|---:|---:|---:|"
    for dest, policy, rate, refund, share in household_costs(data):
        yield f"| {dest} | {policy} | {percentage(rate[0])} | {percentage(rate[1])} | {float(refund / BTH):.9f} | {percentage(share)} |"


def household_costs(data):
    draws = data["draws"]
    for dest, policy, legs in baskets():
        gross = [legs[i] + legs[i + 2] for i in range(2)]
        refunds = [Fraction(), Fraction()]
        pool = 0
        for fee, d in zip(legs, draws[1:], strict=True):
            shares = d["repriced"][str(fee)]
            per, rem = divmod(fee * 4 // 5, 4)
            assert shares == [per, per, per, per + rem] and sum(shares) < d["cap"]
            pool += sum(shares)
            for i in range(2):
                refunds[i] += Fraction(
                    d["basketTickets"][i] * sum(shares), d["members"]
                )
                assert data["baskets"][i]["reward"] not in {
                    w["source"] for w in d["winners"]
                }
        net = [g - r for g, r in zip(gross, refunds)]
        rate = [n / b for n, b in zip(net, BUDGET)]
        gap = max(0, net[0] - rate[1] * BUDGET[0])
        share = gap / (pool - sum(refunds))
        assert refunds[0] == refunds[1]
        yield dest, policy, rate, refunds[0], share


def privacy_table():
    # Give an observer the two possible funding baskets and the policy, but
    # neither wallet's openings nor an attributed lottery award.
    with (STUDIES / "ct-mixed-invoice-prices.csv").open() as f:
        tags = {
            (int(r["old_pico"]), r["output_policy"]): (
                int(r["old_ppm"]),
                int(r["new_ppm"]),
            )
            for r in csv.DictReader(f)
            if r["rule"] == "hidden"
        }
    yield "| Checkout tags | Can the checkout fee distinguish the two budgets? | Can the fee and public tags distinguish them? | Fee and tags plus linked supplier fee |"
    yield "|---|---|---|---|"
    for dest, policy, legs in baskets():
        if dest != "background":
            continue
        # The flat control has a fixed public background tag on both outputs.
        public = [tags[old, policy] if policy != "flat" else (0, 0) for old in OLD]
        fee = legs[0] != legs[1]
        view = fee or public[0] != public[1]
        linked = view or legs[2] != legs[3]
        cells = ["Yes" if different else "No" for different in (fee, view, linked)]
        yield "| " + " | ".join([policy, *cells]) + " |"


def main():
    p = argparse.ArgumentParser(description=__doc__)
    subs = p.add_subparsers(dest="cmd", required=True)
    subs.add_parser("menu")
    extract_cmd = subs.add_parser("extract")
    extract_cmd.add_argument("raw", type=Path)
    check = subs.add_parser("report")
    check.add_argument("--check", type=Path)
    args = p.parse_args()
    if args.cmd == "menu":
        print(json.dumps(fee_menu()))
    elif args.cmd == "extract":
        print(json.dumps(extract(args.raw), indent=2, sort_keys=True))
    else:
        output = "\n".join(
            [*tables(json.loads(CAPSULE.read_bytes())), "", *privacy_table()]
        )
        if args.check:
            assert (
                output
                == args.check.read_text()
                .split("<!-- tables -->\n")[1]
                .split("\n<!-- /tables -->")[0]
            )
        else:
            print(output)


if __name__ == "__main__":
    main()
