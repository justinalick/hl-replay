#!/usr/bin/env python3
"""Held-out fill test on the public July 2026 data (docs/fidelity-july-plan.md).

    scripts/fidelity_july.py hours <census.json>
    scripts/fidelity_july.py run <work dir> <holdout_node binary> [--hours YYYYMMDD_HH,...] [--coins A,B]
    scripts/fidelity_july.py report <sums.json.gz> <runs.json> [--out results.json] > results.md

Data: Zhai (2026), "Hyperliquid Perpetual Futures Level-4 Limit Order Book
Dataset", doi:10.5281/zenodo.24563234, CC BY 4.0. Changes made:
one hour is cut out by HTTP range, split by coin, trader addresses and other
fields that identify a trader are dropped, rejected orders are not read, and
each 70-byte status is cut to its first 54 bytes (the December 2025 layout).

Each file's place in the tars comes from the index of
`hyperghost.data.fetch_july_2026`. `run` takes the sample hours one at a time and deletes each hour's extracts
when it is done. Finished coin-hours are kept in <work dir>/out and skipped
on a rerun. A coin-hour that fails is written to <work dir>/failed.json with
its error and is not replaced. `scripts/fidelity_node.py sums` then reduces
<work dir>/out to sums, which `report` reads. Days are the clusters of every
interval (wild cluster bootstrap-t, the method of scripts/m9_pooled.py).
"""

import argparse
import concurrent.futures as cf
import gzip
import hashlib
import importlib.util
import json
import lzma
import os
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "_july2026", Path(__file__).resolve().parent.parent / "python/hyperghost/_july2026.py")
_july2026 = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_july2026)

BASE = "https://zenodo.org/api/records/24563234/files/"
PERPS = ["BTC", "ETH", "SOL"]
OTHERS = ["HYPE", "ZEC", "LIT", "WLD", "XRP", "NEAR", "PUMP"]
COINS = PERPS + OTHERS
DAYS = [f"202607{d}" for d in range(22, 32)]
PER_DAY = 4
# Used while the reader for this data was written.
DEVELOPMENT = {"20260722_13", "20260725_07", "20260725_14", "20260730_04"}
# The first or last hour beside a gap in the recording.
PARTIAL = {"20260728_06", "20260729_04", "20260731_06"}
TRADE_KEYS = ("coin", "side", "time", "px", "sz")
MIN_TRADED = 1000
MAX_WIDTH = 20
SEED = 20260722
BOOT = 9999


def draw_hours(census):
    """Four hours a day: the lowest SHA-256 among whole hours not seen before."""
    bad = {x.split("/")[0] for k in ("missing", "truncated") for x in census[k]}
    out = []
    for day in DAYS:
        ok = [h for h in range(24)
              if f"{day}_{h:02d}" not in bad | DEVELOPMENT | PARTIAL]
        ok.sort(key=lambda h: hashlib.sha256(
            f"hl-replay-july-hours:{day}:{h:02d}".encode()).hexdigest())
        out += [f"{day}_{h:02d}" for h in sorted(ok[:PER_DAY])]
    return out


def get(name, start=None, end=None, tries=6):
    """Bytes [start, end] of a file of the record."""
    cmd = ["curl", "-sfL", "--max-time", "600", BASE + name + "/content"]
    if start is not None:
        cmd += ["-r", f"{start}-{end}"]
    for i in range(tries):  # Zenodo allows about 130 requests a minute
        r = subprocess.run(cmd, capture_output=True)
        if r.returncode == 0 and (start is None or len(r.stdout) == end - start + 1):
            return r.stdout
        time.sleep(5 * 2 ** i)
    raise OSError(f"{name}: download failed (curl exit {r.returncode}, {len(r.stdout)} bytes)")


def fetch(tar, name, hour):
    """One hourly file of an uncompressed tar, unpacked, after a look at its tar header."""
    at, size = _july2026.locate(tar, datetime.strptime(hour, "%Y%m%d_%H").replace(tzinfo=timezone.utc))
    raw = get(tar, at, at + 512 + size - 1)
    head = raw[:512]
    if head[:100].rstrip(b"\0").decode().removeprefix("./") != name or int(head[124:136].rstrip(b"\0 "), 8) != size:
        raise ValueError(f"{tar}: the index is wrong for {name}")
    return lzma.decompress(raw[512:])


def ns(t):
    """`2026-07-25T07:35:46.058079798` as nanoseconds since the start of its month."""
    date, clock = t.split("T")
    clock, _, frac = clock.partition(".")
    h, m, s = map(int, clock.split(":"))
    return ((int(date[8:10]) * 24 + h) * 3600 + m * 60 + s) * 10**9 + int(frac.ljust(9, "0") or 0)


def longest_stall(blocks):
    """Longest time jump between blocks, in seconds, if the chain stood still in it.

    `blocks` are the (number, time) of the hour's blocks with a book change in
    any of the ten coins. At its usual pace the chain makes over 100 blocks in
    10 s, so a jump of 10 s or more with at most 20 block numbers in it is a
    stall of the chain. With more, blocks are missing from the recording.
    """
    worst = 0
    for (a, t), (b, u) in zip(blocks, blocks[1:]):
        if b <= a or u < t:
            raise ValueError(f"block {b} follows block {a}")
        if u - t >= 10 * 10**9:
            if b - a > 20:
                raise ValueError(f"blocks missing: {a} to {b}, {(u - t) / 1e9:.0f} s")
            worst = max(worst, u - t)
    return worst / 1e9


def split_diffs(raw, folders):
    """One file per coin, in the key order the reader's fast path expects.

    Returns the hour's longest chain stall (`longest_stall`).
    """
    blocks = []
    out = {c: gzip.open(p / "book_diffs.jsonl.gz", "wb", 1) for c, p in folders.items()}
    for line in raw.splitlines():
        d = json.loads(line)
        if not blocks or blocks[-1][0] != d["block_number"]:
            blocks.append((d["block_number"], ns(d["block_time"])))
        f = out.get(d["coin"])
        if f:
            rec = {k: d[k] for k in ("oid", "coin", "side", "px", "raw_book_diff")}
            f.write(json.dumps(rec, separators=(",", ":")).encode() + b"\n")
    for f in out.values():
        f.close()
    return longest_stall(blocks)


def split_trades(raw, folders):
    out = {c: gzip.open(p / "trades.jsonl.gz", "wb", 1) for c, p in folders.items()}
    for line in raw.splitlines():
        d = json.loads(line)
        f = out.get(d["coin"])
        if f:
            rec = {k: d[k] for k in TRADE_KEYS}
            rec["side_info"] = [{k: s[k] for k in ("oid", "twap_id", "dir") if k in s} for s in d["side_info"]]
            f.write(json.dumps(rec, separators=(",", ":")).encode() + b"\n")
    for f in out.values():
        f.close()


def cut_statuses(raw, folder):
    if len(raw) % 70:
        raise ValueError(f"order statuses: {len(raw)} bytes is not a whole number of records")
    kept = b"".join(raw[i:i + 54] for i in range(0, len(raw), 70))
    with gzip.open(folder / "order_statuses.bin.gz", "wb", 1) as f:
        f.write(kept)


def prepare(hour, coins, work):
    """Download and split one hour. Returns the folder of each coin and the longest stall."""
    day, hh = hour.split("_")
    folders = {c: work / "tmp" / hour / c for c in coins}
    for p in folders.values():
        p.mkdir(parents=True, exist_ok=True)
    h = int(hh)
    with cf.ProcessPoolExecutor(3) as ex:
        jobs = [ex.submit(_diffs, f"{day}/ex{h}.jsonl.xz", folders, hour),
                ex.submit(_trades, f"{day}/{h}.jsonl.xz", folders, hour)]
        jobs += [ex.submit(_statuses, f"{c.lower()}_orders_202607.tar",
                           f"{day}/{c.lower()}_{hh}.data.xz", folders[c], hour) for c in coins]
        for j in jobs:
            j.result()
    return folders, jobs[0].result()


def _diffs(name, folders, hour):
    return split_diffs(fetch("book_diffs_202607.tar", name, hour), folders)


def _trades(name, folders, hour):
    split_trades(fetch("trades_202607.tar", name, hour), folders)


def _statuses(tar, name, folder, hour):
    cut_statuses(fetch(tar, name, hour), folder)


def holdout(binary, folder, coin, label, dest, extra=()):
    """Run one coin-hour. Returns its error, or None.

    `longest_stall` has already looked for holes in the block numbers of all
    ten coins together, so a quiet coin's own silence is not one.
    """
    part = dest.with_suffix(".part")
    with open(part, "wb") as f:
        r = subprocess.run([binary, "--hour", str(folder), coin, label, "10000000",
                            "--time-gap-s", "3600", *extra],
                           stdout=f, stderr=subprocess.PIPE)
    if r.returncode:
        part.unlink()
        return r.stderr.decode(errors="replace").strip()[-600:] or f"exit {r.returncode}"
    with open(part, "rb") as f, gzip.open(dest, "wb", 6) as g:
        shutil.copyfileobj(f, g)
    part.unlink()
    return None


def run(a):
    work = Path(a.work).resolve()
    (work / "out").mkdir(parents=True, exist_ok=True)
    census = work / "census.json"
    if not census.exists():
        census.write_bytes(get("census.json"))
    hours = a.hours.split(",") if a.hours else draw_hours(json.loads(census.read_text()))
    coins = a.coins.split(",") if a.coins else COINS
    failed_file = work / "failed.json"
    failed = json.loads(failed_file.read_text()) if failed_file.exists() else {}
    for hour in hours:
        dest = {c: work / "out" / f"{c}_{hour}.json.gz" for c in coins}
        todo = [c for c in coins if not dest[c].exists() and f"{c}_{hour}" not in failed]
        if not todo:
            continue
        t = time.time()
        try:
            folders, stall = prepare(hour, todo, work)
        except ValueError as e:  # the hour's own data, not the network
            failed.update({f"{c}_{hour}": f"hour: {e}" for c in todo})
            failed_file.write_text(json.dumps(failed, indent=1, sort_keys=True))
            print(f"{hour}: FAILED {e}", flush=True)
            continue
        t1 = time.time()
        with cf.ThreadPoolExecutor(a.jobs) as ex:
            errs = ex.map(lambda c: holdout(a.binary, folders[c], c, f"{c}_{hour}", dest[c],
                                                ["--takers-first"] if a.takers_first else []), todo)
            for c, e in zip(todo, errs):
                if e:
                    failed[f"{c}_{hour}"] = e
                    failed_file.write_text(json.dumps(failed, indent=1, sort_keys=True))
        shutil.rmtree(work / "tmp" / hour)
        bad = [c for c in todo if f"{c}_{hour}" in failed]
        print(f"{hour}: {len(todo) - len(bad)} of {len(todo)} ok, data {t1 - t:.0f} s, "
              f"test {time.time() - t1:.0f} s" + (f", chain stall {stall:.0f} s" if stall else "") + (f", FAILED {bad}" if bad else ""), flush=True)


def report(src, runs, dest):
    import numpy as np
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from fidelity_node import load_cells
    from m9_pooled import wild_t

    with gzip.open(src, "rt") as f:
        s = json.load(f)
    cells = load_cells(s)
    for c in cells:
        c["day"] = c["cluster"][0].split("_")[1]
    for w in s["windows"]:
        w["day"] = w["label"].split("_")[1]
    days = sorted({c["day"] for c in cells})

    def ratio(rows, num, den, by_day=True):
        """Ratio of sums, 95% interval with days as clusters, and each day's value."""
        n = np.array([sum(r[num] for r in rows if r["day"] == d) for d in days], float)
        m = np.array([sum(r[den] for r in rows if r["day"] == d) for d in days], float)
        n, m = n[m > 0], m[m > 0]
        have = [d for d in days if any(r[den] for r in rows if r["day"] == d)]
        if not len(m):
            return None
        est, g = n.sum() / m.sum(), len(m)
        out = {"value": float(est), "days": g}
        if g > 2:
            t = wild_t(np.column_stack([n, m]), lambda x: x[..., 0] / x[..., 1],
                       np.random.default_rng(SEED), BOOT)
            if t["lo"] is not None:
                out.update({k: t[k] for k in ("lo", "hi", "leave_one_day_out")})
        if by_day:
            out["by_day"] = {d: float(a / b) for d, a, b in zip(have, n, m)}
        return out

    def block(rows):
        tot = {k: sum(r[k] for r in rows) for k in
               ("orders", "traded", "untraded", "false_fills", "real", "twin_traded")}
        return {**tot, "recall": ratio(rows, "twin", "real"),
                "exact": ratio(rows, "exact", "real", False),
                "pess": ratio(rows, "pess", "real", False),
                "order_recall": ratio(rows, "twin_traded", "traded", False)}

    perp = [c for c in cells if c["coin"] in PERPS]
    other = [c for c in cells if c["coin"] in OTHERS]
    groups = {"BTC+ETH+SOL": perp}
    groups.update({c: [x for x in cells if x["coin"] == c] for c in PERPS})
    groups["Seven other perps"] = other
    groups.update({c: [x for x in cells if x["coin"] == c] for c in OTHERS})
    groups["BTC+ETH+SOL post-only"] = [c for c in perp if c["tif"] == "alo"]
    groups["BTC+ETH+SOL GTC"] = [c for c in perp if c["tif"] == "gtc"]
    rerun = set(runs["rerun_after_a_fix"])
    groups["BTC+ETH+SOL, only coin-hours that passed at first"] = [
        c for c in perp if c["cluster"][0] not in rerun]
    groups = {k: v for k, v in groups.items() if v}
    res = {"days": days, "windows": len(s["windows"]), "groups": {k: block(v) for k, v in groups.items()}}

    def show(r):
        if r is None:
            return "n/a"
        ci = f" [{100 * r['lo']:.1f}, {100 * r['hi']:.1f}]" if "lo" in r else ""
        return f"{100 * r['value']:.1f}%{ci}"

    out = ["# Held-out fill test on public July 2026 data: results", "",
           f"Built by `scripts/fidelity_july.py report` from {len(s['windows'])} coin-hours on "
           f"{len(days)} days. Intervals: 95%, wild cluster bootstrap-t with days as clusters. "
           "USD at each order's limit price.", "",
           "| Orders | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall "
           "| False fills | Traded orders | Real fill (USD) |", "|---|---|---|---|---|---|---:|---:|"]
    for k, r in res["groups"].items():
        x = r["recall"]
        thin = bool(r["traded"] < MIN_TRADED or 100 * (x.get("hi", 1) - x.get("lo", 0)) > MAX_WIDTH)
        r["too_thin"] = thin
        out.append(f"| {k}{' (too thin)' if thin else ''} | {show(r['recall'])} | {show(r['exact'])} | {show(r['pess'])} | "
                   f"{show(r['order_recall'])} | {r['false_fills']:,} of {r['untraded']:,} | "
                   f"{r['traded']:,} | {r['real']:,.0f} |")
    out += ["", f"Too thin to rely on: under {MIN_TRADED:,} traded orders, or an interval of fill recall "
            f"wider than {MAX_WIDTH} points (the plan's rule).",
            "", "## Fill recall, day by day", "",
            "| Orders | " + " | ".join(d[4:6] + "-" + d[6:] for d in days) + " |",
            "|---|" + "---:|" * len(days)]
    for k, r in res["groups"].items():
        v = r["recall"]["by_day"]
        out.append(f"| {k} | " + " | ".join(f"{100 * v[d]:.1f}%" if d in v else "n/a" for d in days) + " |")
    out += ["", "## Share of all maker fill notional", "",
            "| Coins | Held-out eligible | Paid a priority fee | Added and removed in one block |",
            "|---|---|---|---|"]
    res["maker_share"] = {}
    for k, names in (("BTC+ETH+SOL", PERPS), ("Seven other perps", OTHERS)):
        ws = [w for w in s["windows"] if w["coin"] in names]
        if ws:
            m = {x: ratio(ws, f"{x}_traded_usd", "maker_traded_usd", False)
                 for x in ("eligible", "paid_priority", "one_block")}
            res["maker_share"][k] = m
            out.append(f"| {k} | " + " | ".join(show(v) for v in m.values()) + " |")
    out += ["", "## Coin-hours", "",
            f"{len(s['windows'])} verified, {len(rerun)} of them on a second run after a fix of the "
            f"script or the reader, {len(runs['failed'])} failed:", ""]
    out += [f"- {k}: {v}" for k, v in runs["failed"].items()]
    print("\n".join(out))
    if dest:
        with open(dest, "w") as f:
            json.dump(res, f, indent=1, sort_keys=True, allow_nan=False)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("hours")
    q.add_argument("census")
    q = sub.add_parser("run")
    q.add_argument("work")
    q.add_argument("binary")
    q.add_argument("--hours")
    q.add_argument("--coins")
    q.add_argument("--takers-first", action="store_true",
                   help="run GTC twins after the takers of every block (not the planned test)")
    q.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) - 1))
    q = sub.add_parser("report")
    q.add_argument("sums")
    q.add_argument("runs", help="which coin-hours were rerun or failed")
    q.add_argument("--out")
    a = p.parse_args()
    if a.cmd == "hours":
        print("\n".join(draw_hours(json.loads(Path(a.census).read_text()))))
    elif a.cmd == "run":
        run(a)
    else:
        report(a.sums, json.loads(Path(a.runs).read_text()), a.out)


if __name__ == "__main__":
    main()
