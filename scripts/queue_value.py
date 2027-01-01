#!/usr/bin/env python3
"""M14 queue-value analysis (docs/queue-value-plan.md).

Three steps, each reading what the one before wrote:

    # 1. Sums per coin-hour from the twin files of examples/queue_value_twins
    python3 scripts/queue_value.py sums <twin dir> --hours docs/m9-hours.tsv --out study/m14/sums.json
    # 2. Coverage of the interval method on the two 2025-12-01 hours (section 5)
    python3 scripts/queue_value.py coverage BTC_20251201_00.csv.gz BTC_20251201_01.csv.gz --out docs/queue-value-coverage.json
    # 3. Every number in the report, from the sums
    python3 scripts/queue_value.py pooled study/m14/sums.json --coverage docs/queue-value-coverage.json \
        --out docs/queue-value-results.json > docs/queue-value-results.md

Bands of place (share = ahead / level size): five of width 0.2 over the
historical places (bands 0 to 4), and the back twin on its own (band 5).
Each instant and side weighs 1 in every band it has, whatever the number of
twins in it. The primary contrast is band 0 (front) minus band 5 (back).
"""

import argparse
import csv
import gzip
import importlib.util
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np

COINS = ("BTC", "ETH", "SOL")
HORIZONS = ("1 s", "10 s", "60 s")
NB = 6  # place bands: 5 historical + the back twin
DOLLAR_EDGES = (1e4, 1e5, 1e6)  # ahead in $: [0,10k) [10k,100k) [100k,1M) [1M,inf)
DOLLAR_NAMES = ("< $10k", "$10k-100k", "$100k-1M", ">= $1M")
FEE_BPS = 1.5  # an illustrative maker rate, not a claim about any account's rate
NAME = re.compile(r"^(BTC|ETH|SOL)_(\d{8})_(\d{2})\.csv\.gz$")
# Fields summed per cell: twins, fills, value (bps summed over twins).
NF = 3

_m9 = importlib.util.spec_from_file_location("m9_pooled", Path(__file__).with_name("m9_pooled.py"))
m9 = importlib.util.module_from_spec(_m9)
_m9.loader.exec_module(m9)


def read_twins(path):
    """Rows of one hour's twin file, and its scale."""
    with gzip.open(path, "rt") as fh:
        head = fh.readline()
        meta = dict(kv.split("=") for kv in head[1:].split())
        rows = list(csv.DictReader(fh))
    return rows, int(meta["px_decimals"]), int(meta["sz_decimals"])


def band(t):
    if t["back"] == "1":
        return 5
    # A fractional place just below a cut can round up to the next fifth.
    return min(5 * int(t["ahead"]) // int(t["total"]), 4)


def outcomes(t):
    """(fill, value bps) per horizon; None if a mid is missing."""
    px = int(t["px"])
    sign = 1 if t["side"] == "b" else -1
    inst = int(t["instant_ns"])
    fill = int(t["fill_ns"]) if t["fill_ns"] else None
    out = []
    for h, dt in enumerate((1, 10, 60)):
        mid = t[f"mid_{dt}s"]
        if mid == "":
            return None
        f = fill is not None and fill <= inst + dt * 1_000_000_000
        out.append((float(f), 1e4 * sign * (float(mid) - px) / px if f else 0.0))
    return out


def cmd_sums(a):
    hours = {}
    with open(a.hours) as fh:
        for r in csv.DictReader(fh, delimiter="\t"):
            if r["status"] == "ok":
                hours[(r["coin"], r["date"], int(r["hour"]))] = True
    files = {}
    for p in sorted(Path(a.dir).iterdir()):
        m = NAME.match(p.name)
        if m:
            files[(m[1], m[2], int(m[3]))] = p
    missing = sorted(set(hours) - set(files))
    if missing:
        sys.exit(f"{len(missing)} sample hours have no twin file, first {missing[:3]}")
    # Depth terciles per coin, over every twin of the sample (section 7).
    depth = defaultdict(list)
    loaded = {}
    for key in sorted(hours):
        rows, pxd, szd = read_twins(files[key])
        loaded[key] = (rows, pxd, szd)
        depth[key[0]] += [int(t["total"]) for t in rows]
    terciles = {c: [float(x) for x in np.quantile(v, [1 / 3, 2 / 3])] for c, v in depth.items()}
    out = {"terciles_lots": terciles, "hours": {}}
    for key, (rows, pxd, szd) in loaded.items():
        # [side][tercile][band][horizon][field], and by $ ahead: [side][dband][horizon][field]
        cells = np.zeros((2, 3, NB, 3, NF))
        dollars = np.zeros((2, 4, 3, NF))
        anomalies = dropped = 0
        # Each instant and side weighs 1 in every band it has (plan, section 4):
        # a deep queue adds more twins, not more weight.
        n_in = defaultdict(int)
        for t in rows:
            n_in[(t["instant_ns"], t["side"], band(t))] += 1
        for t in rows:
            anomalies += int(t["anomalies"])
            o = outcomes(t)
            if o is None:
                dropped += 1
                continue
            s = 0 if t["side"] == "b" else 1
            tot = int(t["total"])
            ter = int(tot > terciles[key[0]][0]) + int(tot > terciles[key[0]][1])
            usd = int(t["ahead"]) * 10.0**-szd * int(t["px"]) * 10.0**-pxd
            db = int(np.searchsorted(DOLLAR_EDGES, usd, side="right"))
            w = 1.0 / n_in[(t["instant_ns"], t["side"], band(t))]
            for h, (f, v) in enumerate(o):
                cells[s, ter, band(t), h] += (w, w * f, w * v)
                dollars[s, db, h] += (1, f, v)
        out["hours"]["{}_{}_{:02d}".format(*key)] = {
            "cells": cells.round(9).tolist(),
            "dollars": dollars.round(9).tolist(),
            "anomalies": anomalies,
            "twins_without_mid": dropped,
        }
    with open(a.out, "w") as fh:
        json.dump(out, fh, separators=(",", ":"), sort_keys=True, allow_nan=False)
    print(f"{len(out['hours'])} hours, terciles {terciles}", file=sys.stderr)


# ---------------------------------------------------------------- statistics


def sb_value(c, bands):
    """Side-balanced value in bps of a set of bands; c has shape (..., 2, 3, NB, NF)
    for one horizon (side, tercile, band, field), terciles summed."""
    x = c[..., :, :, bands, :].sum(axis=(-3, -2))  # (..., side, field)
    return 0.5 * (x[..., 0, 2] / x[..., 0, 0] + x[..., 1, 2] / x[..., 1, 0])


def sb_ratio(c, bands, num, den):
    x = c[..., :, :, bands, :].sum(axis=(-3, -2))
    return 0.5 * (x[..., 0, num] / x[..., 0, den] + x[..., 1, num] / x[..., 1, den])


FRONT, BACK, BACK_HIST = [0], [5], [4]


def days_array(hours, coin):
    """Day sums of the cells of one coin, or all coins, shape (days, 2, 3, NB, 3 h, NF)
    reordered to (days, 2, 3, NB, NF) per horizon by the callers."""
    by_day = defaultdict(lambda: 0)
    for name, v in hours.items():
        c, day, _ = name.split("_")
        if coin in (c, "pooled"):
            by_day[day] = by_day[day] + np.array(v["cells"])
    days = sorted(by_day)
    return days, np.stack([by_day[d] for d in days])


def per_h(arr, h):
    """(…, side, ter, band, h, field) -> (…, side, ter, band, field) at horizon h."""
    return arr[..., h, :]


def estimate(days, fn, rng, b):
    return m9.wild_t(days, fn, rng, b)


def cmd_pooled(a):
    with open(a.sums) as fh:
        sums = json.load(fh)
    hours = sums["hours"]
    rng = np.random.default_rng(a.seed)
    out = {"anomalies": sum(v["anomalies"] for v in hours.values()),
           "twins_without_mid": sum(v["twins_without_mid"] for v in hours.values()),
           "hours": len(hours), "terciles_lots": sums["terciles_lots"], "primary": {}, "bands": {},
           "robustness": {}, "per_day": {}}
    if a.coverage:
        with open(a.coverage) as fh:
            out["coverage"] = json.load(fh)
    ps, keys = [], []
    for coin in COINS + ("pooled",):
        names, arr = days_array(hours, coin)
        flat = arr.reshape(len(names), -1)
        shape = arr.shape[1:]
        for h, hn in enumerate(HORIZONS):
            def fn(t, h=h, front=FRONT, back=BACK, ter=None):
                c = per_h(t.reshape(t.shape[:-1] + shape), h)
                if ter is not None:
                    c = c[..., :, ter : ter + 1, :, :]
                return sb_value(c, front) - sb_value(c, back)

            e = estimate(flat, fn, rng, a.boot)
            out["primary"][f"{coin} {hn}"] = e
            if coin != "pooled":
                ps.append(e["p"])
                keys.append(f"{coin} {hn}")
            rob = {}
            for ter in range(3):
                rob[f"depth tercile {ter + 1}"] = estimate(flat, lambda t, h=h, ter=ter: fn(t, h, ter=ter), rng, a.boot)
            rob["back twin left out"] = estimate(flat, lambda t, h=h: fn(t, h, back=BACK_HIST), rng, a.boot)
            out["robustness"][f"{coin} {hn}"] = rob
            bands = {}
            for bi, bname in enumerate(["0.0-0.2", "0.2-0.4", "0.4-0.6", "0.6-0.8", "0.8-1.0", "back"]):
                def g(t, h=h, bi=bi, num=2, den=0):
                    return sb_ratio(per_h(t.reshape(t.shape[:-1] + shape), h), [bi], num, den)
                bands[bname] = {
                    "p_fill": estimate(flat, lambda t, g=g: g(t, num=1, den=0), rng, a.boot),
                    "value_bps": estimate(flat, lambda t, g=g: g(t, num=2, den=0), rng, a.boot),
                    "markout_given_fill_bps": estimate(flat, lambda t, g=g: g(t, num=2, den=1), rng, a.boot),
                    "instant_sides": float(per_h(arr.sum(0), h)[:, :, bi, 0].sum()),
                }
            out["bands"][f"{coin} {hn}"] = bands
        dsum = defaultdict(lambda: 0)
        for name, v in hours.items():
            if coin in (name.split("_")[0], "pooled"):
                dsum[0] = dsum[0] + np.array(v["dollars"])
        x = dsum[0]  # (side, dband, h, field)
        def balanced(b, h, field):
            # Each side carries half the weight. A missing side has no rate.
            if not x[:, b, h, 0].all():
                return None
            return float(0.5 * sum(x[s, b, h, field] / x[s, b, h, 0] for s in (0, 1)))

        out.setdefault("by_dollars_ahead", {})[coin] = {
            hn: [{"twins": float(x[:, b, h, 0].sum()),
                  "p_fill": balanced(b, h, 1),
                  "value_bps": balanced(b, h, 2)}
                 for b in range(4)]
            for h, hn in enumerate(HORIZONS)
        }
        if coin != "pooled":
            daily = out["per_day"][coin] = {}
            for day, row in zip(names, arr):
                observed = per_h(row, 1)
                front = observed[:, :, FRONT, 0].sum(axis=(1, 2))
                back = observed[:, :, BACK, 0].sum(axis=(1, 2))
                daily[day] = (float(sb_value(observed, FRONT) - sb_value(observed, BACK))
                              if front.all() and back.all() else None)
    adj = m9.holm(np.array(ps))
    for k, p in zip(keys, adj):
        out["primary"][k]["p_holm"] = float(p)
    with open(a.out, "w") as fh:
        json.dump(out, fh, indent=1, sort_keys=True, allow_nan=False)
        fh.write("\n")
    report(out)


def fmt(e):
    if e["value"] is None:
        return "n/a"
    if e["lo"] is None:
        return f"{e['value']:+.3f}"
    return f"{e['value']:+.3f} [{e['lo']:+.3f}, {e['hi']:+.3f}]"


def report(out):
    print("# M14 results (generated by scripts/queue_value.py; do not edit)\n")
    print(f"{out['hours']} coin-hours; queue anomalies over all twins: {out['anomalies']}; "
          f"twins without a mid: {out['twins_without_mid']}.\n")
    print("## Primary: value of the front band minus the back band, side-balanced bps per twin\n")
    print("| | " + " | ".join(HORIZONS) + " |")
    print("|---|" + "---|" * len(HORIZONS))
    for coin in COINS + ("pooled",):
        cells = []
        for hn in HORIZONS:
            e = out["primary"][f"{coin} {hn}"]
            p = f", p(Holm) {e['p_holm']:.4f}" if "p_holm" in e else ""
            cells.append(fmt(e) + p)
        print(f"| {coin} | " + " | ".join(cells) + " |")
    for coin in COINS + ("pooled",):
        print(f"\n## {coin}: by place in the queue\n")
        print("| horizon | band | instant-sides | P(fill) | value bps | markout given fill bps |")
        print("|---|---|---|---|---|---|")
        for hn in HORIZONS:
            for b, v in out["bands"][f"{coin} {hn}"].items():
                print(f"| {hn} | {b} | {v['instant_sides']:.0f} | {fmt(v['p_fill'])} | {fmt(v['value_bps'])} | {fmt(v['markout_given_fill_bps'])} |")
    print(f"\n## With a maker fee of {FEE_BPS} bps (illustrative), front and back, 10 s\n")
    print("Value net of the fee is the value minus the fee times P(fill).\n")
    print("| coin | front gross | front net | back gross | back net |")
    print("|---|---|---|---|---|")
    for coin in COINS + ("pooled",):
        b = out["bands"][f"{coin} 10 s"]
        f, k = b["0.0-0.2"], b["back"]
        net = lambda v: v["value_bps"]["value"] - FEE_BPS * v["p_fill"]["value"]
        print(f"| {coin} | {f['value_bps']['value']:+.3f} | {net(f):+.3f} | {k['value_bps']['value']:+.3f} | {net(k):+.3f} |")
    print("\n## By size ahead in dollars (each twin weighs 1; point estimates)\n")
    print("| coin | horizon | " + " | ".join(DOLLAR_NAMES) + " |")
    print("|---|---|" + "---|" * 4)
    for coin, by_h in out["by_dollars_ahead"].items():
        for hn, cells in by_h.items():
            print(f"| {coin} | {hn} | " + " | ".join(
                (f"n/a, n {c['twins']:.0f}" if c["p_fill"] is None else
                 f"{c['value_bps']:+.3f} bps, P(fill) {c['p_fill']:.3f}, n {c['twins']:.0f}") for c in cells) + " |")
    print("\n## Robustness (D, bps)\n")
    print("| | " + " | ".join(next(iter(out["robustness"].values())).keys()) + " |")
    print("|---|" + "---|" * 4)
    for k, r in out["robustness"].items():
        print(f"| {k} | " + " | ".join(fmt(e) for e in r.values()) + " |")
    print("\n## Per day, D at 10 s (bps)\n")
    days = sorted({d for values in out["per_day"].values() for d in values})
    print("| coin | " + " | ".join(days) + " |")
    print("|---|" + "---|" * len(days))
    for coin, v in out["per_day"].items():
        print(f"| {coin} | " + " | ".join(f"{v[d]:+.2f}" if v.get(d) is not None else "n/a" for d in days) + " |")


# ------------------------------------------------------------------ coverage

MINUTES_PER_DAY = 1440


def minute_vectors(paths, h):
    """Per-minute [twins, value] for front and back bands, bid then ask."""
    rows = []
    for p in paths:
        twins, _, _ = read_twins(p)
        by_min = defaultdict(lambda: np.zeros(8))
        n_in = defaultdict(int)
        for t in twins:
            n_in[(t["instant_ns"], t["side"], band(t))] += 1
        for t in twins:
            o = outcomes(t)
            if o is None:
                continue
            b = band(t)
            if b in FRONT:
                k = 0
            elif b in BACK:
                k = 4
            else:
                continue
            k += 0 if t["side"] == "b" else 2
            w = 1.0 / n_in[(t["instant_ns"], t["side"], b)]
            by_min[int(t["instant_ns"]) // 60_000_000_000][k : k + 2] += (w, w * o[h][1])
        rows += [by_min[m] for m in sorted(by_min)]
    return np.array(rows)


def cov_stat(t):
    sb = lambda n, v: 0.5 * (t[..., v] / t[..., n] + t[..., v + 2] / t[..., n + 2])
    return sb(0, 1) - sb(4, 5)


def cov_shift(t, delta):
    t = t.copy()
    t[..., 1] += delta * t[..., 0]
    t[..., 3] += delta * t[..., 2]
    return t


def cmd_coverage(a):
    rng = np.random.default_rng(a.seed)
    result = {"hours": [Path(p).name for p in a.twins], "reps": a.reps, "bootstrap_draws": a.boot, "horizons": {}}
    for h, hn in enumerate(HORIZONS):
        pop = minute_vectors(a.twins, h)
        truth = float(cov_stat(pop.sum(0)))
        counts = rng.multinomial(60, np.full(len(pop), 1 / len(pop)), size=20000)
        sd_hour = float(np.nanstd(cov_stat(counts @ pop)))
        res = {"minutes": len(pop), "true_d_bps": truth, "sd_of_hourly_d_bps": sd_hour, "designs": {}}
        for share in (0.0, 0.3, 0.6):
            sd_day = sd_hour * np.sqrt(share / (1 - share)) if share else 0.0
            hits, widths = 0, []
            for _ in range(a.reps):
                c = rng.multinomial(MINUTES_PER_DAY, np.full(len(pop), 1 / len(pop)), size=10)
                days = cov_shift(c @ pop, rng.normal(0, sd_day, size=10))
                e = m9.wild_t(days, cov_stat, rng, a.boot)
                if e["lo"] is None:
                    continue
                hits += e["lo"] <= truth <= e["hi"]
                widths.append(e["hi"] - e["lo"])
            if not widths:
                sys.exit(f"{hn}, day share {share}: no valid replications for coverage")
            design = {"coverage": hits / len(widths), "median_width_bps": float(np.median(widths))}
            if len(widths) < a.reps:
                design["failed_reps"] = a.reps - len(widths)
            res["designs"][f"day_share_{share:.1f}"] = design
            print(hn, share, res["designs"][f"day_share_{share:.1f}"], file=sys.stderr, flush=True)
        res["worst_case_coverage"] = min(d["coverage"] for d in res["designs"].values())
        result["horizons"][hn] = res
    with open(a.out, "w") as fh:
        json.dump(result, fh, indent=1, sort_keys=True, allow_nan=False)
        fh.write("\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sums")
    s.add_argument("dir")
    s.add_argument("--hours", required=True)
    s.add_argument("--out", required=True)
    c = sub.add_parser("coverage")
    c.add_argument("twins", nargs="+")
    c.add_argument("--reps", type=int, default=20000)
    c.add_argument("--boot", type=int, default=999)
    c.add_argument("--seed", type=int, default=20261214)
    c.add_argument("--out", required=True)
    p = sub.add_parser("pooled")
    p.add_argument("sums")
    p.add_argument("--coverage")
    p.add_argument("--boot", type=int, default=9999)
    p.add_argument("--seed", type=int, default=20261214)
    p.add_argument("--out", required=True)
    a = ap.parse_args()
    np.seterr(all="ignore")
    {"sums": cmd_sums, "coverage": cmd_coverage, "pooled": cmd_pooled}[a.cmd](a)


if __name__ == "__main__":
    main()
