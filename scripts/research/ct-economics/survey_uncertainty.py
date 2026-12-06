"""SCF sampling and imputation errors for the prespecified checking-band comparison."""

import numpy as np
import pandas as pd


def estimate(rows, weights):
    """Rows are sorted by wealth. Each column is a separate family weight vector."""
    balance = np.array([float(r[1]) for r in rows])
    wealth = np.array([float(r[3]) for r in rows])
    cumulative = weights.cumsum(axis=0)
    medians = wealth[np.argmax(cumulative >= cumulative[-1] / 2, axis=0)]
    above = wealth[:, None] > medians
    shares = []
    for low in (1000, 2000):
        selected = (balance >= low) & (balance < 2 * low)
        group = weights[selected]
        shares.append((group * above[selected]).sum(axis=0) / group.sum(axis=0))
    small, large = shares
    by_band = ((1 - small) + large) / 2
    below = 1 - (small + large) / 2
    return np.stack([small, large, by_band, below, by_band - below])


def scf_uncertainty(path, implicates):
    # First implicate only for sampling variability, five for imputation variability.
    r = pd.read_stata(path, convert_categoricals=False).set_index("yy1")
    first = sorted(implicates[1], key=lambda row: (row[3], row[0]))
    ids = [int(row[0]) for row in first]
    assert r.index.is_unique and set(r.index) == set(ids)
    r = r.loc[ids]
    assert np.array_equal(r["y1"], np.asarray(ids) * 10 + 1)
    factors, base = [
        r[[prefix + str(i) for i in range(1, 1000)]].to_numpy(dtype=float)
        for prefix in ("mm", "wt1b")
    ]
    assert np.array_equal(np.isnan(factors), np.isnan(base))
    weights = np.nan_to_num(base * factors)
    assert np.isfinite(weights).all() and (weights >= 0).all()
    replicated = estimate(first, weights)
    per_imp = []
    for rows in implicates.values():
        ordered = sorted(rows, key=lambda row: (row[3], row[0]))
        w = np.array([float(row[2]) for row in ordered])
        per_imp.append(estimate(ordered, w[:, None])[:, 0])
    per_imp = np.array(per_imp)
    estimates = per_imp.mean(axis=0)
    variance = replicated.var(axis=1, ddof=1) + (6 / 5) * per_imp.var(axis=0, ddof=1)
    return {
        k: {"estimate": f"{v:.9f}", "standardError": f"{se:.9f}"}
        for k, v, se in zip(
            ("lowerAbove", "higherAbove", "guessByBand", "guessBelow", "gain"),
            estimates,
            np.sqrt(variance),
            strict=True,
        )
    }
