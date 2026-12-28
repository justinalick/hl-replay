#!/usr/bin/env python3
"""The coverage table of docs/backtest.md: how often the interval of
hyperghost.backtest holds the true value (zero), and how often its luck
correction calls a variant without an edge lucky, on made-up PnL.

    pip install hyperghost && python scripts/backtest_coverage.py     # about a minute on 4 cores
"""

import math
import random
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

from hyperghost import backtest

KINDS = ("normal", "heavy tails", "skewed", "clustered volatility", 0.3, 0.6)


def series(rng, n, kind):
    if kind == "normal":
        return [rng.gauss(0, 1) for _ in range(n)]
    if kind == "heavy tails":  # Student's t, 3 degrees of freedom
        return [rng.gauss(0, 1) / math.sqrt(rng.gammavariate(1.5, 2) / 3) for _ in range(n)]
    if kind == "skewed":
        return [1 - rng.expovariate(1) for _ in range(n)]
    out = []
    if kind == "clustered volatility":
        v = 0.0
        for _ in range(n):
            v = 0.9 * v + rng.gauss(0, 0.4)
            out.append(math.exp(v) * rng.gauss(0, 1))
        return out
    v = rng.gauss(0, 1)  # each value correlated by ``kind`` with the one before
    for _ in range(n):
        v = kind * v + rng.gauss(0, math.sqrt(1 - kind * kind))
        out.append(v)
    return out


def coverage(job):
    n, kind, seed = job
    rng = random.Random(seed)
    c = Counter(backtest._judge(dict(enumerate(series(rng, n, kind))), 60)["verdict"] for _ in range(3000))
    return kind, n, c["unclear"] / (3000 - c["too_short"]), c["too_short"] / 3000


def luck(job):
    n, variants, rho, seed = job
    rng = random.Random(seed)
    low = 0
    for i in range(250):
        common = [rng.gauss(0, 1) for _ in range(n)]
        s = [{k: math.sqrt(rho) * common[k] + math.sqrt(1 - rho) * rng.gauss(0, 1) for k in range(n)}
             for _ in range(variants)]
        low += backtest._best_of_many(s, seed=i, draws=400)[1] <= 0.05
    return n, variants, rho, low / 250


def luck_over_days(job):
    """Hours of several days, each variant with a level of its own on each
    day (0.35 of an hour's standard deviation: neighboring hours correlate
    0.11). How often luck_p is 0.05 or less when the hours are redrawn, and
    when whole days are, as walk_forward does from five days up."""
    days, variants, rho, seed = job
    rng = random.Random(seed)
    hours = whole = 0
    for i in range(250):
        common = [rng.gauss(0, 1) for _ in range(24 * days)]
        s = []
        for _ in range(variants):
            level = [rng.gauss(0, 0.35) for _ in range(days)]
            s.append({k: level[k // 24] + math.sqrt(rho) * common[k] + math.sqrt(1 - rho) * rng.gauss(0, 1)
                      for k in range(24 * days)})
        hours += backtest._best_of_many(s, seed=i, draws=400)[1] <= 0.05
        whole += backtest._best_of_many([backtest._merge(x, 24) for x in s], seed=i, draws=400)[1] <= 0.05
    return days, variants, rho, hours / 250, whole / 250


if __name__ == "__main__":
    a = [(n, k, 4 * i + j) for i, k in enumerate(KINDS) for j, n in enumerate((10, 20, 60, 240))]
    b = [(n, v, r, 4 * i + 2 * j + h) for i, n in enumerate((12, 60)) for j, v in enumerate((4, 30))
         for h, r in enumerate((0, 0.9))]
    c = [(d, v, r, 100 + 6 * i + 2 * j + h) for i, d in enumerate((5, 10)) for j, v in enumerate((1, 4, 30))
         for h, r in enumerate((0, 0.9)) if v > 1 or not r]
    with ProcessPoolExecutor() as ex:
        rows, tries, days = ex.map(coverage, a), ex.map(luck, b), ex.map(luck_over_days, c)
        for kind, n, held, refused in rows:
            print(f"{kind!s:22} {n:4} stretches: holds zero {held:.1%}, called too short {refused:.1%}")
        for n, v, r, p in tries:
            print(f"best of {v:2}, correlation {r}, {n} stretches: luck_p <= 0.05 in {p:.1%}")
        for d, v, r, hours, whole in days:
            print(f"best of {v:2}, correlation {r}, {d:2} days that differ: luck_p <= 0.05 in {hours:.1%} "
                  f"redrawing hours, {whole:.1%} redrawing days")
