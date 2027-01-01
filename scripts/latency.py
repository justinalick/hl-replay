#!/usr/bin/env python3
"""M15 latency analysis (docs/latency-plan.md), from the per-hour JSON files of
examples/latency_sums.

    python3 scripts/latency.py <sums dir> --hours docs/m9-hours.tsv \
        --out docs/latency-results.json > docs/latency-results.md

Inference is M9's (scripts/m9_pooled.py, wild_t and holm): days as clusters.
"""

import argparse
import csv
import importlib.util
import json
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np

COINS = ("BTC", "ETH", "SOL")
KS = range(6)
BUCKETS = (("1", 1, 2), ("2", 2, 3), ("3", 3, 4), ("4", 4, 5), ("5", 5, 6), ("6-10", 6, 11), ("11-50", 11, 51))

_m9 = importlib.util.spec_from_file_location("m9_pooled", Path(__file__).with_name("m9_pooled.py"))
m9 = importlib.util.module_from_spec(_m9)
_m9.loader.exec_module(m9)

# Per-hour vector layout.
# delays: sweeps [side][51], placebo [side][51]            -> 204
# quoter per k: markout [side][notional, profit] (4), gross, net, maker_notional, fills -> 8 each
ND = 2 * 2 * 51
NQ = 8


def vector(d):
    v = []
    for kind in ("sweeps", "placebo"):
        for side in (0, 1):
            v += d["delays"][kind][side]
    for q in d["quoter"]:
        m = q["markout_1s"]
        v += [m[0][0], m[0][1], m[1][0], m[1][1], q["gross"], q["net"], q["maker_notional"], q["fills"]]
    v.append(1.0)  # hours
    return np.array(v, dtype=float)


def hist(t, kind):
    """Delay histogram of a kind, both sides summed: shape (..., 51)."""
    o = 0 if kind == "sweeps" else 2 * 51
    return t[..., o : o + 51] + t[..., o + 51 : o + 102]


def p_delay(t, kind, lo, hi):
    h = hist(t, kind)
    return h[..., lo:hi].sum(-1) / h.sum(-1)


def q_at(t, k, i):
    return t[..., ND + NQ * k + i]


def per_hour(t, k, i):
    return q_at(t, k, i) / t[..., -1]


def markout(t, k):
    sb = lambda n, p: q_at(t, k, p) / q_at(t, k, n)
    return 0.5 * (sb(0, 1) + sb(2, 3)) * 1e4


def load(a):
    ok = set()
    with open(a.hours) as fh:
        for r in csv.DictReader(fh, delimiter="\t"):
            if r["status"] == "ok":
                ok.add(f"{r['coin']}_{r['date']}_{int(r['hour']):02d}")
    hours = {}
    for name in sorted(ok):
        p = Path(a.dir) / f"{name}.json"
        if not p.exists():
            sys.exit(f"missing {p}")
        with open(p) as fh:
            d = json.load(fh)
        m9.check_hour(d, name, latency=True)
        anomalies = sum(q["anomalies"] for q in d["quoter"])
        if anomalies:
            sys.exit(f"{name}: {anomalies} queue anomalies; find the cause first (plan)")
        hours[name] = (vector(d), d)
    return hours


def days_of(hours, coin):
    by = defaultdict(lambda: 0)
    for name, (v, _) in hours.items():
        c, day, _ = name.split("_")
        if coin in (c, "pooled"):
            by[day] = by[day] + v
    names = sorted(by)
    return names, np.stack([by[n] for n in names])


def median_bin(h):
    c = np.cumsum(h)
    return int(np.searchsorted(c, c[-1] / 2))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("dir")
    ap.add_argument("--hours", required=True)
    ap.add_argument("--boot", type=int, default=9999)
    ap.add_argument("--seed", type=int, default=20261214)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    np.seterr(all="ignore")
    rng = np.random.default_rng(a.seed)
    hours = load(a)
    out = {"hours": len(hours), "reaction": {}, "quoter": {}, "primary": {}}
    ps, keys = [], []
    for coin in COINS + ("pooled",):
        names, days = days_of(hours, coin)
        tot = days.sum(0)
        r = {"sweeps": int(hist(tot, "sweeps").sum()), "placebo_blocks": int(hist(tot, "placebo").sum())}
        for kind in ("sweeps", "placebo"):
            h = hist(tot, kind)
            r[f"{kind}_distribution"] = {b: float(h[lo:hi].sum() / h.sum()) for b, lo, hi in BUCKETS}
            r[f"{kind}_distribution"]["over 50"] = float(h[0] / h.sum())
            reacted = h.copy()
            reacted[0] = 0
            r[f"{kind}_median_blocks_of_reacted"] = median_bin(reacted)
        r["p1_sweeps"] = m9.wild_t(days, lambda t: p_delay(t, "sweeps", 1, 2), rng, a.boot)
        r["p1_placebo"] = m9.wild_t(days, lambda t: p_delay(t, "placebo", 1, 2), rng, a.boot)
        r["p1_difference"] = m9.wild_t(
            days, lambda t: p_delay(t, "sweeps", 1, 2) - p_delay(t, "placebo", 1, 2), rng, a.boot)
        ms = sum(np.array(d["delays"]["sweep_ms_10ms_bins"]).sum(0)
                 for n, (_, d) in hours.items() if coin in (n.split("_")[0], "pooled"))
        r["sweeps_median_ms_of_reacted"] = 10 * median_bin(ms)
        out["reaction"][coin] = r

        q = {}
        for k in KS:
            q[k] = {
                "markout_1s_bps": m9.wild_t(days, lambda t, k=k: markout(t, k), rng, a.boot),
                "gross_per_hour": m9.wild_t(days, lambda t, k=k: per_hour(t, k, 4), rng, a.boot),
                "net_per_hour": m9.wild_t(days, lambda t, k=k: per_hour(t, k, 5), rng, a.boot),
                "maker_notional_per_hour": float(per_hour(tot, k, 6)),
                "fills": float(q_at(tot, k, 7)),
            }
            if k > 0:
                e = m9.wild_t(days, lambda t, k=k: markout(t, k) - markout(t, 0), rng, a.boot)
                q[k]["markout_minus_k0_bps"] = e
                q[k]["gross_minus_k0_per_hour"] = m9.wild_t(
                    days, lambda t, k=k: per_hour(t, k, 4) - per_hour(t, 0, 4), rng, a.boot)
                if coin != "pooled":
                    out["primary"][f"{coin} k={k}"] = e
                    ps.append(e["p"])
                    keys.append(f"{coin} k={k}")
        out["quoter"][coin] = q
    for k, p in zip(keys, m9.holm(np.array(ps))):
        out["primary"][k]["p_holm"] = float(p)
    with open(a.out, "w") as fh:
        json.dump(out, fh, indent=1, sort_keys=True, default=str, allow_nan=False)
        fh.write("\n")
    report(out)


def fmt(e, pct=False):
    if e["value"] is None:
        return "n/a"
    if e["lo"] is None:
        return f"{100 * e['value']:+.3f}%" if pct else f"{e['value']:+.3f}"
    s = 100 if pct else 1
    u = "%" if pct else ""
    return f"{s * e['value']:+.3f}{u} [{s * e['lo']:+.3f}, {s * e['hi']:+.3f}]"


def report(out):
    print("# M15 results (generated by scripts/latency.py; do not edit)\n")
    print(f"{out['hours']} coin-hours.\n")
    print("## Part 1: blocks from a sweep to the first owner action at the swept prices or the new touch\n")
    print("| coin | sweeps | P(next block) after a sweep | P(next block), placebo | difference | median blocks (reacted) | median ms (reacted) | no reaction in 50 |")
    print("|---|---|---|---|---|---|---|---|")
    for c, r in out["reaction"].items():
        print(f"| {c} | {r['sweeps']} | {fmt(r['p1_sweeps'], True)} | {fmt(r['p1_placebo'], True)} | "
              f"{fmt(r['p1_difference'], True)} | {r['sweeps_median_blocks_of_reacted']} | "
              f"{r['sweeps_median_ms_of_reacted']} | {100 * r['sweeps_distribution']['over 50']:.1f}% |")
    print("\nDistribution of the delay (share of sweeps, and of placebo blocks):\n")
    names = list(next(iter(out["reaction"].values()))["sweeps_distribution"])
    print("| coin | kind | " + " | ".join(names) + " |")
    print("|---|---|" + "---|" * len(names))
    for c, r in out["reaction"].items():
        for kind in ("sweeps", "placebo"):
            print(f"| {c} | {kind} | " + " | ".join(f"{100 * r[f'{kind}_distribution'][n]:.1f}%" for n in names) + " |")
    print("\n## Part 2: the fixed quoter at k extra blocks\n")
    print("Primary: 1 s markout of the quoter's fills at k minus at k = 0, side-balanced bps, Holm across 15.\n")
    print("| coin | " + " | ".join(f"k={k}" for k in range(1, 6)) + " |")
    print("|---|" + "---|" * 5)
    for c in COINS:
        print(f"| {c} | " + " | ".join(
            fmt(out["primary"][f"{c} k={k}"]) + f", p {out['primary'][f'{c} k={k}']['p_holm']:.4f}" for k in range(1, 6)) + " |")
    print("\n| coin | k | fills | maker notional per hour ($) | 1 s markout (bps) | gross per hour ($) | net at 1.5 bps per hour ($) |")
    print("|---|---|---|---|---|---|---|")
    for c, q in out["quoter"].items():
        for k, v in q.items():
            print(f"| {c} | {k} | {v['fills']:.0f} | {v['maker_notional_per_hour']:,.0f} | {fmt(v['markout_1s_bps'])} | "
                  f"{fmt(v['gross_per_hour'])} | {fmt(v['net_per_hour'])} |")


if __name__ == "__main__":
    main()
