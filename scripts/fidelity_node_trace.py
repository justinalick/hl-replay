#!/usr/bin/env python3
"""Where the held-out fill test's miss goes on node data (docs/fidelity-node.md).

    scripts/fidelity_node_trace.py check <holdout.json.gz> <dump.tsv.gz>
    scripts/fidelity_node_trace.py sums <holdout dir> <trace dir> <sums.json>
    scripts/fidelity_node_trace.py report <sums.json>

`check` recomputes, without any hl-replay code, what traded past each
held-out order's place in the queue, from the events that
`examples/holdout_trace_node --dump` writes, and compares it with the
exact-place fills of `examples/holdout_node`. It keeps its own book (a list
per price level, in queue order) and counts, for each order that traded,
the size that traded behind it at its price or at a worse price, plus the
size of taker orders that came to rest through its price, while the order
rested and to the end of the block it was filled in. Exit status 1 if any
order differs.

`sums` joins the per-order outputs of `holdout_node` (<label>.json.gz) and
`holdout_trace_node` (<label>.json) and keeps sums per cell (coin, time in
force, fate, nothing ahead at add or not), for large orders, and how
concentrated the miss is:
no order ids, prices or addresses. `report` prints the tables from the sums.
"""

import collections
import gzip
import json
import os
import sys

FATES = ["filled", "canceled", "live"]
TOP = [10, 100, 1000]
LARGE_USD = 250_000  # real fill notional of a "large" order


def load(path):
    with gzip.open(path, "rt") as f:
        d = json.load(f)
    ix = {c: i for i, c in enumerate(d["columns"])}
    return d, ix


class Held:
    """One held-out order while the check follows it."""

    def __init__(self, px, sz):
        self.px, self.sz = px, sz
        self.real = self.past = 0
        self.ahead = None  # set once the order is filled: who was ahead of it
        self.gone = self.frozen = False


def check(holdout_path, dump_path):
    d, ix = load(holdout_path)
    want = {
        r[0]: r
        for r in d["rows"]
        if r[ix["filled"]] > 0 and not r[ix["excluded"]]
    }
    levels = collections.defaultdict(list)  # (side, px) -> [[oid, size]], front first
    live = {"A": {}, "B": {}}
    done = {}
    block = None

    def close():
        for side in "AB":
            for oid in [o for o, h in live[side].items() if h.gone]:
                done[oid] = live[side].pop(oid)

    with gzip.open(dump_path, "rt") as f:
        for line in f:
            t = line.rstrip("\n").split("\t")
            if t[0] == "S":
                levels[(t[1], int(t[2]))].append([int(t[3]), int(t[4])])
                continue
            oid, side, px, kind = int(t[3]), t[4], int(t[5]), t[6]
            a, b, x, cls = int(t[7]), int(t[8]), int(t[9]), t[10]
            if (t[1], t[2]) != block:
                close()
                block = (t[1], t[2])
            level = levels[(side, px)]
            if kind == "A":
                at = len(level)
                if x:  # insertBefore: directly in front of that order
                    at = next((i for i, o in enumerate(level) if o[0] == x), at)
                level.insert(at, [oid, a])
                if oid in want and oid not in live[side] and oid not in done:
                    live[side][oid] = Held(px, a)
                if cls == "3":
                    # A taker order that rests would have traded first with
                    # anything on the other side that it crosses.
                    other = "A" if side == "B" else "B"
                    for h in live[other].values():
                        crosses = px <= h.px if other == "B" else px >= h.px
                        if crosses and not h.frozen:
                            h.past += a
                continue
            at = next(i for i, o in enumerate(level) if o[0] == oid)
            traded = a - b if kind == "F" else level[at][1] if kind == "R" and x == 1 else 0
            if traded:
                for hid, h in live[side].items():
                    if hid == oid:
                        h.real += traded
                    elif h.frozen:
                        pass
                    elif h.px == px:
                        if h.gone:
                            behind = oid not in h.ahead
                        else:
                            behind = at > next(i for i, o in enumerate(level) if o[0] == hid)
                        if behind:
                            h.past += traded
                    elif (px < h.px) if side == "B" else (px > h.px):
                        h.past += traded
            if kind == "R" and oid in live[side]:
                h = live[side][oid]
                h.gone = True
                h.ahead = {o[0] for o in level[:at]}
                # A canceled order's twin is cut off before the cancel block.
                h.frozen = x != 1
            if kind in "FZ":
                level[at][1] = b
            elif kind == "R":
                level.pop(at)
    close()
    for side in "AB":
        done.update(live[side])
    differ = 0
    for oid, r in want.items():
        h = done.get(oid)
        ours = None if h is None else min(h.sz, h.past)
        if h is None or h.real != r[ix["filled"]] or ours != r[ix["exact_filled"]]:
            differ += 1
            if differ <= 10:
                print(f"differs: order {oid}: check {ours}, holdout_node {r[ix['exact_filled']]}")
    print(f"{d['label']}: {len(want)} traded orders, {differ} differ")
    return 1 if differ else 0


def sums(holdout_dir, trace_dir, dest):
    cells = collections.defaultdict(lambda: [0, 0.0, 0.0, 0.0, 0.0])
    misses, total = [], 0.0
    large = collections.defaultdict(lambda: [0, 0.0, 0.0, 0.0, 0.0])
    placement = collections.defaultdict(lambda: [0, 0.0])
    labels = []
    for name in sorted(os.listdir(holdout_dir)):
        if not name.endswith(".json.gz"):
            continue
        d, ix = load(os.path.join(holdout_dir, name))
        if ":" in d["coin"]:
            continue  # the pooled perps only
        labels.append(d["label"])
        with open(os.path.join(trace_dir, d["label"] + ".json")) as f:
            seen = dict(json.load(f)["rows"])
        scale = 10 ** -(d["px_decimals"] + d["sz_decimals"])
        for r in d["rows"]:
            filled = r[ix["filled"]]
            if r[ix["excluded"]] or filled == 0:
                continue
            usd = r[ix["px"]] * scale
            key = "/".join([
                d["coin"],
                "gtc" if r[ix["gtc"]] else "alo",
                FATES[r[ix["fate"]]],
                "front" if r[ix["ahead_at_add"]] == 0 else "behind",
            ])
            c = cells[key]
            twin = min(r[ix["twin_filled"]], filled) * usd
            row = [1, filled * usd, seen.get(r[0], 0) * usd, twin,
                   min(r[ix["exact_filled"]], filled) * usd]
            for i, x in enumerate(row):
                c[i] += x
                if row[1] >= LARGE_USD:
                    large["gtc" if r[ix["gtc"]] else "alo"][i] += x
            if row[4] > twin:
                # The twin got less than a twin at the exact place: where
                # did it stand at the end of its first block?
                real_ahead, twin_ahead = r[ix["ahead_end_of_block"]], r[ix["twin_ahead_end_of_block"]]
                where = "twin_behind" if twin_ahead > real_ahead else "same_or_ahead"
                placement[where][0] += 1
                placement[where][1] += row[4] - twin
            misses.append(filled * usd - twin)
            total += filled * usd
    misses.sort(reverse=True)
    out = {
        "labels": labels,
        "fields": ["n", "real_usd", "visible_usd", "twin_usd", "exact_usd"],
        "cells": {k: [v[0]] + [round(x, 2) for x in v[1:]] for k, v in sorted(cells.items())},
        "large_usd": LARGE_USD,
        "large": {k: [v[0]] + [round(x, 2) for x in v[1:]] for k, v in sorted(large.items())},
        "placement": {k: [v[0], round(v[1], 2)] for k, v in sorted(placement.items())},
        "orders_with_a_miss": sum(1 for m in misses if m > 0),
        "miss_usd_top": {str(n): round(sum(misses[:n]), 2) for n in TOP},
    }
    with open(dest, "w") as f:
        json.dump(out, f, indent=1)
        f.write("\n")


def report(path):
    with open(path) as f:
        s = json.load(f)
    groups = collections.defaultdict(lambda: [0, 0.0, 0.0, 0.0, 0.0])

    def add(name, v):
        for i, x in enumerate(v):
            groups[name][i] += x

    for key, v in s["cells"].items():
        coin, tif, fate, place = key.split("/")
        add("All", v)
        add(coin, v)
        add({"alo": "Post-only", "gtc": "GTC that came to rest"}[tif] + ", " + fate, v)
        add("Nothing ahead at add" if place == "front" else "Queue ahead at add", v)
    real = groups["All"][1]
    print("| | Orders | Real fills (USD) | With a trace | Exact place | Twin | No trace | Trace, in part | Placement |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    first = ["All", "BTC", "ETH", "SOL"]
    for name in first + sorted(g for g in groups if g not in first):
        n, r, vis, twin, exact = groups[name]
        if r < 0.05e6:
            continue
        pts = [(r - vis) / real, (vis - exact) / real, (exact - twin) / real]
        print(
            f"| {name} | {n:,} | {r / 1e6:.1f} M | {vis / r:.1%} | {exact / r:.1%} | {twin / r:.1%} | "
            + " | ".join(f"{100 * p + 0.0:.1f}".replace("-0.0", "0.0") for p in pts)
            + " |"
        )
    miss = real - groups["All"][3]
    print()
    for tif, (n, r, vis, twin, exact) in s["large"].items():
        print(
            f"{tif}: {n} orders with real fills of ${s['large_usd']:,} or more hold {r / 1e6:.1f} M "
            f"({100 * r / real:.1f}% of all): {vis / r:.1%} with a trace, {exact / r:.1%} exact place, "
            f"{twin / r:.1%} twin, {100 * (r - twin) / real:.1f} points of miss."
        )
    for where, (n, usd) in s["placement"].items():
        print(f"Placement, {where}: {n:,} twins filled less than at the exact place, {100 * usd / real:.2f} points.")
    print(f"Orders that traded: {groups['All'][0]:,}; with a miss: {s['orders_with_a_miss']:,}.")
    for n, usd in s["miss_usd_top"].items():
        print(f"The {n} largest misses: {usd / miss:.1%} of the miss, {100 * usd / real:.1f} points.")


def main():
    a = sys.argv[1:]
    if len(a) == 3 and a[0] == "check":
        return check(a[1], a[2])
    if len(a) == 4 and a[0] == "sums":
        return sums(a[1], a[2], a[3])
    if len(a) == 2 and a[0] == "report":
        return report(a[1])
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
