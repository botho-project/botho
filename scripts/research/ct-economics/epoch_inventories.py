"""Check the wallet quotes and integrate over an explicit distribution of origin holdings."""
import argparse
import csv
import gzip
import math
from collections import Counter, defaultdict
from pathlib import Path

BTH = 10**12
NOTE = 50 * BTH
SEEDS = 64
COHORTS = (2, 20)
LABEL = {"one": "1 BTH", "five": "5 BTH", "twenty_five": "25 BTH", "seventy_five": "75 BTH",
         "half": "Half the balance", "three_quarters": "Three quarters"}
CAPS = {"none": "None", "percent": "10%", "fixed": "0.65 BTH"}


def read(path):
    panels = defaultdict(list)
    seen = set()
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt", newline="") as f:
        for raw in csv.DictReader(f):
            r = {k: (s if k == "order" else int(s)) for k, s in raw.items()}
            n, k, seed, order = (r[field] for field in ("notes", "old_notes", "seed", "order"))
            assert n in COHORTS and 0 <= k <= n and 0 <= seed < SEEDS
            amounts = {"one": BTH, "five": 5*BTH, "twenty_five": 25*BTH, "seventy_five": 75*BTH,
                       "half": NOTE*n//2, "three_quarters": 3*NOTE*n//4}
            assert order in LABEL and (order != "three_quarters" or n == 20)
            amount, cap = r["amount_pico"], r["cap_pico"]
            assert amount == amounts[order]
            mode = {0: "none", amount//10: "percent", 65*BTH//100: "fixed"}[cap]
            key = n, k, seed, order, mode
            assert key not in seen
            seen.add(key)
            epoch, inputs, fee = r["epoch"], r["inputs"], r["fee_pico"]
            assert epoch in (-1, 0, 1) and (epoch == -1) == (inputs == 0) == (fee == 0)
            if fee:
                assert 1 <= inputs <= min(16, (k,n-k)[epoch])
                assert amount + fee <= NOTE*inputs and (not cap or fee <= cap)
                assert fee >= BTH//4 * max(inputs, 1 + (amount + fee < NOTE*inputs))
            if r["old_fee"]:
                assert epoch == 0 and fee == r["old_fee"]
            for side, notes in (("old",k), ("new",n-k)):
                charge = r[side+"_fee"]
                if charge:
                    assert amount+charge <= NOTE*min(notes,16) and (not cap or charge <= cap)
            old_amount = amount*k//n
            old_budget = cap*k//n
            for part, budget, count, charge in (
                (old_amount,old_budget,k,r["split_old_fee"]),
                (amount-old_amount,cap-old_budget,n-k,r["split_new_fee"]),
            ):
                if charge:
                    assert 0 < k < n and part + charge <= NOTE*min(count,16) and (not cap or charge <= budget)
            panels[order,mode,n].append(r)
    assert len(seen) == SEEDS*3*(3*5+21*6)
    return panels


def population(rows, numerator, denominator, batch="individual"):
    # The integer weights have the same denominator for both cohorts, even
    # though the number of possible older-note counts differs between them.
    n = rows[0]["notes"]
    size = {"individual": 1, "pairs": 2, "two_events": n//2, "one_event": n}[batch]
    events = n//size
    for r in rows:
        count, extra = divmod(r["old_notes"],size)
        if extra:
            continue
        weight = (math.comb(events,count) * numerator**count * (denominator-numerator)**(events-count)
                  * denominator**(20-events))
        yield r, weight


def summary(rows, p=(1,2), batch="individual"):
    s = Counter()
    for r,w in population(rows,*p,batch):
        s["orders"] += w
        if r["fee_pico"]:
            s["paid"] += w
            s["old"] += w*(r["epoch"] == 0)
            s["fees"] += w*r["fee_pico"]
            s["delivered"] += w*r["amount_pico"]
        elif r["split_old_fee"] and r["split_new_fee"]:
            s["two_only"] += w
    assert s["orders"] == SEEDS*p[1]**20
    return s


def percent(a,b):
    return f"{a/b:.2%}" if b else "—"


def information(panels, order, mode, p, view, batch="individual"):
    cells = Counter()
    for n in COHORTS:
        for r,w in population(panels[order,mode,n],*p,batch):
            if r["fee_pico"]:
                cells[n,tuple(r[k] for k in view)] += w
    total = sum(cells.values())
    group, field = Counter(), Counter()
    for (n,o),w in cells.items():
        group[n] += w
        field[o] += w
    return sum(w/total*math.log2(w*total/(group[n]*field[o])) for (n,o),w in cells.items())


def invoice_table(panels):
    for order,mode in (("one","none"), ("one","percent"), ("five","percent"), ("twenty_five","none"),
                       ("twenty_five","fixed"), ("seventy_five","none"), ("seventy_five","fixed"), ("half","none")):
        cells = []
        for n in COHORTS:
            s = summary(panels[order,mode,n])
            cells.extend([percent(s["paid"],s["orders"]), percent(s["fees"],s["delivered"]), percent(s["two_only"],s["orders"])])
        yield f"| {LABEL[order]} | {CAPS[mode]} | " + " | ".join(cells) + " |"


def origin_table(panels):
    for p in ((1,4), (1,2), (3,4)):
        for mode in ("none","fixed"):
            cells = []
            for n in COHORTS:
                s = summary(panels["twenty_five",mode,n],p)
                cells.extend([percent(s["paid"],s["orders"]), percent(s["old"],s["paid"])])
            for view in (("fee_pico",), ("epoch",), ("epoch","fee_pico","inputs")):
                cells.append(f'{information(panels,"twenty_five",mode,p,view):.3f}')
            yield f"| {p[0]/p[1]:.0%} | {CAPS[mode]} | " + " | ".join(cells) + " |"


def acquisition_table(panels):
    for batch,label in (("individual","Each note separately"),("pairs","Notes in pairs"),
                        ("two_events","Two equal receipts per household"),("one_event","One receipt per household")):
        cells=[]
        for n in COHORTS:
            full=summary(panels["twenty_five","none",n],batch=batch)
            ceiling=summary(panels["twenty_five","fixed",n],batch=batch)
            large_order=summary(panels["seventy_five","none",n],batch=batch)
            cells.extend([percent(full["old"],full["paid"]),percent(ceiling["paid"],ceiling["orders"]),
                          percent(large_order["paid"],large_order["orders"])])
        bits=information(panels,"twenty_five","none",(1,2),("epoch",),batch)
        yield f"| {label} | " + " | ".join(cells) + f" | {bits:.3f} |"


def quote_order_table(panels):
    for p in ((1,4),(1,2),(3,4)):
        totals=[Counter(),Counter()]
        for n in COHORTS:
            for r,w in population(panels["twenty_five","none",n],*p):
                options=[(r[key],epoch) for epoch,key in enumerate(("old_fee","new_fee")) if r[key]]
                assert options
                first, cheapest = options[0], min(options)
                assert first==(r["fee_pico"],r["epoch"])
                for tally,(fee,epoch) in zip(totals,(first,cheapest)):
                    tally[n,"orders"]+=w
                    tally[n,"old"]+=w*(epoch==0)
                    tally[n,"fees"]+=w*fee
        for name,tally in zip(("Older first","Lower fee first"),totals):
            cells=[]
            for n in COHORTS:
                orders=tally[n,"orders"]
                assert orders==SEEDS*p[1]**20
                cells.extend([percent(tally[n,"old"],orders),f'{tally[n,"fees"]/orders/BTH:.6f}'])
            yield f"| {p[0]/p[1]:.0%} | {name} | " + " | ".join(cells) + " |"


def split_table(panels):
    for n in COHORTS:
        for order in (("half","seventy_five") if n == 2 else ("half","three_quarters")):
            rows = [r for r in panels[order,"none",n] if 2*r["old_notes"] == n]
            assert len(rows) == SEEDS
            one = sum(r["fee_pico"] > 0 for r in rows)
            both = [r for r in rows if r["split_old_fee"] and r["split_new_fee"]]
            only = sum(not r["fee_pico"] for r in both)
            total = sum(r["split_old_fee"]+r["split_new_fee"] for r in both)
            average = f"{total/len(both)/BTH:.6f}" if both else "—"
            yield f'| {n*50:,} | {rows[0]["amount_pico"]//BTH:,} | {one}/{SEEDS} | {len(both)}/{SEEDS} | {only}/{SEEDS} | {average} |'


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv",type=Path)
    parser.add_argument("--check-report",type=Path)
    args = parser.parse_args()
    panels = read(args.csv)
    for make in (invoice_table,origin_table,acquisition_table,quote_order_table,split_table):
        table = "\n".join(make(panels))
        print(table,end="\n\n")
        if args.check_report and table not in args.check_report.read_text():
            raise SystemExit("Published origin inventory table differs from the wallet replay")
