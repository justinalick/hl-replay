#!/usr/bin/env python3
"""Held-out test of orders that paid a priority fee: sums and report
(docs/fidelity-paid.md, method in docs/fidelity-paid-plan.md).

    scripts/fidelity_paid.py sums <out dir> <sums.json.gz>
    scripts/fidelity_paid.py report <sums.json.gz> [--out results.json] > results.md
    scripts/fidelity_paid.py bracket <sums.json.gz> [<published sums.json.gz>] > bracket.md

`sums` adds up the <label>.json files examples/holdout_paid wrote, to one
row per five minutes and group (what the bootstrap needs) and one table
each by fate, queue ahead and rate over all windows of the perps. `report`
builds every number from them. `bracket` reads the sums of a run made with
`--first-in-block` (docs/fidelity-node.md): recall with each twin last and
first in its block. Given the published sums too, it fails unless the
default pass has the same totals.

The five minutes are the bootstrap's clusters, and the outputs say how they
were counted. Counted on the UTC clock (the default of holdout_paid), a
bucket is drawn with every coin and every part of the recording in it, as
scripts/fidelity_node.py draws it. Counted from each window's first event
(`--relative-buckets`, and every output without a marker), each window's
buckets are drawn on their own: the first published method, whose intervals
are too narrow (docs/corrections.md).
"""

import gzip
import io
import json
import os
import random
import sys

GROUPS = {
    "jumped": "Paid and went ahead (`insertBefore`)",
    "paid_back": "Paid, nothing to go ahead of",
    "unpaid": "Post-only, paid nothing",
    "gtc": "GTC that came to rest",
}
PAID = ("jumped", "paid_back")
TABLES = {
    "fate": ["filled", "canceled", "live"],
    "ahead_usd": ["0", "0-10k", "10k-100k", "100k-1M", ">1M"],
    "rate": ["<=0.001bp", "0.001-0.01bp", "0.01-0.05bp", ">0.05bp"],
}
# Published rows hold the fills of at least this many orders.
MIN_TRADED = 5
UTC_BUCKETS = "utc_epoch_5min_v1"
RELATIVE_BUCKETS = "window_relative_5min_v1"


def bucket_basis(s):
    # The first published sums, and the outputs they were added up from,
    # carry no marker. They are window-relative, never UTC.
    basis = s.get("bucket_basis", RELATIVE_BUCKETS)
    if basis not in (UTC_BUCKETS, RELATIVE_BUCKETS):
        raise ValueError(f"unknown bucket basis {basis!r}")
    return basis


def is_perp(coin):
    return coin in ("BTC", "ETH", "SOL")


def add_to(table, key, row):
    c = table.setdefault(key, dict.fromkeys(row, 0.0))
    for k, v in row.items():
        c[k] += v


def rounded(row):
    return {k: round(v, 2) for k, v in row.items()}


def fold(rows, same, order):
    """Join each row with fewer than MIN_TRADED traded orders to the next one
    of its kind (the last to the one before), so that no row is the fills of
    one or two orders. Rows where nothing traded stay."""
    out, kinds = [], {}
    for r in sorted(rows, key=lambda r: ([r[k] for k in same], r[order])):
        kinds.setdefault(tuple(r[k] for k in same), []).append(dict(r))
    for rs in kinds.values():
        i = 0
        while i < len(rs):
            if 0 < rs[i]["traded"] < MIN_TRADED and len(rs) > 1:
                thin = rs.pop(i)
                into = rs[min(i, len(rs) - 1)]
                for k, v in thin.items():
                    if k not in (*same, order):
                        into[k] = round(into[k] + v, 2)
                i = min(i, len(rs) - 1)
            else:
                i += 1
        out += rs
    return out


def fold_coverage(groups):
    """The same for the two groups of orders that were not eligible."""
    g = dict(groups)
    thin = g.get("not_eligible_jumped")
    if thin and 0 < thin["traded_orders"] < MIN_TRADED:
        other = g["not_eligible_other"]
        g["not_eligible_other"] = {k: other[k] + thin[k] for k in other}
        del g["not_eligible_jumped"]
    return g


def without_thin_rows(d):
    for w in d["windows"]:
        w["coverage"]["groups"] = fold_coverage(w["coverage"]["groups"])
    d["buckets"] = fold(d["buckets"], ("coin", "label", "group"), "bucket")
    d["tables"] = {t: [r for r in rows if not 0 < r["traded"] < MIN_TRADED]
                   for t, rows in d["tables"].items()}
    return d


def sums(out_dir, dest):
    windows, buckets, tables, bases = [], [], {t: {} for t in TABLES}, {}
    for name in sorted(os.listdir(out_dir)):
        if not name.endswith(".json"):
            continue
        with open(os.path.join(out_dir, name)) as f:
            d = json.load(f)
        bases.setdefault(bucket_basis(d), []).append(name)
        by_bucket = {}
        for r in d["cells"]:
            c = dict(zip(d["cell_columns"], r))
            row = {k: c[k] for k in d["cell_columns"][5:]}
            add_to(by_bucket, (c["bucket"], c["group"]), row)
            if is_perp(d["coin"]):
                for t in TABLES:
                    add_to(tables[t], (c["group"], c[t]), row)
        buckets += [
            {"coin": d["coin"], "label": d["label"], "bucket": b, "group": g, **rounded(row)}
            for (b, g), row in sorted(by_bucket.items())
        ]
        windows.append({k: d[k] for k in d if k not in ("cells", "cell_columns", "bucket_basis")})
    if len(bases) != 1:
        # Bucket 3 of one window and bucket 5,991,493 of another are not
        # the same kind of thing, and nothing here can turn one into the other.
        sys.exit("the outputs must all count their buckets the same way: "
                 + "; ".join(f"{b}: {', '.join(names)}" for b, names in sorted(bases.items())))
    out = {
        "bucket_basis": next(iter(bases)),
        "windows": windows,
        "buckets": buckets,
        "tables": {
            t: [{"group": g, t: v, **rounded(row)} for (g, v), row in sorted(rows.items())]
            for t, rows in tables.items()
        },
    }
    out = without_thin_rows(out)
    with gzip.GzipFile(dest, "wb", mtime=0) as raw, io.TextIOWrapper(raw) as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")
    print(f"{len(windows)} windows -> {dest}")


def total(cells, k):
    return sum(c[k] for c in cells)


def ratio(cells, num, den):
    d = total(cells, den)
    return total(cells, num) / d if d else None


def boot(cells, num, den, reps=2000, seed=1):
    """95% percentile bootstrap over five-minute buckets counted from each
    window's first event, each window's drawn on their own: the first
    published method (docs/corrections.md)."""
    by = {}
    for c in cells:
        n, d = by.get((c["label"], c["bucket"]), (0.0, 0.0))
        by[(c["label"], c["bucket"])] = (n + c[num], d + c[den])
    keys = sorted(by)
    if sum(d > 0 for _, d in by.values()) < 2:
        return None
    rng = random.Random(seed)
    vals = []
    for _ in range(reps):
        draw = [by[keys[rng.randrange(len(keys))]] for _ in keys]
        d = sum(x[1] for x in draw)
        if d:
            vals.append(sum(x[0] for x in draw) / d)
    if not vals:
        return None
    vals.sort()
    return [vals[int(0.025 * len(vals))], vals[int(0.975 * len(vals)) - 1]]


def clock_boot(cells, num, den, reps=2000, seed=1):
    """`boot` over UTC buckets, each drawn with every coin and part in it.

    The coins share the same minutes, and where a recording is cut into
    parts is not a boundary in time. Draws as `clock_boot` of
    scripts/fidelity_node.py does, so the same orders get the same
    interval from either script."""
    by = {}
    for c in cells:
        b = by.setdefault(c["bucket"], [0.0, 0.0])
        b[0] += c[num]
        b[1] += c[den]
    buckets = [by[k] for k in sorted(by)]
    if sum(d > 0 for _, d in buckets) < 2:
        return None
    rng = random.Random(seed)
    vals = []
    for _ in range(reps):
        n, d = map(sum, zip(*rng.choices(buckets, k=len(buckets))))
        if d:
            vals.append(n / d)
    if not vals:
        return None
    vals.sort()
    return [vals[int(0.025 * len(vals))], vals[int(0.975 * len(vals)) - 1]]


def draw_for(s):
    """The bootstrap that fits how the sums count their buckets."""
    return clock_boot if bucket_basis(s) == UTC_BUCKETS else boot


def bucket_description(s):
    if bucket_basis(s) == UTC_BUCKETS:
        return "five-minute UTC clock buckets of add time, shared by all coins and parts"
    return ("five-minute buckets of add time that start at each window's first event, each window's "
            "drawn on their own (the first published method; its intervals are too narrow, see "
            "docs/corrections.md)")


def pct(x):
    return "-" if x is None else f"{100 * x:.1f}%"


def ci(cells, num, den, draw):
    b = draw(cells, num, den)
    return pct(ratio(cells, num, den)) + (f" [{100 * b[0]:.1f}, {100 * b[1]:.1f}]" if b else "")


def stats(cells, draw):
    keys = {
        "recall": ("twin", "real"), "exact": ("exact", "real"), "of_exact": ("twin", "exact"),
        "over": ("over", "real"), "same_place": ("place_same", "placed"),
        "queue_ratio": ("ahead_twin", "ahead_real"), "order_recall": ("twin_traded", "traded"),
        "same_first_block": ("same_first_block", "both_filled"),
        "zero": ("zero", "real"), "zero_queue_ratio": ("zero_ahead_twin", "zero_ahead_real"),
        "top": ("top", "real"), "top_over": ("top_over", "real"),
    }
    out = {k: ratio(cells, *v) for k, v in keys.items()}
    out.update({f"{k}_ci": draw(cells, *keys[k]) for k in ("recall", "exact", "of_exact", "zero", "top")})
    out.update({k: total(cells, k) for k in (
        "orders", "traded", "real", "false_fills", "false_usd", "top_false_fills",
        "placed", "place_same", "place_ahead", "place_behind")})
    return out


def report(src, out_json=None):
    with gzip.open(src, "rt") as f:
        s = json.load(f)
    cells = s["buckets"]
    draw = draw_for(s)
    perps = [c for c in cells if is_perp(c["coin"])]
    coins = sorted({w["coin"] for w in s["windows"]}, key=lambda c: (not is_perp(c), c))
    of = lambda cs, *g: [c for c in cs if c["group"] in g]  # noqa: E731
    res = {"bucket_basis": bucket_basis(s), "placements": {}, "groups": {}, "jumped_by_coin": {},
           "coverage": {}, "tables": {}}
    out = ["# Held-out orders that paid a priority fee: results", "",
           f"Built by `scripts/fidelity_paid.py report` from `{os.path.basename(src)}`. Intervals: 95% "
           f"percentile bootstrap over {bucket_description(s)} (2,000 draws). USD at each "
           "order's limit price. The perps are BTC, ETH and SOL.", ""]

    out += ["## Placement rule against the node's own placements (no fills)", "",
            "| | Orders that paid | Went ahead of someone | Rule gives the same place | of those that went ahead | Same, ages not cut to whole ms |",
            "|---|---:|---:|---:|---:|---:|"]
    def rate(n, d):
        return f" ({100 * n / d:.3f}%)" if d else " (n/a)"

    def queue(x):
        return "-" if x is None else f"{x:.2f}"

    for coin in coins + ["perps"]:
        ws = [w["placements"] for w in s["windows"]
              if w["coin"] == coin or (coin == "perps" and is_perp(w["coin"]))]
        if not ws:
            continue
        p = {k: sum(w[k] for w in ws) for k in ws[0]}
        res["placements"][coin] = p
        out.append(f"| {coin} | {p['paid']:,} | {p['jumped']:,} | {p['exact']:,}{rate(p['exact'], p['paid'])} | "
                   f"{p['jumped_exact']:,}{rate(p['jumped_exact'], p['jumped'])} | {p['exact_uncut']:,} |")
    out.append("")

    out += ["## Held-out fills, perps, by what the order paid", "",
            "| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Twin / exact | Over-fill | False fills | Same queue place |",
            "|---|---:|---:|---:|---|---|---|---:|---:|---:|"]

    def shown(r, key):
        bounds = r[key + "_ci"]
        return pct(r[key]) + (f" [{100 * bounds[0]:.1f}, {100 * bounds[1]:.1f}]" if bounds else "")

    def line(name, cs):
        r = stats(cs, draw)
        out.append(f"| {name} | {r['orders']:,.0f} | {r['traded']:,.0f} | {r['real']:,.0f} | {shown(r, 'recall')} | "
                   f"{shown(r, 'exact')} | {shown(r, 'of_exact')} | {pct(r['over'])} | "
                   f"{r['false_fills']:,.0f} of {r['orders'] - r['traded']:,.0f} | {pct(r['same_place'])} |")
        return r

    for g, name in GROUPS.items():
        res["groups"][g] = line(name, of(perps, g))
    res["groups"]["all"] = line("**All held-out orders**", perps)
    out += ["", "## Paid and went ahead (`insertBefore`), by coin", "",
            "| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Twin / exact | Over-fill | False fills | Same queue place |",
            "|---|---:|---:|---:|---|---|---|---:|---:|---:|"]
    for coin in coins:
        res["jumped_by_coin"][coin] = line(coin, of([c for c in cells if c["coin"] == coin], "jumped"))

    out += ["", "## Controls: the same orders with another fee, perps", "",
            "| Twin pays | Fill recall, went ahead | Fill recall, all that paid | Over-fill, all that paid | False fills | Queue ahead, twin / real |",
            "|---|---|---|---:|---:|---:|"]
    j = res["groups"]["jumped"]
    sp = stats(of(perps, *PAID), draw)
    res["groups"]["all_paid"] = sp
    out += [f"| nothing | {shown(j, 'zero')} | {shown(sp, 'zero')} | - | - | {queue(sp['zero_queue_ratio'])} |",
            f"| what the order paid | {shown(j, 'recall')} | {shown(sp, 'recall')} | {pct(sp['over'])} | "
            f"{sp['false_fills']:,.0f} | {queue(sp['queue_ratio'])} |",
            f"| 100 bp | {shown(j, 'top')} | {shown(sp, 'top')} | {pct(sp['top_over'])} | "
            f"{sp['top_false_fills']:,.0f} | - |", ""]

    for t, order in TABLES.items():
        name = {"fate": "how the order ended", "ahead_usd": "queue ahead at add (USD)", "rate": "rate paid"}[t]
        out += [f"## Paid and went ahead, perps, by {name}", "",
                "| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Same queue place |",
                "|---|---:|---:|---:|---:|---:|---:|"]
        res["tables"][t] = {}
        for v in order:
            cs = [c for c in s["tables"][t] if c["group"] == "jumped" and c[t] == v]
            if not cs:
                continue
            r = {"orders": total(cs, "orders"), "traded": total(cs, "traded"), "real": total(cs, "real"),
                 "recall": ratio(cs, "twin", "real"), "exact": ratio(cs, "exact", "real"),
                 "same_place": ratio(cs, "place_same", "placed")}
            res["tables"][t][v] = r
            out.append(f"| {v} | {r['orders']:,.0f} | {r['traded']:,.0f} | {r['real']:,.0f} | {pct(r['recall'])} | "
                       f"{pct(r['exact'])} | {pct(r['same_place'])} |")
        out.append("")

    out += ["## Share of all maker fill notional, perps", "", "| Orders | Share |", "|---|---:|"]
    ws = [w["coverage"] for w in s["windows"] if is_perp(w["coin"])]
    every = sum(w["all_usd"] for w in ws)
    for k in sorted({k for w in ws for k in w["groups"]}):
        v = sum(w["groups"].get(k, {"usd": 0})["usd"] for w in ws) / every if every else None
        res["coverage"][k] = v
        out.append(f"| {k.replace('_', ' ')} | {pct(v)} |")
    print("\n".join(out))
    if out_json:
        with open(out_json, "w") as f:
            json.dump(res, f, indent=1, sort_keys=True, allow_nan=False)
            f.write("\n")


SAME = ("orders", "traded", "real", "twin", "exact", "over", "false_fills", "false_usd")


def bracket(src, published=None):
    with gzip.open(src, "rt") as f:
        s = json.load(f)
    if not all(w.get("first_in_block") for w in s["windows"]):
        sys.exit("not a --first-in-block run")
    draw = draw_for(s)
    perps = [c for c in s["buckets"] if is_perp(c["coin"])]
    if published:
        with gzip.open(published, "rt") as f:
            pub = [c for c in json.load(f)["buckets"] if is_perp(c["coin"])]
        for g in GROUPS:
            for k in SAME:
                a, b = (total([c for c in cs if c["group"] == g], k) for cs in (perps, pub))
                if abs(a - b) > 0.5:
                    sys.exit(f"default pass differs from the published sums: {g} {k} {a} != {b}")
    # Recall as in scripts/fidelity_node_trace.py bracket: the fill up to the
    # real order's own, so fills beyond it and on orders that never traded
    # count as errors in their own columns, not as recall.
    for c in perps:
        c["last_in"] = c["twin"] - c["over"] - c["false_usd"]
        c["first_in"] = c["first"] - c["first_over"] - c["first_false_usd"]
        c["gain"] = c["first_in"] - c["last_in"]
    out = ["| | Orders | Real fills (USD) | Last in block (default) | Exact place | First in block | First minus default | "
           "First: filled beyond the real order | First: fills on orders that never traded |",
           "|---|---:|---:|---|---|---|---|---:|---:|"]

    def line(name, cs):
        real, idle = total(cs, "real"), total(cs, "orders") - total(cs, "traded")
        out.append(
            f"| {name} | {total(cs, 'orders'):,.0f} | {real:,.0f} | {ci(cs, 'last_in', 'real', draw)} | "
            f"{ci(cs, 'exact', 'real', draw)} | {ci(cs, 'first_in', 'real', draw)} | {ci(cs, 'gain', 'real', draw)} | "
            f"{pct(ratio(cs, 'first_over', 'real'))} | "
            f"{total(cs, 'first_false_fills'):,.0f} of {idle:,.0f}, {total(cs, 'first_false_usd'):,.0f} USD "
            f"({pct(total(cs, 'first_false_usd') / real) if real else '-'} of real) |")

    for g, name in GROUPS.items():
        line(name, [c for c in perps if c["group"] == g])
    line("**All held-out orders**", perps)
    line("All but those that went ahead (the orders of fidelity-node.md)", [c for c in perps if c["group"] != "jumped"])
    for coin in sorted({c["coin"] for c in perps}):
        line(coin, [c for c in perps if c["coin"] == coin])
    print("\n".join(out))


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["bracket"] and len(a) in (2, 3):
        bracket(*a[1:])
        sys.exit()
    if a[:1] == ["sums"] and len(a) == 3:
        sums(a[1], a[2])
    elif a[:1] == ["report"] and len(a) in (2, 4):
        report(a[1], a[3] if len(a) == 4 and a[2] == "--out" else None)
    else:
        sys.exit(__doc__)
