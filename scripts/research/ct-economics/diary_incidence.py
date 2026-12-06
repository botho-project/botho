"""Apply public payment-frequency estimates to the certified four-draw purchase model."""

import argparse
from fractions import Fraction as F
import json

from settled_fee_returns import (
    BILL,
    BTH,
    BUDGET,
    CAPSULE,
    STUDIES,
    baskets,
    household_costs,
)
from wealth_source_mix import tagged_checkouts

SURVEY = STUDIES / "ct-payment-surveys.json"
DOC = STUDIES.parent / "ct-payment-frequency.md"
BANDS = (250, 500, 1000, 2000, 4000)
ACTIVITY = (
    "opportunityAt1Pct",
    "opportunityAt10Pct",
    "activeShare",
    "directActiveShare",
)
PRIMARY = "dow_weight"
YEARS = ("2023", "2024", "2025")


def prices():
    data = json.loads(CAPSULE.read_bytes())
    checkouts, onward = data["draws"][1:3], data["draws"][3:]
    assert all(d["basketTickets"] == [0, 0] for d in checkouts)
    assert all(d["basketTickets"] == [1, 1] and d["members"] == 9361 for d in onward)
    public = tagged_checkouts()
    old_model = {
        (dest, policy): (rates, refund)
        for dest, policy, rates, refund, _ in household_costs(data)
    }
    result = {}
    for dest, policy, legs in baskets():
        key = dest, policy
        for d in checkouts:
            for fee in legs[:2]:
                assert sum(d["repriced"][str(fee)]) == fee * 4 // 5 < d["cap"]
        gross = tuple(legs[i] + legs[i + 2] for i in range(2))
        returns = []
        for fee in legs[2:]:
            rates = [F(sum(d["repriced"][str(fee)]), d["members"]) for d in onward]
            assert rates[0] == rates[1]
            returns.append(rates[0])
        old_rates, old_refund = old_model[key]
        assert sum(returns) == old_refund
        assert all(gross[i] - old_refund == BUDGET[i] * old_rates[i] for i in range(2))
        result[key] = gross, returns, public[key][0] != public[key][1]
    return result


def assignment(costs, active, aligned):
    gross, refunds, _ = costs
    i = 0 if aligned else 1
    # Both tickets remain eligible on both forwarding draws, including on a
    # day when only the other buyer shops. Active checkouts contribute no rebate.
    rebate = active[0] * refunds[i] + active[1] * refunds[1 - i]
    return active[0] * gross[i] - rebate, active[1] * gross[1 - i] - rebate


def incidence(costs, active, balance_ratio):
    # Each endpoint averages the two buyers' independently optional purchases.
    # Expected fees and rebates depend only on the two marginal activity rates.
    reverse, aligned = (assignment(costs, active, a) for a in (False, True))

    def gap(pair):
        return balance_ratio * pair[0] - pair[1]

    midpoint = tuple((a + b) / 2 for a, b in zip(reverse, aligned))
    if gap(midpoint) <= 0:
        threshold = F(1, 2)
    elif gap(aligned) > 0:
        threshold = None
    else:
        threshold = gap(reverse) / (gap(reverse) - gap(aligned))
        assert F(1, 2) < threshold <= 1
        assert (
            gap(
                tuple(
                    a * (1 - threshold) + b * threshold
                    for a, b in zip(reverse, aligned)
                )
            )
            == 0
        )
    return threshold, midpoint


def observer(active, q, distinguish):
    small, large = active
    prior = max(active) / sum(active)
    if not distinguish:
        return prior, prior
    # A random observed checkout draws from the activity-weighted population.
    success = max(small * q, large * (1 - q)) + max(small * (1 - q), large * q)
    return prior, success / sum(active)


def aligned_activity(rate, q):
    """Range of the joint probability of shopping and holding the aligned basket."""
    return max(0, rate + q - 1), min(rate, q)


def first_alignment(active, ratio, target, endpoint):
    # At fixed alignment, both groups can attain their joint bounds together.
    def score(q):
        x, y = (aligned_activity(a, q)[endpoint] for a in active)
        return ratio * x + y

    half = F(1, 2)
    knots = sorted({half, F(1), *(v for a in active for v in (a, 1 - a) if v > half)})
    if score(half) >= target:
        return half
    for left, right in zip(knots, knots[1:]):
        lo, hi = score(left), score(right)
        if hi >= target:
            return left + (right - left) * (target - lo) / (hi - lo)
    return None


def background_bounds(cost, active, ratio):
    """Sharp incidence and disclosure bounds for the two public background fees."""
    (cheap, dear), (first_refund, second_refund), distinct = cost
    assert distinct and dear > cheap and first_refund == second_refund and ratio > 1
    a, b = active
    common_refund = (a + b) * first_refund
    # With x and y the aligned active shares of the lower and higher group,
    # parity is equivalent to ratio*x + y >= target.
    target = (ratio * a * dear - b * cheap - (ratio - 1) * common_refund) / (
        dear - cheap
    )
    possible = first_alignment(active, ratio, target, 1)
    guaranteed = first_alignment(active, ratio, target, 0)
    assert possible is not None and guaranteed is not None

    # The lower corner at q=1/2 is feasible and misses parity. Mixing it
    # with any point strictly above parity decreases x+y until equality.
    assert (
        sum(
            w * aligned_activity(rate, F(1, 2))[0]
            for w, rate in zip((ratio, 1), active)
        )
        < target
    )
    # On the equality line the largest x minimizes x+y. Bounds come from
    # x <= a, y >= 0, y >= b-1/2, and y >= b+x-1 (one shared alignment).
    x = min(
        a,
        target / ratio,
        (target - b + F(1, 2)) / ratio,
        (target - b + 1) / (ratio + 1),
    )
    y = target - ratio * x
    witness_q = max(F(1, 2), x, y)
    assert all(
        aligned_activity(rate, witness_q)[0]
        <= mass
        <= aligned_activity(rate, witness_q)[1]
        for rate, mass in zip(active, (x, y))
    )
    # Above this sum, the aligned guess wins for both public fee values.
    assert x + y >= max(a, b)
    return possible, guaranteed, (x + y) / (a + b)


def percent(x):
    return f"{100 * float(x):.1f}%"


def dollars(x):
    return f"${float(x):,.0f}"


def scenario(year, low, weights, activity, ratio, data):
    cells = [data["diary"][year]["bands"][str(b)][weights] for b in (low, 2 * low)]
    active = tuple(F(c[activity]) for c in cells)
    assert all(0 < a < 1 for a in active)
    k = (
        F(cells[1]["meanPriorBalance"]) / F(cells[0]["meanPriorBalance"])
        if ratio == "observed"
        else F(2)
    )
    assert k > 1
    return active, k


def tables(data):
    costs = prices()
    yield "| October | Included days / people | $1,000–1,999 days | $2,000–3,999 days | Mean daily payments, lower / higher | Days with a payment, lower / higher |"
    yield "|---|---:|---:|---:|---:|---:|"
    for year in YEARS:
        d = data["diary"][year]
        a, b = (d["bands"][k] for k in ("1000", "2000"))
        x, y = a[PRIMARY], b[PRIMARY]
        yield f"| {year} | {d['counts']['included']:,} / {d['respondents']:,} | {a['days']:,} | {b['days']:,} | {float(x['paymentsPerDay']):.2f} / {float(y['paymentsPerDay']):.2f} | {percent(x['activeShare'])} / {percent(y['activeShare'])} |"
    yield ""
    yield "| Oct. 2025, eligible share of payments | Modeled purchase days, lower / higher | Lower / higher fee burden at independent funding | Minimum alignment for parity | Balance-group guess, before / after seeing checkout |"
    yield "|---|---:|---:|---:|---:|"
    key = "background", "background"
    for activity, label in zip(ACTIVITY[:3], ("1%", "10%", "100%")):
        active, k = scenario("2025", 1000, PRIMARY, activity, "double", data)
        q, mid = incidence(costs[key], active, k)
        assert q is not None
        prior, posterior = observer(active, q, costs[key][2])
        yield f"| {label} | {percent(active[0])} / {percent(active[1])} | {float(k * mid[0] / mid[1]):.2f}× | {percent(q)} | {percent(prior)} / {percent(posterior)} |"
    yield ""
    yield "| Eligible share of payments | First alignment allowing parity for some spending patterns | First alignment ensuring parity for all spending patterns | Best guess before checkout | Lowest achievable guess accuracy at parity after checkout |"
    yield "|---|---:|---:|---:|---:|"
    for activity, label in zip(ACTIVITY[:3], ("1%", "10%", "100%")):
        active, k = scenario("2025", 1000, PRIMARY, activity, "double", data)
        possible, guaranteed, accuracy = background_bounds(costs[key], active, k)
        yield f"| {label} | {percent(possible)} | {percent(guaranteed)} | {percent(max(active) / sum(active))} | {percent(accuracy)} |"
    yield ""
    yield "| Eligible share of payments | Eligible payments after the first, lower / higher | Days exceeding the smaller buyer’s principal | Days exceeding the larger buyer’s principal |"
    yield "|---|---:|---:|---:|"
    for pct, activity in zip((1, 10, 100), ACTIVITY[:3]):
        cells = [data["diary"]["2025"]["bands"][b][PRIMARY] for b in ("1000", "2000")]
        lost = []
        beyond = []
        for cap, c in zip((100 * BTH // BILL, 200 * BTH // BILL), cells):
            tail = c["qualifyingTails"][f"{pct}pct"]
            assert tail["0"] == c[activity]
            lost.append(1 - F(c[activity]) / (F(pct, 100) * F(c["paymentsPerDay"])))
            fraction = F(tail[str(cap)])
            beyond.append(
                "<0.01%" if fraction < F(1, 10_000) else f"{100 * float(fraction):.2f}%"
            )
        yield f"| {pct}% | {percent(lost[0])} / {percent(lost[1])} | {beyond[0]} | {beyond[1]} |"
    yield ""
    yield "| Supplier terms | Checkout policy | Feasible settings out of 240 | Minimum alignment across feasible settings | Maximum alignment across feasible settings |"
    yield "|---|---|---:|---:|---:|"
    inputs = [
        scenario(year, low, w, a, ratio, data)
        for year in YEARS
        for low in BANDS
        for w in (PRIMARY, "daily_weight")
        for a in ACTIVITY
        for ratio in ("double", "observed")
    ]
    assert len(inputs) == 240
    for (dest, policy), cost in costs.items():
        qs = [
            q
            for active, k in inputs
            if (q := incidence(cost, active, k)[0]) is not None
        ]
        bounds = f"{percent(min(qs))} | {percent(max(qs))}" if qs else "— | —"
        yield f"| {dest} | {policy} | {len(qs)} | {bounds} |"
    yield ""
    family = data["family"]
    yield "| Primary checking balance | Families per imputation | Median net worth | Share above national median net worth | Median annual spending in scope | Median burden of a 1% charge, positive net worth |"
    yield "|---|---:|---:|---:|---:|---:|"
    for low in (*BANDS, 8000):
        c = family["bands"][str(low)]
        lo, hi = c["familiesPerImplicate"]
        yield f"| ${low:,}–{2 * low - 1:,} | {lo}–{hi} | {dollars(c['medianNetWorth'])} | {percent(c['aboveMedian'])} | {dollars(c['medianAnnualSpending'])} | {100 * float(c['medianOnePctRate']):.3f}% |"
    stats = family["bandComparison"]
    gain = stats["gain"]
    delta, se = float(gain["estimate"]), float(gain["standardError"])
    yield ""
    yield (
        f"In an equal mix of families from the two central bands, always guessing below the national net-worth median gives {percent(stats['guessBelow']['estimate'])} accuracy. "
        f"Guessing below for the lower checking band and above for the higher one gives {percent(stats['guessByBand']['estimate'])}. "
        f"The gain is {100 * delta:.1f} percentage points (approximate 95% interval {100 * (delta - 1.96 * se):.1f} to {100 * (delta + 1.96 * se):.1f}). "
        f"The national net-worth median across five imputations is {dollars(family['medianNetWorth'])}."
    )


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--check", action="store_true")
    args = ap.parse_args()
    report = "\n".join(tables(json.loads(SURVEY.read_bytes())))
    if args.check:
        saved = DOC.read_text()
        names = (
            "diary-activity",
            "purchase-frequency",
            "selective-spending",
            "unfunded-demand",
            "policy-sensitivity",
            "family-finances",
            "family-classification",
        )
        for name, block in zip(names, report.split("\n\n"), strict=True):
            start, end = f"<!-- {name} -->\n", f"\n<!-- /{name} -->"
            assert saved.count(start) == saved.count(end) == 1
            assert saved.split(start, 1)[1].split(end, 1)[0] == block, name
    else:
        print(report)


if __name__ == "__main__":
    main()
