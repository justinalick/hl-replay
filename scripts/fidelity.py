#!/usr/bin/env python3
"""Fidelity analysis (docs/fidelity-plan.md): held-out fill predictions.

Two steps, so that the per-order outputs (about 0.5 MB an hour) stay where
they were run and only their sums are committed:

    python3 scripts/fidelity.py sums <run dir> <sums.json.gz>
    python3 scripts/fidelity.py report <sums.json.gz> --out docs/fidelity-results.json > docs/fidelity-results.md

`sums` reads every `<COIN>_<YYYYMMDD>_<HH>.json.gz` written by
`examples/holdout_sums` (through scripts/fidelity_run.sh), checks each
extract's SHA-256 against docs/m9-hours.tsv, and reduces each hour to sums
over cells (fate x time in force x queue-ahead bucket). `report` pools the
sums. Every outcome is a ratio of sums, so it is computed from them alone.
Intervals: wild cluster bootstrap-t with days as clusters, the M9 method
(scripts/m9_pooled.py, wild_t), on the delete-one-day pseudo-values.
"""

import argparse
import csv
import gzip
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from m9_pooled import wild_t  # noqa: E402

COINS = ("BTC", "ETH", "SOL")
FATES = ("filled", "canceled", "live")
TIFS = ("alo", "gtc")
BUCKETS = ("0", "(0, 10k]", "(10k, 50k]", "(50k, 250k]", "(250k, 1M]", "> 1M")
EDGES = (0.0, 10e3, 50e3, 250e3, 1e6)
CELL = ("n", "n_act", "n_pred", "n_both", "n_exact", "n_exact_both",
        "act_usd", "pred_usd", "exact_usd")
COIN_FIELDS = ("place_n", "place_eq", "place_gt", "place_lt", "place_diff_usd",
               "late_n", "late_ahead_full_usd", "late_ahead_half_usd", "late_fill_diff",
               "late_status_diff", "one_block_usd", "all_maker_usd", "excluded",
               "sampled", "candidates", "one_block_orders", "one_block_traded_orders")
NAME = re.compile(r"^(BTC|ETH|SOL)_(\d{8})_(\d{2})\.json\.gz$")
SEED = 20251217
BOOT = 9999


def bucket(usd):
    if usd <= 0:
        return 0
    for i, e in enumerate(EDGES[1:], start=1):
        if usd <= e:
            return i
    return len(EDGES)


def index():
    ix = {}
    for c in COINS:
        for f in range(3):
            for t in range(2):
                for b in range(len(BUCKETS)):
                    for k in CELL:
                        ix[(c, f, t, b, k)] = len(ix)
        for k in COIN_FIELDS:
            ix[(c, k)] = len(ix)
    return ix


IX = index()
WIDTH = len(IX)


def tsv_hashes(path):
    out = {}
    with open(path) as f:
        for r in csv.DictReader(f, delimiter="\t"):
            out[(r["coin"], r["date"], int(r["hour"]))] = (
                r["book_diffs_sha256"], r["order_statuses_sha256"], r["trades_sha256"])
    return out


def hour_sums(d):
    """One hour's output reduced to a dict of sums, plus a timing histogram."""
    coin = d["coin"]
    px_s, sz_s = 10.0 ** d["px_decimals"], 10.0 ** d["sz_decimals"]
    cols = {c: i for i, c in enumerate(d["columns"])}
    v = defaultdict(float)
    delays = defaultdict(int)
    full = {}  # oid -> (USD per lot, twin_filled, twin_status, ahead at add in lots)
    prices = []
    for r in d["rows"]:
        def g(k):
            return r[cols[k]]
        per_lot = g("px") / px_s / sz_s
        prices.append(g("px") / px_s)
        full[g("oid")] = (per_lot, g("twin_filled"), g("twin_status"), g("ahead_at_add"))
        if g("excluded"):
            v[(coin, "excluded")] += 1
            continue
        key = (coin, g("fate"), g("gtc"), bucket(g("ahead_at_add") * per_lot))
        act, pred, exact = g("filled") > 0, g("twin_filled") > 0, g("exact_filled") > 0
        v[key + ("n",)] += 1
        v[key + ("n_act",)] += act
        v[key + ("n_pred",)] += pred
        v[key + ("n_both",)] += act and pred
        v[key + ("n_exact",)] += exact
        v[key + ("n_exact_both",)] += act and exact
        v[key + ("act_usd",)] += g("filled") * per_lot
        v[key + ("pred_usd",)] += g("twin_filled") * per_lot
        v[key + ("exact_usd",)] += g("exact_filled") * per_lot
        if g("ahead_end_of_block") >= 0 and g("twin_ahead_end_of_block") >= 0:
            diff = g("twin_ahead_end_of_block") - g("ahead_end_of_block")
            v[(coin, "place_n")] += 1
            v[(coin, "place_eq")] += diff == 0
            v[(coin, "place_gt")] += diff > 0
            v[(coin, "place_lt")] += diff < 0
            v[(coin, "place_diff_usd")] += diff * per_lot
        if act and pred:
            delays[g("twin_first_fill_block") - g("first_fill_block")] += 1
    hcols = {c: i for i, c in enumerate(d["half_columns"])}
    for h in d["half_rows"]:
        per_lot, filled_full, status_full, ahead_full = full[h[hcols["oid"]]]
        v[(coin, "late_n")] += 1
        v[(coin, "late_ahead_full_usd")] += ahead_full * per_lot
        v[(coin, "late_ahead_half_usd")] += h[hcols["ahead_at_add"]] * per_lot
        v[(coin, "late_fill_diff")] += h[hcols["twin_filled"]] != filled_full
        v[(coin, "late_status_diff")] += h[hcols["twin_status"]] != status_full
    # Maker fills of the whole hour, and those of one-block orders, in USD
    # at the hour's median price (only lots are counted per order there).
    mid = float(np.median(prices)) if prices else 0.0
    ob = d["within_one_block"]
    v[(coin, "one_block_usd")] += ob["traded_lots"] / sz_s * mid
    v[(coin, "all_maker_usd")] += ob["all_maker_traded_lots"] / sz_s * mid
    v[(coin, "one_block_orders")] += ob["orders"]
    v[(coin, "one_block_traded_orders")] += ob["traded_orders"]
    v[(coin, "sampled")] += d["sampled"]
    v[(coin, "candidates")] += d["candidates"]
    return v, delays


def cmd_sums(a):
    hashes = tsv_hashes(a.tsv)
    hours, delays = {}, defaultdict(int)
    for f in sorted(a.run.glob("*.json.gz")):
        m = NAME.match(f.name)
        if not m:
            continue
        coin, day, hh = m.groups()
        man = json.loads((a.run / "manifests" / f"{coin}_{day}_{hh}.json").read_text())
        got = tuple(man[k]["sha256"] for k in ("book_diffs", "order_statuses", "trades"))
        if hashes.get((coin, day, int(hh))) != got:
            sys.exit(f"{f.name}: extract SHA-256 differs from docs/m9-hours.tsv")
        d = json.loads(gzip.decompress(f.read_bytes()))
        v, dl = hour_sums(d)
        hours[f"{coin}_{day}_{hh}"] = {"|".join(map(str, k)): x for k, x in v.items() if x}
        for k, n in dl.items():
            delays[k] += n
    out = {"hours": hours, "first_fill_delay_blocks": {str(k): n for k, n in sorted(delays.items())}}
    a.out.write_bytes(gzip.compress(json.dumps(out, sort_keys=True).encode(), mtime=0))
    print(f"{len(hours)} hours -> {a.out}")


def load(path):
    d = json.loads(gzip.decompress(path.read_bytes()))
    days = sorted({k.split("_")[1] for k in d["hours"]})
    mat = np.zeros((len(days), WIDTH))
    for name, v in d["hours"].items():
        day = name.split("_")[1]
        for k, x in v.items():
            parts = k.split("|")
            key = tuple(int(p) if p.isdigit() else p for p in parts)
            mat[days.index(day), IX[key]] += x
    return days, mat, d


def sel(coins=COINS, fates=range(3), tifs=range(2), buckets=range(len(BUCKETS))):
    """Index lists for each cell field over the chosen cells."""
    return {k: [IX[(c, f, t, b, k)] for c in coins for f in fates for t in tifs for b in buckets]
            for k in CELL}


def ratio(num, den):
    def stat(t):
        n = t[..., num].sum(-1)
        dd = t[..., den].sum(-1)
        with np.errstate(divide="ignore", invalid="ignore"):
            return n / dd
    return stat


def est(days, stat, rng):
    with np.errstate(all="ignore"):
        r = wild_t(days, stat, rng, BOOT)
    return {k: r[k] for k in ("value", "lo", "hi", "se", "leave_one_day_out") if k in r} | (
        {"status": r["status"]} if "status" in r else {})


def cell_stats(mat, s, rng):
    out = {}
    out["orders"] = float(mat[:, s["n"]].sum())
    out["orders_filled"] = float(mat[:, s["n_act"]].sum())
    out["P1_fill_recall_usd"] = est(mat, ratio(s["pred_usd"], s["act_usd"]), rng)
    out["S1_recall_orders"] = est(mat, ratio(s["n_both"], s["n_act"]), rng)
    out["S1_false_fill_rate"] = est(mat, false_rate(s), rng)
    out["S1_disagreement_brier"] = est(mat, disagreement(s), rng)
    out["S3_exact_place_recall_usd"] = est(mat, ratio(s["exact_usd"], s["act_usd"]), rng)
    out["real_fill_rate"] = float(mat[:, s["n_act"]].sum() / max(1.0, mat[:, s["n"]].sum()))
    out["predicted_fill_rate"] = float(mat[:, s["n_pred"]].sum() / max(1.0, mat[:, s["n"]].sum()))
    return out


def false_rate(s):
    def stat(t):
        fp = t[..., s["n_pred"]].sum(-1) - t[..., s["n_both"]].sum(-1)
        neg = t[..., s["n"]].sum(-1) - t[..., s["n_act"]].sum(-1)
        with np.errstate(divide="ignore", invalid="ignore"):
            return fp / neg
    return stat


def disagreement(s):
    def stat(t):
        n = t[..., s["n"]].sum(-1)
        dis = (t[..., s["n_act"]].sum(-1) + t[..., s["n_pred"]].sum(-1)
               - 2 * t[..., s["n_both"]].sum(-1))
        with np.errstate(divide="ignore", invalid="ignore"):
            return dis / n
    return stat


def coin_ratio(coins, num, den):
    return ratio([IX[(c, num)] for c in coins], [IX[(c, den)] for c in coins])


def cmd_report(a):
    days, mat, raw = load(a.sums)
    rng = np.random.default_rng(SEED)
    res = {"days": days, "hours": len(raw["hours"]), "by_coin": {}, "pooled": {}}
    groups = [(c, (c,)) for c in COINS] + [("pooled", COINS)]
    for name, coins in groups:
        g = {"all": cell_stats(mat, sel(coins), rng)}
        g["by_queue_ahead_usd"] = {
            BUCKETS[b]: cell_stats(mat, sel(coins, buckets=[b]), rng) for b in range(len(BUCKETS))}
        g["by_fate"] = {FATES[f]: cell_stats(mat, sel(coins, fates=[f]), rng) for f in range(3)}
        g["by_tif"] = {TIFS[t]: cell_stats(mat, sel(coins, tifs=[t]), rng) for t in range(2)}
        cs = lambda k: float(mat[:, [IX[(c, k)] for c in coins]].sum())  # noqa: E731
        g["S4_placement"] = {
            "orders": cs("place_n"),
            "share_equal": cs("place_eq") / max(1, cs("place_n")),
            "share_more_ahead": cs("place_gt") / max(1, cs("place_n")),
            "share_less_ahead": cs("place_lt") / max(1, cs("place_n")),
            "mean_extra_ahead_usd": cs("place_diff_usd") / max(1, cs("place_n")),
        }
        g["invisible_queue"] = {
            "orders": cs("late_n"),
            "share_of_queue_seen_by_window_30_min_later": est(
                mat, coin_ratio(coins, "late_ahead_half_usd", "late_ahead_full_usd"), rng),
            "orders_with_different_fills": cs("late_fill_diff"),
            "orders_with_different_status": cs("late_status_diff"),
        }
        g["one_block_orders"] = {
            "orders": cs("one_block_orders"),
            "traded_orders": cs("one_block_traded_orders"),
            "share_of_maker_fills_usd": est(
                mat, coin_ratio(coins, "one_block_usd", "all_maker_usd"), rng),
        }
        g["sampling"] = {"candidates": cs("candidates"), "sampled": cs("sampled"),
                         "excluded_crossed": cs("excluded")}
        (res["pooled"] if name == "pooled" else res["by_coin"]).update(
            g if name == "pooled" else {name: g})
    dl = {int(k): n for k, n in raw["first_fill_delay_blocks"].items()}
    tot = sum(dl.values())
    ks = sorted(dl)
    cum, med, p90 = 0, None, None
    for k in ks:
        cum += dl[k]
        if med is None and cum >= tot / 2:
            med = k
        if p90 is None and cum >= 0.9 * tot:
            p90 = k
    res["S5_first_fill_delay_blocks"] = {
        "orders": tot, "share_same_block": dl.get(0, 0) / max(1, tot),
        "share_earlier": sum(n for k, n in dl.items() if k < 0) / max(1, tot),
        "median": med, "p90": p90}
    res = finite(res)
    text = json.dumps(res, indent=1, sort_keys=True, allow_nan=False)
    if a.out:
        a.out.write_text(text + "\n")
    print(markdown(res))


def finite(x):
    """Undefined statistics (an empty cell, no spread across days) as null."""
    if isinstance(x, dict):
        return {k: finite(v) for k, v in x.items()}
    if isinstance(x, list):
        return [finite(v) for v in x]
    if isinstance(x, float) and not np.isfinite(x):
        return None
    return x


def pct(e):
    if e is None:
        return "n/a"
    if isinstance(e, dict):
        if e.get("value") is None:
            return "n/a"
        if e.get("lo") is None:
            return f"{100 * e['value']:.1f}%"
        return f"{100 * e['value']:.1f}% [{100 * e['lo']:.1f}, {100 * e['hi']:.1f}]"
    return f"{100 * e:.1f}%"


def markdown(res):
    out = ["# Fidelity results", "",
           f"{res['hours']} coin-hours on {len(res['days'])} days. "
           "Intervals: 95%, wild cluster bootstrap-t, days as clusters.", "",
           "| | Orders | Filled | P1 fill recall (USD) | Exact-place recall | Order recall | False-fill rate | Disagreement |",
           "|---|---|---|---|---|---|---|---|"]
    rows = [(c, res["by_coin"][c]) for c in COINS] + [("Pooled", res["pooled"])]
    for name, g in rows:
        a = g["all"]
        out.append(f"| {name} | {a['orders']:,.0f} | {a['orders_filled']:,.0f} | "
                   f"{pct(a['P1_fill_recall_usd'])} | {pct(a['S3_exact_place_recall_usd'])} | "
                   f"{pct(a['S1_recall_orders'])} | {pct(a['S1_false_fill_rate'])} | "
                   f"{pct(a['S1_disagreement_brier'])} |")
    out += ["", "## Reliability by queue ahead at add (pooled)", "",
            "| Ahead (USD) | Orders | Real fill rate | Predicted fill rate | P1 fill recall (USD) |",
            "|---|---|---|---|---|"]
    for b, a in res["pooled"]["by_queue_ahead_usd"].items():
        out.append(f"| {b} | {a['orders']:,.0f} | {pct(a['real_fill_rate'])} | "
                   f"{pct(a['predicted_fill_rate'])} | {pct(a['P1_fill_recall_usd'])} |")
    for key, title in (("by_fate", "By fate"), ("by_tif", "By time in force")):
        out += ["", f"## {title} (pooled)", "",
                "| | Orders | Filled | P1 fill recall (USD) | Order recall | False-fill rate |",
                "|---|---|---|---|---|---|"]
        for k, a in res["pooled"][key].items():
            out.append(f"| {k} | {a['orders']:,.0f} | {a['orders_filled']:,.0f} | "
                       f"{pct(a['P1_fill_recall_usd'])} | {pct(a['S1_recall_orders'])} | "
                       f"{pct(a['S1_false_fill_rate'])} |")
    out += ["", "## Placement, timing, invisible queue, one-block orders", "",
            "| | BTC | ETH | SOL | Pooled |", "|---|---|---|---|---|"]
    gs = [res["by_coin"][c] for c in COINS] + [res["pooled"]]
    out.append("| Twin placed with the real queue ahead | "
               + " | ".join(pct(g["S4_placement"]["share_equal"]) for g in gs) + " |")
    out.append("| Twin placed behind more | "
               + " | ".join(pct(g["S4_placement"]["share_more_ahead"]) for g in gs) + " |")
    out.append("| Queue seen by a window 30 min later | "
               + " | ".join(pct(g["invisible_queue"]["share_of_queue_seen_by_window_30_min_later"]) for g in gs) + " |")
    out.append("| Orders whose fills change with it | "
               + " | ".join(f"{g['invisible_queue']['orders_with_different_fills']:.0f} of {g['invisible_queue']['orders']:,.0f}" for g in gs) + " |")
    out.append("| Maker fills to one-block orders (USD) | "
               + " | ".join(pct(g["one_block_orders"]["share_of_maker_fills_usd"]) for g in gs) + " |")
    t = res["S5_first_fill_delay_blocks"]
    out += ["", f"First fill, among {t['orders']:,} orders both filled: same block {pct(t['share_same_block'])}, "
            f"twin earlier {pct(t['share_earlier'])}, median delay {t['median']} blocks, 90th percentile {t['p90']}."]
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sums")
    s.add_argument("run", type=Path)
    s.add_argument("out", type=Path)
    s.add_argument("--tsv", type=Path, default=Path(__file__).resolve().parent.parent / "docs" / "m9-hours.tsv")
    r = sub.add_parser("report")
    r.add_argument("sums", type=Path)
    r.add_argument("--out", type=Path)
    a = ap.parse_args()
    (cmd_sums if a.cmd == "sums" else cmd_report)(a)


if __name__ == "__main__":
    main()
