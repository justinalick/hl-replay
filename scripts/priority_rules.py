#!/usr/bin/env python3
"""M16 priority-rule analysis (docs/priority-rules-plan.md), from the per-hour
JSON files of examples/priority_sums.

    python3 scripts/priority_rules.py <sums dir> --hours docs/m9-hours.tsv \
        --out docs/priority-rules-results.json > docs/priority-rules-results.md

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
WINDOWS = (1, 2, 4, 8)
ARMS = ("cancel", "post_only", "baseline")
NH = 4  # horizons: block end, 1 s, 10 s, 60 s
HNAMES = {1: "1 s", 2: "10 s", 3: "60 s"}
PER_ARM = 1 + 2 * NH * 2

_m9 = importlib.util.spec_from_file_location("m9_pooled", Path(__file__).with_name("m9_pooled.py"))
m9 = importlib.util.module_from_spec(_m9)
_m9.loader.exec_module(m9)


def off(n, arm):
    return (WINDOWS.index(n) * len(ARMS) + ARMS.index(arm)) * PER_ARM


def vector(d):
    v = []
    for w in d["windows"]:
        for arm in ARMS:
            a = w[arm]
            v.append(a["size"])
            for side in (0, 1):
                for h in range(NH):
                    v += a["by_side"][side][h]
    return np.array(v, dtype=float)


def size(t, n, arm):
    return t[..., off(n, arm)]


def sb(t, n, arm, h):
    o = off(n, arm) + 1
    bps = lambda side: t[..., o + (side * NH + h) * 2 + 1] / t[..., o + (side * NH + h) * 2]
    return 0.5 * (bps(0) + bps(1)) * 1e4


def notional(t, n, arm):
    """Filled notional of both sides, from the block-end horizon."""
    o = off(n, arm) + 1
    return t[..., o + (0 * NH) * 2] + t[..., o + (1 * NH) * 2]


def share(t, n, arm, pooled=False):
    """Size the arm adds over the fills that happened. Across coins sizes are
    in different units, so the pooled share weighs fills by notional, as
    M9 does (scripts/m9_pooled.py, share)."""
    if pooled:
        return notional(t, n, arm) / notional(t, 1, "baseline")
    return size(t, n, arm) / size(t, 1, "baseline")


def load(a):
    hours = {}
    with open(a.hours) as fh:
        names = [f"{r['coin']}_{r['date']}_{int(r['hour']):02d}" for r in csv.DictReader(fh, delimiter="\t")
                 if r["status"] == "ok"]
    for name in names:
        p = Path(a.dir) / f"{name}.json"
        if not p.exists():
            sys.exit(f"missing {p}")
        with open(p) as fh:
            d = json.load(fh)
        m9.check_hour(d, name)
        bad = [w["blocks"] for w in d["windows"] if w["anomalies"]]
        if bad:
            sys.exit(f"{name}: queue anomalies at windows {bad}; find the cause first (plan)")
        hours[name] = vector(d)
    return hours


def days_of(hours, coin):
    by = defaultdict(lambda: 0)
    for name, v in hours.items():
        c, day, _ = name.split("_")
        if coin in (c, "pooled"):
            by[day] = by[day] + v
    return np.stack([by[d] for d in sorted(by)])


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
    out = {"hours": len(hours), "post_only": {}, "primary": {}, "windows": {}}
    ps, keys = [], []
    for coin in COINS + ("pooled",):
        days = days_of(hours, coin)
        w = lambda f: m9.wild_t(days, f, rng, a.boot)
        pl = coin == "pooled"
        po = {"share": w(lambda t: share(t, 1, "post_only", pl)),
              "post_only_bps": {}, "baseline_bps": {}, "gap_bps": {}}
        for h, hn in HNAMES.items():
            po["post_only_bps"][hn] = w(lambda t, h=h: sb(t, 1, "post_only", h))
            po["baseline_bps"][hn] = w(lambda t, h=h: sb(t, 1, "baseline", h))
            e = w(lambda t, h=h: sb(t, 1, "post_only", h) - sb(t, 1, "baseline", h))
            po["gap_bps"][hn] = e
            if coin != "pooled":
                out["primary"][f"{coin} {hn}"] = e
                ps.append(e["p"])
                keys.append(f"{coin} {hn}")
        out["post_only"][coin] = po
        ws = {}
        for n in WINDOWS:
            ws[n] = {
                "cancel_share": w(lambda t, n=n: share(t, n, "cancel", pl)),
                "cancel_gap_1s_bps": w(lambda t, n=n: sb(t, n, "cancel", 1) - sb(t, 1, "baseline", 1)),
                "post_only_share": w(lambda t, n=n: share(t, n, "post_only", pl)),
                "post_only_gap_1s_bps": w(lambda t, n=n: sb(t, n, "post_only", 1) - sb(t, 1, "baseline", 1)),
                "cancel_share_ratio_to_1": w(lambda t, n=n: share(t, n, "cancel", pl) / share(t, 1, "cancel", pl)),
                "post_only_share_ratio_to_1": w(lambda t, n=n: share(t, n, "post_only", pl) / share(t, 1, "post_only", pl)),
            }
            if n == 1:
                # A share divided by itself: 1 by definition, nothing to
                # infer. The bootstrap above still ran, so later draws of
                # the seeded generator are the same as before.
                for k in ("cancel_share_ratio_to_1", "post_only_share_ratio_to_1"):
                    ws[n][k] = {"value": 1.0, "status": "reference"}
        out["windows"][coin] = ws
    for k, p in zip(keys, m9.holm(np.array(ps))):
        out["primary"][k]["p_holm"] = float(p)
    with open(a.out, "w") as fh:
        json.dump(out, fh, indent=1, sort_keys=True, allow_nan=False)
        fh.write("\n")
    report(out)


def fmt(e, pct=False):
    if e["value"] is None:
        return "n/a"
    if e["lo"] is None:
        return f"{100 * e['value']:+.3f}%" if pct else f"{e['value']:+.3f}"
    s, u = (100, "%") if pct else (1, "")
    return f"{s * e['value']:+.3f}{u} [{s * e['lo']:+.3f}, {s * e['hi']:+.3f}]"


def report(out):
    print("# M16 results (generated by scripts/priority_rules.py; do not edit)\n")
    print(f"{out['hours']} coin-hours.\n")
    print("## Arm 1: fills that post-only-first hands to orders placed in the same batch\n")
    print("| coin | share of traded size | gap at 1 s (bps) | gap at 10 s | gap at 60 s |")
    print("|---|---|---|---|---|")
    for c, po in out["post_only"].items():
        gaps = []
        for hn in HNAMES.values():
            e = po["gap_bps"][hn]
            gaps.append(fmt(e) + (f", p(Holm) {e['p_holm']:.4f}" if "p_holm" in out["primary"].get(f"{c} {hn}", {}) else ""))
        print(f"| {c} | {fmt(po['share'], True)} | " + " | ".join(gaps) + " |")
    print("\nMarkouts, side-balanced bps (post-only arm / all maker fills that happened):\n")
    print("| coin | " + " | ".join(HNAMES.values()) + " |")
    print("|---|---|---|---|")
    for c, po in out["post_only"].items():
        print(f"| {c} | " + " | ".join(
            f"{fmt(po['post_only_bps'][h])} / {fmt(po['baseline_bps'][h])}" for h in HNAMES.values()) + " |")
    print("\n## Arm 2: blocks merged n at a time (sensitivity; mechanical, not bounds)\n")
    print("| coin | n | cancel arm share | cancel gap 1 s (bps) | post-only share | post-only gap 1 s (bps) |")
    print("|---|---|---|---|---|---|")
    for c, ws in out["windows"].items():
        for n, v in ws.items():
            print(f"| {c} | {n} | {fmt(v['cancel_share'], True)} | {fmt(v['cancel_gap_1s_bps'])} | "
                  f"{fmt(v['post_only_share'], True)} | {fmt(v['post_only_gap_1s_bps'])} |")


if __name__ == "__main__":
    main()
