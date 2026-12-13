#!/usr/bin/env python3
"""Check DESIGN.md D3 (one Oxford block time is one block) against node fills.

Inputs:

* Hyperliquid's own `node_fills_by_block` hourly files, from the public
  requester-pays bucket `s3://hl-mainnet-node-data/node_fills_by_block/hourly/`
  (one JSON line per block that has fills: `block_number`, `block_time`,
  `events`). Plain, `.gz` or `.lz4` (needs the `lz4` command).
* Optionally the Oxford trade files for the same hours (`trades_2025_12.tar`
  members `YYYYMMDD/H.gz`, Zenodo record 18184441, CC BY 4.0), to join each
  Oxford trade to the node block it printed in.

Nothing is written; the report goes to stdout as JSON. The inputs stay where
they are and are never committed (ROADMAP.md rule 9).

Usage:
    check_node_blocks.py --node 0.lz4 1.lz4 [--oxford 0.gz 1.gz]
"""

import argparse
import calendar
import collections
import gzip
import json
import subprocess
import sys


def open_lines(path):
    if path.endswith(".lz4"):
        p = subprocess.Popen(["lz4", "-dc", path], stdout=subprocess.PIPE)
        yield from p.stdout
        if p.wait() != 0:
            sys.exit(f"lz4 failed on {path}")
    elif path.endswith(".gz"):
        with gzip.open(path, "rb") as fh:
            yield from fh
    else:
        with open(path, "rb") as fh:
            yield from fh


def time_ns(iso):
    """Nanoseconds since the epoch of `2025-12-01T00:00:00.123456789` (UTC)."""
    whole, _, frac = iso.rstrip("Z").partition(".")
    date, clock = whole.split("T")
    y, mo, d = (int(x) for x in date.split("-"))
    h, mi, sec = (int(x) for x in clock.split(":"))
    secs = calendar.timegm((y, mo, d, h, mi, sec))
    return secs * 1_000_000_000 + int(frac.ljust(9, "0")[:9] or 0)


def read_node(paths):
    """Per block: time; per trade (tid): coin, px, sz, oids, block."""
    block_time = {}
    trades = {}
    order_errors = 0
    prev = None
    for path in paths:
        for line in open_lines(path):
            if not line.strip():
                continue
            r = json.loads(line)
            n = r["block_number"]
            t = time_ns(r["block_time"])
            if prev is not None and (n <= prev[0] or t < prev[1]):
                order_errors += 1
            prev = (n, t)
            if n in block_time and block_time[n] != t:
                sys.exit(f"block {n} has two block times")
            block_time[n] = t
            for _user, f in r["events"]:
                tr = trades.setdefault(
                    f["tid"],
                    {"coin": f["coin"], "px": f["px"], "sz": f["sz"], "oids": set(), "blocks": set()},
                )
                tr["oids"].add(f["oid"])
                tr["blocks"].add(n)
    return block_time, trades, order_errors


def node_report(block_time):
    by_time = collections.defaultdict(list)
    for n, t in block_time.items():
        by_time[t].append(n)
    shared = {t: ns for t, ns in by_time.items() if len(ns) > 1}
    nums = sorted(block_time)
    gaps = sorted((block_time[b] - block_time[a]) / 1e6 for a, b in zip(nums, nums[1:]) if b == a + 1)
    return {
        "blocks_with_fills": len(block_time),
        "block_number_first": nums[0],
        "block_number_last": nums[-1],
        "blocks_in_range": nums[-1] - nums[0] + 1,
        "block_times_shared_by_several_blocks": len(shared),
        "examples_shared": [[t, ns] for t, ns in list(shared.items())[:5]],
        "adjacent_block_gap_ms_p50": gaps[len(gaps) // 2] if gaps else None,
        "adjacent_block_gap_ms_min": gaps[0] if gaps else None,
        "adjacent_block_gaps_zero": sum(1 for g in gaps if g == 0),
    }


def oxford_report(paths, block_time, trades, coins):
    key = collections.defaultdict(set)  # (coin, px, sz, oids) -> node blocks
    for tr in trades.values():
        if tr["coin"] in coins:
            key[(tr["coin"], tr["px"], tr["sz"], frozenset(tr["oids"]))] |= tr["blocks"]
    stats = collections.Counter()
    time_blocks = collections.defaultdict(set)  # Oxford time -> node blocks
    block_times = collections.defaultdict(set)  # node block -> Oxford times
    lo, hi = min(block_time.values()), max(block_time.values())
    for path in paths:
        for line in open_lines(path):
            r = json.loads(line)
            if r["coin"] not in coins:
                continue
            t = time_ns(r["time"])
            if not lo <= t <= hi:
                stats["outside_node_window"] += 1
                continue
            oids = frozenset(s["oid"] for s in r["side_info"])
            blocks = key.get((r["coin"], r["px"], r["sz"], oids))
            if not blocks:
                stats["unmatched"] += 1
                continue
            stats["matched"] += 1
            if len(blocks) > 1:
                stats["matched_to_several_blocks"] += 1
            for n in blocks:
                time_blocks[t].add(n)
                block_times[n].add(t)
                stats["time_equal" if block_time[n] == t else "time_differs"] += 1
    return {
        "coins": sorted(coins),
        **dict(stats),
        "oxford_block_times": len(time_blocks),
        "oxford_times_spanning_several_blocks": sum(1 for v in time_blocks.values() if len(v) > 1),
        "node_blocks": len(block_times),
        "node_blocks_with_several_oxford_times": sum(1 for v in block_times.values() if len(v) > 1),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--node", nargs="+", required=True, help="node_fills_by_block hourly files, in order")
    ap.add_argument("--oxford", nargs="*", default=[], help="Oxford trade files for the same hours")
    ap.add_argument("--coins", default="BTC,ETH,SOL")
    a = ap.parse_args()
    block_time, trades, order_errors = read_node(a.node)
    out = {"node": node_report(block_time), "node_order_errors": order_errors}
    if a.oxford:
        out["oxford"] = oxford_report(a.oxford, block_time, trades, set(a.coins.split(",")))
    json.dump(out, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
