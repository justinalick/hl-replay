#!/usr/bin/env python3
"""Held-out fill test on node data: sums and report (docs/fidelity-node.md).

    scripts/fidelity_node.py sums <out dir> <sums.json.gz> [--relative-buckets]
    scripts/fidelity_node.py report <sums.json.gz> [--out results.json] > results.md

`sums` reads every <label>.json.gz written by examples/holdout_node and
keeps only sums per window, per five-minute bucket of add time and per
cell (time in force, fate, queue ahead at add). By default the bucket is
its absolute UTC index; --relative-buckets preserves the historical
window-relative method. No order ids, prices of
single orders or addresses, so the sums file can be published. `report`
builds every number of the report from the sums, with 95% percentile
bootstrap intervals that resample the five-minute buckets. On UTC sums a
bucket is drawn with every coin and part in it, as
scripts/fidelity_node_days.py draws it. On window-relative sums each
window's buckets are drawn on their own: the first published method, whose
intervals are too narrow (docs/corrections.md).
"""

import gzip
import json
import os
import random
import sys

PERPS = ("BTC", "ETH", "SOL")
BUCKET_NS = 300 * 10**9
UTC_BUCKETS = "utc_epoch_5min_v1"
RELATIVE_BUCKETS = "window_relative_5min_v1"


def bucket_basis(s):
    # Historical committed sums lack a marker. They are window-relative,
    # never UTC, even if their start happens to align with a clock bucket.
    basis = s.get("bucket_basis", RELATIVE_BUCKETS)
    if basis not in (UTC_BUCKETS, RELATIVE_BUCKETS):
        raise ValueError(f"unknown bucket basis {basis!r}")
    return basis

AHEAD_EDGES = [0, 1e4, 1e5, 1e6]  # USD queue ahead at add
SUM_KEYS = [
    "orders", "traded", "twin_traded", "untraded", "false_fills", "false_fills_ahead",
    "ahead_twins", "real", "twin", "exact", "pess", "same_first_block", "both_filled",
    "twin_earlier",
]


def ahead_bucket(usd):
    if usd <= 0:
        return "0"
    for lo, hi in zip(AHEAD_EDGES[:-1], AHEAD_EDGES[1:]):
        if lo < usd <= hi:
            return f"{int(lo)}-{int(hi)}"
    return f">{int(AHEAD_EDGES[-1])}"


def sums(out_dir, dest, *, relative_buckets=False):
    windows = []
    for name in sorted(os.listdir(out_dir)):
        if not name.endswith(".json.gz"):
            continue
        with gzip.open(os.path.join(out_dir, name), "rt") as f:
            d = json.load(f)
        ix = {c: i for i, c in enumerate(d["columns"])}
        pess = {r[0]: r for r in d["pessimistic_rows"]}
        pscale = 10 ** -d["px_decimals"]
        sscale = 10 ** -d["sz_decimals"]
        cells = {}
        excluded = 0
        origin = d["window_ns"][0] if relative_buckets else 0
        for r in d["rows"]:
            if r[ix["excluded"]]:
                excluded += 1
                continue
            px = r[ix["px"]] * pscale
            usd = lambda lots: lots * sscale * px  # noqa: E731
            bucket = (r[ix["add_ts_ns"]] - origin) // BUCKET_NS
            key = (
                int(bucket),
                "gtc" if r[ix["gtc"]] else "alo",
                ["filled", "canceled", "live"][r[ix["fate"]]],
                ahead_bucket(usd(r[ix["ahead_at_add"]])),
            )
            c = cells.setdefault(key, dict.fromkeys(SUM_KEYS, 0))
            filled, twin = r[ix["filled"]], r[ix["twin_filled"]]
            c["orders"] += 1
            c["real"] += usd(filled)
            c["twin"] += usd(twin)
            c["exact"] += usd(r[ix["exact_filled"]])
            c["pess"] += usd(pess[r[0]][2])
            real_ahead, twin_ahead = r[ix["ahead_end_of_block"]], r[ix["twin_ahead_end_of_block"]]
            ahead = real_ahead >= 0 and twin_ahead >= 0 and twin_ahead < real_ahead
            c["ahead_twins"] += ahead
            if filled > 0:
                c["traded"] += 1
                c["twin_traded"] += twin > 0
                if twin > 0:
                    c["both_filled"] += 1
                    a, b = r[ix["first_fill_block"]], r[ix["twin_first_fill_block"]]
                    c["same_first_block"] += a == b
                    c["twin_earlier"] += b < a
            else:
                c["untraded"] += 1
                c["false_fills"] += twin > 0
                c["false_fills_ahead"] += twin > 0 and ahead
        windows.append({
            "label": d["label"],
            "coin": d["coin"],
            "statuses": d["statuses"],
            "window_ns": d["window_ns"],
            "node_report": d["node_report"],
            "adds": d["adds"],
            "paid_taker_blocks": d["paid_taker_blocks"],
            "candidates": d["candidates"],
            "sampled": d["sampled"],
            "excluded_crossed": excluded,
            "px_decimals": d["px_decimals"],
            "sz_decimals": d["sz_decimals"],
            # Traded notional by group, in USD (px_lots are lots x ticks).
            "maker_traded_usd": d["eligible_traded"]["all_maker_traded_px_lots"] * pscale * sscale,
            "eligible_traded_usd": d["eligible_traded"]["traded_px_lots"] * pscale * sscale,
            "paid_priority_traded_usd": d["paid_priority_adds"]["traded_px_lots"] * pscale * sscale,
            "paid_priority_orders": d["paid_priority_adds"]["orders"],
            "one_block_traded_usd": d["within_one_block"]["traded_px_lots"] * pscale * sscale,
            "one_block_orders": d["within_one_block"]["orders"],
            "cells": [list(k) + [c[s] for s in SUM_KEYS] for k, c in sorted(cells.items())],
        })
    with gzip.open(dest, "wt") as f:
        json.dump({"bucket_basis": RELATIVE_BUCKETS if relative_buckets else UTC_BUCKETS,
                   "cell_columns": ["bucket", "tif", "fate", "ahead_usd"] + SUM_KEYS,
                   "windows": windows}, f, indent=None, sort_keys=True)
    print(f"{len(windows)} windows -> {dest}")


def load_cells(s):
    cols = s["cell_columns"]
    out = []
    for w in s["windows"]:
        for row in w["cells"]:
            c = dict(zip(cols, row))
            c["coin"] = w["coin"]
            c["cluster"] = (w["label"], c["bucket"])
            out.append(c)
    return out


def ratio(cells, num, den):
    d = sum(c[den] for c in cells)
    return sum(c[num] for c in cells) / d if d else float("nan")


def boot(cells, num, den, reps=2000, seed=1):
    by = {}
    for c in cells:
        by.setdefault(c["cluster"], []).append(c)
    keys = sorted(by)
    if sum(any(c[den] for c in by[k]) for k in keys) < 2:
        return (float("nan"), float("nan"))
    rng = random.Random(seed)
    vals = []
    for _ in range(reps):
        n = d = 0.0
        for _ in keys:
            for c in by[keys[rng.randrange(len(keys))]]:
                n += c[num]
                d += c[den]
        if d:
            vals.append(n / d)
    if not vals:
        return (float("nan"), float("nan"))
    vals.sort()
    return (vals[int(0.025 * len(vals))], vals[int(0.975 * len(vals)) - 1])


def clock_boot(cells, num, den, reps=2000, seed=1):
    """`boot` over UTC buckets, each drawn with every coin and part in it.

    The coins share the same minutes, and where a recording is cut into
    parts is not a boundary in time: clusters of (window, bucket) draw the
    five minutes two parts share as two. Draws as
    scripts/fidelity_node_days.py does, so a day that both report has one
    interval."""
    by = {}
    for c in cells:
        b = by.setdefault(c["bucket"], [0.0, 0.0])
        b[0] += c[num]
        b[1] += c[den]
    buckets = [by[k] for k in sorted(by)]
    if sum(d > 0 for _, d in buckets) < 2:
        return (float("nan"), float("nan"))
    rng = random.Random(seed)
    vals = []
    for _ in range(reps):
        n, d = map(sum, zip(*rng.choices(buckets, k=len(buckets))))
        if d:
            vals.append(n / d)
    if not vals:
        return (float("nan"), float("nan"))
    vals.sort()
    return (vals[int(0.025 * len(vals))], vals[int(0.975 * len(vals)) - 1])


def pct(x):
    return "n/a" if x != x else f"{100 * x:.1f}%"


def with_interval(value, bounds):
    lo, hi = bounds
    return pct(value) if lo != lo else f"{pct(value)} [{100 * lo:.1f}, {100 * hi:.1f}]"


def report(src, out_json=None):
    with gzip.open(src, "rt") as f:
        s = json.load(f)
    basis = bucket_basis(s)
    cells = load_cells(s)
    coins = sorted({c["coin"] for c in cells})
    res = {"bucket_basis": basis, "windows": [], "by_coin": {}, "pooled": {}}
    draw = clock_boot if basis == UTC_BUCKETS else boot

    bucket_description = ("five-minute UTC clock buckets of add time, shared by all coins and parts"
                          if basis == UTC_BUCKETS else
                          "five-minute buckets of add time that start at each window's first block, each "
                          "window's drawn on their own (the first published method; its intervals are too "
                          "narrow, see docs/corrections.md)")
    lines = ["# Held-out fill test on node data: results", "",
             f"Built by `scripts/fidelity_node.py report` from `{os.path.basename(src)}`. "
             f"Intervals: 95% percentile bootstrap over {bucket_description} "
             "(2,000 draws). USD at each order's limit price.", ""]

    lines += ["## Windows", "",
              "| Window | Coin | Statuses | Adds | Eligible | Crossed | Paid-priority adds | One-block | Maker traded (USD) |",
              "|---|---|---|---:|---:|---:|---:|---:|---:|"]
    for w in s["windows"]:
        lines.append(f"| {w['label']} | {w['coin']} | {'yes' if w['statuses'] else 'no'} | {w['adds']:,} | "
                     f"{w['candidates']:,} | {w['excluded_crossed']:,} | {w['paid_priority_orders']:,} | "
                     f"{w['one_block_orders']:,} | {w['maker_traded_usd']:,.0f} |")
        res["windows"].append({k: w[k] for k in w if k != "cells"})
    lines.append("")

    def row(name, cs):
        r = {
            "recall": ratio(cs, "twin", "real"), "recall_ci": draw(cs, "twin", "real"),
            "exact": ratio(cs, "exact", "real"), "exact_ci": draw(cs, "exact", "real"),
            "pess": ratio(cs, "pess", "real"), "pess_ci": draw(cs, "pess", "real"),
            "order_recall": ratio(cs, "twin_traded", "traded"),
            "false_fill_rate": ratio(cs, "false_fills", "untraded"),
            "false_fills": sum(c["false_fills"] for c in cs),
            "false_fills_ahead": sum(c["false_fills_ahead"] for c in cs),
            "ahead_twins": sum(c["ahead_twins"] for c in cs),
            "untraded": sum(c["untraded"] for c in cs),
            "traded": sum(c["traded"] for c in cs),
            "orders": sum(c["orders"] for c in cs),
            "real_usd": sum(c["real"] for c in cs),
        }
        line = (f"| {name} | {with_interval(r['recall'], r['recall_ci'])} | {with_interval(r['exact'], r['exact_ci'])} | "
                f"{with_interval(r['pess'], r['pess_ci'])} | {pct(r['order_recall'])} | "
                f"{r['false_fills']:,} of {r['untraded']:,} | {r['traded']:,} | {r['real_usd']:,.0f} |")
        return r, line

    lines += ["## Recall", "",
              "| | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall | False fills | Traded orders | Real fill (USD) |",
              "|---|---|---|---|---|---|---:|---:|"]
    for coin in coins:
        r, line = row(coin, [c for c in cells if c["coin"] == coin])
        res["by_coin"][coin] = r
        lines.append(line)
    perp = [c for c in cells if c["coin"] in PERPS]
    r, line = row("**BTC+ETH+SOL**", perp)
    res["pooled"]["perps"] = r
    lines.append(line)
    lines.append("")

    def table(title, key, order):
        out = [f"## By {title} (BTC+ETH+SOL)", "",
               "| | Fill recall | Exact-place | Order recall | Real fill (USD) | Orders |", "|---|---|---|---|---:|---:|"]
        res.setdefault("by_" + key, {})
        for v in order:
            cs = [c for c in perp if c[key] == v]
            if not cs or not sum(c["real"] for c in cs):
                continue
            res["by_" + key][v] = {"recall": ratio(cs, "twin", "real"), "recall_ci": draw(cs, "twin", "real"),
                                   "exact": ratio(cs, "exact", "real"), "real_usd": sum(c["real"] for c in cs)}
            r = res["by_" + key][v]
            out.append(f"| {v} | {with_interval(r['recall'], r['recall_ci'])} | {pct(ratio(cs, 'exact', 'real'))} | "
                       f"{pct(ratio(cs, 'twin_traded', 'traded'))} | {sum(c['real'] for c in cs):,.0f} | "
                       f"{sum(c['orders'] for c in cs):,} |")
        return out + [""]

    lines += table("time in force", "tif", ["alo", "gtc"])
    lines += table("fate", "fate", ["filled", "canceled", "live"])
    lines += table("queue ahead at add (USD)", "ahead_usd",
                   ["0", "0-10000", "10000-100000", "100000-1000000", ">1000000"])

    both = sum(c["both_filled"] for c in perp)
    same = sum(c["same_first_block"] for c in perp)
    earlier = sum(c["twin_earlier"] for c in perp)
    res["timing"] = {"both_filled": both, "same_first_block": same, "twin_earlier": earlier}
    lines += ["## Timing and out of reach (BTC+ETH+SOL)", "",
              f"- Orders both the real order and its twin filled: {both:,}; first fill in the same block: "
              f"{pct(same / both) if both else 'n/a'}; twin earlier: {earlier:,}.",
              f"- Twins placed ahead of the real order's place at the end of the add block: "
              f"{res['pooled']['perps']['ahead_twins']:,}; false fills among them: "
              f"{res['pooled']['perps']['false_fills_ahead']:,}."]
    pw = [w for w in s["windows"] if w["coin"] in PERPS]
    tot = sum(w["maker_traded_usd"] for w in pw)
    share = {k: sum(w[k] for w in pw) / tot if tot else float("nan") for k in
             ("eligible_traded_usd", "paid_priority_traded_usd", "one_block_traded_usd")}
    res["maker_traded_share"] = share
    lines += [f"- Share of all maker fill notional: held-out-eligible orders {pct(share['eligible_traded_usd'])}, "
              f"post-only adds that paid a priority fee (`insertBefore`, not held out) "
              f"{pct(share['paid_priority_traded_usd'])}, orders added and removed in one block "
              f"{pct(share['one_block_traded_usd'])}.", ""]
    print("\n".join(lines))
    if out_json:
        def clean(o):
            if isinstance(o, float) and o != o:
                return None
            if isinstance(o, dict):
                return {k: clean(v) for k, v in o.items()}
            if isinstance(o, (list, tuple)):
                return [clean(v) for v in o]
            return o
        with open(out_json, "w") as f:
            json.dump(clean(res), f, indent=1, sort_keys=True, allow_nan=False)


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["sums"] and (len(a) == 3 or (len(a) == 4 and a[3] == "--relative-buckets")):
        sums(a[1], a[2], relative_buckets=len(a) == 4)
    elif a[:1] == ["report"] and len(a) in (2, 4):
        report(a[1], a[3] if len(a) == 4 and a[2] == "--out" else None)
    else:
        sys.exit(__doc__)
