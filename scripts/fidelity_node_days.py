#!/usr/bin/env python3
"""Held-out fill test on node data, day by day (docs/fidelity-node-days-plan.md).

    scripts/fidelity_node_days.py <sums.json.gz>... [--out results.json] [--legacy-relative] > results.md

Reads the sums files of `scripts/fidelity_node.py sums` (one per recorded
day) and reports each day, all days together and the difference between the
last day and the first. Window labels must be <NAME>_<YYYYMMDD> with an
optional _<part>. Fresh input must use absolute UTC buckets; legacy
window-relative sums cannot be rebucketed without the original order rows.
--legacy-relative reproduces the published legacy analysis, not UTC intervals.

The coins of one day share the same minutes, so one market move hits all of
them at once. The bootstrap here therefore redraws five-minute buckets of
clock time with every coin in them, inside each day. The intervals cover the
minutes of the days that were recorded. They do not cover other days.
"""

import argparse
from datetime import datetime, timezone
import gzip
import json
import random

from fidelity_node import BUCKET_NS, PERPS, RELATIVE_BUCKETS, UTC_BUCKETS, bucket_basis, load_cells

REPS = 2000
SEED = 1
MEASURES = [("recall", "twin"), ("exact", "exact"), ("pess", "pess")]
GOLD = "xyz:GOLD"


def day_part(label):
    """`BTC_20261216_a` -> (`20261216`, `a`)."""
    bits = label.split("_")
    if len(bits) not in (2, 3) or len(bits[1]) != 8 or not bits[1].isdigit():
        raise ValueError(f"window label {label!r} is not <NAME>_<YYYYMMDD>[_<part>]")
    return bits[1], bits[2] if len(bits) == 3 else ""


def load(paths, *, legacy_relative=False):
    cells, windows, seen = [], [], set()
    for p in paths:
        with gzip.open(p, "rt") as f:
            s = json.load(f)
        basis = bucket_basis(s)
        expected = RELATIVE_BUCKETS if legacy_relative else UTC_BUCKETS
        if basis != expected:
            if basis == RELATIVE_BUCKETS:
                raise ValueError(f"{p}: window-relative sums cannot recover exact UTC buckets; "
                                 "regenerate from order rows with fidelity_node.py sums, or "
                                 "use --legacy-relative to reproduce the old intervals")
            raise ValueError(f"{p}: --legacy-relative requires only window-relative sums")
        for w in s["windows"]:
            if w["label"] in seen:
                raise ValueError(f"window {w['label']} is in two sums files")
            seen.add(w["label"])
            windows.append(w)
        for c in load_cells(s):
            c["day"], part = day_part(c["cluster"][0])
            if legacy_relative:
                c["clock"] = (part, c["bucket"])
            else:
                bucket = c["bucket"]
                if type(bucket) is not int:
                    raise ValueError(f"{p}: UTC bucket must be an integer")
                # Verify labels and clock agree. A market/part name is not a
                # cluster boundary; windows crossing midnight need day-specific
                # inputs so window-level maker totals stay on the same day.
                utc_day = datetime.fromtimestamp(bucket * (BUCKET_NS // 10**9), timezone.utc).strftime("%Y%m%d")
                if utc_day != c["day"]:
                    raise ValueError(f"{p}: UTC bucket {bucket} belongs to {utc_day}, not {c['day']}")
                c["clock"] = bucket
            cells.append(c)
    return cells, windows


def ratio(num, den):
    return num / den if den else float("nan")


def draws(cells, key):
    """One bootstrap list of recall per day: redraws clock buckets."""
    by = {}
    for c in cells:
        b = by.setdefault(c["day"], {}).setdefault(c["clock"], [0.0, 0.0])
        b[0] += c[key]
        b[1] += c["real"]
    rng = random.Random(SEED)
    out = {}
    for day in sorted(by):
        buckets = [by[day][k] for k in sorted(by[day])]
        out[day] = [
            tuple(map(sum, zip(*rng.choices(buckets, k=len(buckets))))) for _ in range(REPS)
        ]
    return out


def interval(vals):
    v = sorted(x for x in vals if x == x)
    if len(v) < REPS // 2:
        return [float("nan"), float("nan")]
    return [v[int(0.025 * len(v))], v[int(0.975 * len(v)) - 1]]


def supports_interval(cells):
    # Draw all clock buckets, but a second bucket with no actual fills
    # cannot establish variation in the denominator of a recall estimate.
    by_day = {}
    for c in cells:
        if c["real"]:
            by_day.setdefault(c["day"], set()).add(c["clock"])
    return any(len(clocks) >= 2 for clocks in by_day.values())


def summary(cells):
    real = sum(c["real"] for c in cells)
    r = {
        "real_usd": real,
        "orders": sum(c["orders"] for c in cells),
        "traded": sum(c["traded"] for c in cells),
        "untraded": sum(c["untraded"] for c in cells),
        "false_fills": sum(c["false_fills"] for c in cells),
        "order_recall": ratio(sum(c["twin_traded"] for c in cells), sum(c["traded"] for c in cells)),
    }
    supported = supports_interval(cells)
    for name, key in MEASURES:
        r[name] = ratio(sum(c[key] for c in cells), real)
        d = draws(cells, key)
        r[name + "_ci"] = interval(
            ratio(sum(x[0] for x in rep), sum(x[1] for x in rep)) for rep in zip(*d.values())
        ) if supported else [float("nan")] * 2
    # How much one five-minute bucket carries.
    by = {}
    for c in cells:
        b = by.setdefault((c["day"], c["clock"]), [0.0, 0.0])
        b[0] += c["twin"]
        b[1] += c["real"]
    top = max(by.values(), key=lambda b: b[1])
    r["buckets"] = len(by)
    r["top_bucket_share"] = ratio(top[1], real)
    r["recall_without_top_bucket"] = ratio(sum(c["twin"] for c in cells) - top[0], real - top[1])
    return r


def difference(cells, first, last):
    """Recall on the last day minus the first, in points of notional."""
    d = draws(cells, "twin")
    a, b = (ratio(sum(c["twin"] for c in cells if c["day"] == x),
                  sum(c["real"] for c in cells if c["day"] == x)) for x in (first, last))
    bounds = interval(ratio(*y) - ratio(*x) for x, y in zip(d[first], d[last]))
    if not all(supports_interval(c for c in cells if c["day"] == day) for day in (first, last)):
        bounds = [float("nan")] * 2
    return {"points": b - a, "ci": bounds}


def pct(x):
    return "n/a" if x != x else f"{100 * x:.1f}%"


def with_ci(r, name):
    lo, hi = r[name + "_ci"]
    return pct(r[name]) if lo != lo else f"{pct(r[name])} [{100 * lo:.1f}, {100 * hi:.1f}]"


def report(paths, *, legacy_relative=False):
    cells, windows = load(paths, legacy_relative=legacy_relative)
    days = sorted({c["day"] for c in cells})
    coins = sorted({c["coin"] for c in cells})
    groups = [("BTC+ETH+SOL", lambda c: c["coin"] in PERPS)]
    groups += [(coin, lambda c, coin=coin: c["coin"] == coin) for coin in coins]
    groups += [("BTC+ETH+SOL post-only", lambda c: c["coin"] in PERPS and c["tif"] == "alo"),
               ("BTC+ETH+SOL GTC", lambda c: c["coin"] in PERPS and c["tif"] == "gtc")]
    res = {"bucket_basis": RELATIVE_BUCKETS if legacy_relative else UTC_BUCKETS,
           "days": days, "groups": {}, "maker_share": {}}
    method = ("window-relative five-minute buckets grouped by part, inside each day "
              "(legacy method; not shared UTC clock buckets)"
              if legacy_relative else "five-minute UTC clock buckets shared by all coins and parts, inside each day")
    out = ["# Held-out fill test on node data, day by day: results", "",
           "Built by `scripts/fidelity_node_days.py`. Intervals: 95% percentile bootstrap over "
           f"{method} ({REPS:,} draws). "
           "USD at each order's limit price.", "", "## Recall", "",
           "| Orders | Day | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall "
           "| False fills | Traded orders | Real fill (USD) |",
           "|---|---|---|---|---|---|---|---:|---:|"]
    for name, keep in groups:
        mine = [c for c in cells if keep(c)]
        have = [d for d in days if any(c["day"] == d for c in mine)]
        g = res["groups"][name] = {d: summary([c for c in mine if c["day"] == d]) for d in have}
        if len(have) > 1:
            g["all"] = summary(mine)
            g["difference"] = difference(mine, have[0], have[-1])
        for d in have + (["all"] if len(have) > 1 else []):
            r = g[d]
            out.append(f"| {name} | {d} | {with_ci(r, 'recall')} | {with_ci(r, 'exact')} | "
                       f"{with_ci(r, 'pess')} | {pct(r['order_recall'])} | "
                       f"{r['false_fills']:,} of {r['untraded']:,} | {r['traded']:,} | {r['real_usd']:,.0f} |")
    out += ["", "## Last day minus first day", "",
            "| Orders | Difference in fill recall (points) |", "|---|---|"]
    for name, g in res["groups"].items():
        if "difference" in g:
            x = g["difference"]
            points, (lo, hi) = x["points"], x["ci"]
            label = "n/a" if points != points else f"{100 * points:+.1f}"
            bounds = "" if lo != lo else f" [{100 * lo:+.1f}, {100 * hi:+.1f}]"
            out.append(f"| {name} | {label}{bounds} |")
    out += ["", "## How much one five-minute bucket carries", "",
            "| Orders | Day | Buckets | Largest bucket's share of real fills | Fill recall without it |",
            "|---|---|---:|---:|---:|"]
    for name, g in res["groups"].items():
        for d, r in g.items():
            if d != "difference":
                out.append(f"| {name} | {d} | {r['buckets']} | {pct(r['top_bucket_share'])} | "
                           f"{pct(r['recall_without_top_bucket'])} |")
    out += ["", "## Share of all maker fill notional", "",
            "| Coins | Day | Held-out eligible | Paid a priority fee | Added and removed in one block "
            "| Maker traded (USD) |", "|---|---|---:|---:|---:|---:|"]
    for name, keep in groups[:1] + [g for g in groups if g[0] == GOLD]:
        for d in days:
            ws = [w for w in windows if keep(w) and day_part(w["label"])[0] == d]
            total = sum(w["maker_traded_usd"] for w in ws)
            if not total:
                continue
            m = {k: sum(w[k + "_traded_usd"] for w in ws) / total
                 for k in ("eligible", "paid_priority", "one_block")}
            res["maker_share"].setdefault(name, {})[d] = {**m, "maker_traded_usd": total}
            out.append(f"| {name} | {d} | {pct(m['eligible'])} | {pct(m['paid_priority'])} | "
                       f"{pct(m['one_block'])} | {total:,.0f} |")
    return res, "\n".join(out)


def clean(o):
    if isinstance(o, float) and o != o:
        return None
    if isinstance(o, dict):
        return {k: clean(v) for k, v in o.items()}
    if isinstance(o, list):
        return [clean(v) for v in o]
    return o


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("sums", nargs="+")
    parser.add_argument("--out")
    parser.add_argument("--legacy-relative", action="store_true")
    args = parser.parse_args()
    try:
        results, text = report(args.sums, legacy_relative=args.legacy_relative)
    except ValueError as exc:
        parser.error(str(exc))
    print(text)
    if args.out:
        with open(args.out, "w") as f:
            json.dump(clean(results), f, indent=1, sort_keys=True, allow_nan=False)
