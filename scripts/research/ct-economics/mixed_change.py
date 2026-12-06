"""Repeated ordinary and hypothetical mixed-origin payments at a fixed calibration."""

from bisect import bisect_right
from functools import cache
from math import gcd
from typing import NamedTuple
import csv
import json

from change_reuse import Note, available, market, price, single_checkout
from checkout_sizes import DATA, RINGS
from invoice_access import capital, quantize

RETENTION = 950_000
BANDS = {f"bands_{n}": n for n in (2, 4, 8, 16, 32, 64)}
RULES = (
    "hidden",
    "bucket",
    "declared",
    "equal",
    "maximum",
    "per_input",
    "wealth_curve",
    "wealth_factors",
)


# Holding ordinary change constant isolates the availability of mixed change.
# The final control locks all change and reproduces the earlier shopping day.
class Supply(NamedTuple):
    ordinary_age: int | None
    mixed_age: int | None
    old_reward: bool = False


SUPPLY = {
    "dense": Supply(10, 10),
    "mixed_180": Supply(10, 180),
    "mixed_closed": Supply(10, None),
    "mixed_old_reward": Supply(10, 10, True),
    "closed": Supply(None, None),
}


@cache
def calibration():
    fixture = json.loads(RINGS.read_bytes())
    wealth = tuple(map(int, fixture["grossIssuancePico"]))
    with (DATA / "ct-mixed-wealth-steps.csv").open() as f:
        table = [
            (int(r["first_wealth_pico"]), int(r["factor"])) for r in csv.DictReader(f)
        ]
    starts, factors = zip(*table)
    return wealth, starts, factors


def wealth_factor(value):
    wealth, starts, factors = calibration()
    assert starts[0] <= value <= max(wealth)
    return factors[bisect_right(starts, value) - 1]


@cache
def tag_factor(older_ppm):
    wealth, _, _ = calibration()
    old, new = map(wealth_factor, wealth)
    return (
        1000
        + ((old - 1000) * older_ppm + (new - 1000) * (RETENTION - older_ppm))
        // 1_000_000
    )


class Quote(NamedTuple):
    older_ppm: int
    fee: int
    disclosure: tuple[int, ...]


def mixed_quote(a, b, old_factor, new_factor, unit, rule, tags):
    """Price two positive inputs and the same tag vector on both outputs."""
    total = a + b
    assert a > 0 and b > 0 and rule in RULES
    if tags == "proportional":
        ppm = RETENTION * a // total
    else:
        # Each band publishes its midpoint. A fixed equal split is one band.
        n = 1 if tags == "equal_tags" else BANDS[tags]
        band = n * a // total
        ppm = RETENTION * (2 * band + 1) // (2 * n)
    destination = tag_factor(ppm)
    disclosure = ()
    weights = (a, b)
    if rule == "bucket":
        weights = (1 << (a.bit_length() - 1), 1 << (b.bit_length() - 1))
        disclosure = weights
    elif rule == "declared":
        divisor = gcd(a, b)
        disclosure = (a // divisor, b // divisor)
    elif rule == "equal":
        weights = (1, 1)
    if rule in ("wealth_curve", "wealth_factors"):
        wealth, _, _ = calibration()
        # A controlled protocol-10 comparison. Give each matched member its
        # epoch's gross issuance as hypothetical cluster wealth; weight by its
        # tag just as the legacy effective-wealth resolver does.
        old_native, new_native = map(wealth_factor, wealth)
        wa = (
            wealth[0]
            if old_factor == old_native
            else wealth[0] * RETENTION // 1_000_000
        )
        wb = (
            wealth[1]
            if new_factor == new_native
            else wealth[1] * RETENTION // 1_000_000
        )
        old_factor, new_factor = wealth_factor(wa), wealth_factor(wb)
    if rule == "per_input":
        raw = max(0, capital(a, old_factor) - capital(a, destination)) + max(
            0, capital(b, new_factor) - capital(b, destination)
        )
    else:
        if rule == "maximum":
            factor = max(old_factor, new_factor)
        elif rule == "wealth_curve":
            factor = wealth_factor((a * wa + b * wb) // total)
        else:
            factor = (weights[0] * old_factor + weights[1] * new_factor) // sum(weights)
        raw = max(0, capital(total, factor) - capital(total, destination))
    # Two rings set the size floor at two units, including an exact drain.
    return Quote(ppm, 2 * unit + quantize(raw), disclosure)


class Signal(NamedTuple):
    fee: int
    old_ppm: int
    inputs: int
    disclosure: tuple[int, ...] = ()


class Payment(NamedTuple):
    signal: Signal
    net_mixed_value: int = 0
    # Both output policies retain 950,000 ppm. This tracks the amount by
    # which they assign different origin weights to the same net outputs.
    old_shift_pico_ppm: int = 0


def trajectory(
    timed,
    older,
    newer,
    unit,
    rule,
    tags,
    supply,
    quote_pair=mixed_quote,
    *,
    newer_ring_reward=True,
):
    notes = [Note(older, None), Note(newer, None)]
    mixed = None
    ppm = None
    ledger = []
    _, _, factors, reward = market()
    old_native = wealth_factor(calibration()[0][0])
    for minute, amount in timed:
        parent = minute * 12
        paid = None
        if mixed is not None:
            if available(mixed, parent, supply.mixed_age):
                factor = tag_factor(ppm)
                ring = max(factor, old_native) if supply.old_reward else factor
                quote = price(mixed.value, amount, unit, ring, factor)
                if quote and 10 * quote[0] <= amount:
                    fee, change = quote
                    paid = Payment(Signal(fee, ppm, 1))
                    mixed = Note(change, parent + 1) if change else None
        elif choice := single_checkout(
            notes,
            amount,
            unit,
            parent,
            (supply.ordinary_age,) * 2,
            newer_ring_reward,
            initial_new_reward=newer_ring_reward,
        ):
            origin, fee, change, _ = choice
            paid = Payment(Signal(fee, (RETENTION, 0)[origin], 1))
            notes[origin] = Note(change, parent + 1) if change else None
        elif rule != "single" and all(
            available(n, parent, supply.ordinary_age) for n in notes
        ):
            a, b = (n.value for n in notes)
            ppm, fee, disclosure = quote_pair(
                a,
                b,
                factors[0],
                reward if newer_ring_reward else factors[1],
                unit,
                rule,
                tags,
            )
            change = a + b - amount - fee
            if change >= 0 and fee * 10 <= amount:
                net = a + b - fee
                proportional = RETENTION * a // (a + b)
                paid = Payment(
                    Signal(fee, ppm, 2, disclosure), net, net * (ppm - proportional)
                )
                notes = [None, None]
                mixed = Note(change, parent + 1) if change else None
        ledger.append(paid)
    spent = sum(amount + p.signal.fee for (_, amount), p in zip(timed, ledger) if p)
    remaining = sum(n.value for n in notes if n) + (mixed.value if mixed else 0)
    assert spent + remaining == older + newer
    return ledger
