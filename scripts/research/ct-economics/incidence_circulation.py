"""Closed-pool exchange of intact 10-BTH lots between constant-balance households."""
import random
from collections import Counter

CHECKPOINTS = (0, 1, 4, 13, 26, 52)
SEEDS = range(2052, 2064)
LOTS_PER_OWNER = (10, 100)
OWNERS_PER_TIER = 190


def circulate(initial, exchanges, seed):
    """Yield each tier's distribution of lot types after simultaneous swaps."""
    rng = random.Random(seed)
    lots = initial.copy()
    sizes = [width for width in LOTS_PER_OWNER for _ in range(OWNERS_PER_TIER)]
    boundary = OWNERS_PER_TIER * LOTS_PER_OWNER[0]
    conservation = Counter(lots)
    for week in range(CHECKPOINTS[-1] + 1):
        if week in CHECKPOINTS:
            lo, hi = Counter(lots[:boundary]), Counter(lots[boundary:])
            if lo + hi != conservation:
                raise ValueError("exchange did not conserve inventory by provenance")
            yield week, (lo, hi)
        if week == CHECKPOINTS[-1]:
            break
        slots = []
        start = 0
        for owner, width in enumerate(sizes):
            n = exchanges[owner // OWNERS_PER_TIER]
            slots.extend(rng.sample(range(start, start + width), n))
            start += width
        received = [lots[i] for i in slots]
        rng.shuffle(received)
        for slot, share in zip(slots, received):
            lots[slot] = share
