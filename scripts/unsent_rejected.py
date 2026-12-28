#!/usr/bin/env python3
"""The rejected-order test of docs/unsent-order-plan.md, section 4, on the
sample hours of the July 2026 held-out test.

    scripts/unsent_rejected.py run <work dir> <rejected_hour binary> <july_sums.json.gz> [--only LABEL,...] [--jobs N]
    scripts/unsent_rejected.py sums <work dir> <sums.json.gz>
    scripts/unsent_rejected.py report <sums.json.gz> [--out results.json] > results.md

Data: Zhai (2026), "Hyperliquid Perpetual Futures Level-4 Limit Order Book
Dataset", doi:10.5281/zenodo.24563234, CC BY 4.0. Changes made: one hour is
cut out by HTTP range and split by coin, trader addresses are dropped, and
results are reduced to sums by coin-hour and rejection reason.

`run` takes the coin-hours of the July held-out test's sums (the ones that
verified there), one hour at a time, and deletes each hour's extracts when
it is done. The extracts hold the dataset's wallet numbers, which the match
needs; no output does. `report` needs numpy.
"""

import argparse
import concurrent.futures as cf
import gzip
import io
import json
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fidelity_july as fj  # noqa: E402

REASONS = ["perpMarginRejected", "perpMaxPositionRejected", "tooManyOpenOrdersRejected"]
# Seen while the test was written; left out of the run.
DEVELOPMENT = {"NEAR_20260722_02"}
MIN_MATCHED = 1000
MAX_SIZE_GAP = 0.10


def _statuses(coin, folder, hour):
    """The hour's accepted statuses, cut for the reader and whole, and its rejected orders."""
    t = datetime.strptime(hour, "%Y%m%d_%H").replace(tzinfo=timezone.utc)
    day, hh = hour.split("_")
    c = coin.lower()
    raw = fj.fetch(f"{c}_orders_202607.tar", f"{day}/{c}_{hh}.data.xz", hour)
    fj.cut_statuses(raw, folder)
    with gzip.open(folder / "statuses70.bin.gz", "wb", 1) as f:
        f.write(raw)
    (tar, name), = fj._july2026.members(coin, t, rejected=True).values()
    raw = fj.fetch(tar, name.removeprefix("./"), hour)
    if len(raw) % 70:
        raise ValueError(f"rejected orders: {len(raw)} bytes is not a whole number of records")
    with gzip.open(folder / "rejected70.bin.gz", "wb", 1) as f:
        f.write(raw)


def prepare(hour, coins, work):
    day, hh = hour.split("_")
    folders = {c: work / "tmp" / hour / c for c in coins}
    for p in folders.values():
        p.mkdir(parents=True, exist_ok=True)
    h = int(hh)
    with cf.ProcessPoolExecutor(3) as ex:
        jobs = [ex.submit(fj._diffs, f"{day}/ex{h}.jsonl.xz", folders, hour),
                ex.submit(fj._trades, f"{day}/{h}.jsonl.xz", folders, hour)]
        jobs += [ex.submit(_statuses, c, folders[c], hour) for c in coins]
        for j in jobs:
            j.result()
    return folders


def one(binary, folder, coin, label, dest):
    r = subprocess.run([binary, str(folder), coin, label], capture_output=True)
    if r.returncode:
        return r.stderr.decode(errors="replace").strip()[-600:] or f"exit {r.returncode}"
    json.loads(r.stdout)
    dest.write_bytes(r.stdout)
    return None


def run(a):
    work = Path(a.work).resolve()
    (work / "out").mkdir(parents=True, exist_ok=True)
    with gzip.open(a.july, "rt") as f:
        labels = sorted(w["label"] for w in json.load(f)["windows"] if w["label"] not in DEVELOPMENT)
    if a.only:
        labels = [x for x in labels if x in a.only.split(",")]
    hours = {}
    for x in labels:
        coin, hour = x.split("_", 1)
        hours.setdefault(hour, []).append(coin)
    failed_file = work / "failed.json"
    failed = json.loads(failed_file.read_text()) if failed_file.exists() else {}
    for hour, coins in sorted(hours.items()):
        dest = {c: work / "out" / f"{c}_{hour}.json" for c in coins}
        todo = [c for c in coins if not dest[c].exists() and f"{c}_{hour}" not in failed]
        if not todo:
            continue
        t = time.time()
        folders = prepare(hour, todo, work)
        t1 = time.time()
        with cf.ThreadPoolExecutor(a.jobs) as ex:
            errs = ex.map(lambda c: one(a.binary, folders[c], c, f"{c}_{hour}", dest[c]), todo)
            for c, e in zip(todo, errs):
                if e:
                    failed[f"{c}_{hour}"] = e
                    failed_file.write_text(json.dumps(failed, indent=1, sort_keys=True))
        shutil.rmtree(work / "tmp" / hour)
        bad = [c for c in todo if f"{c}_{hour}" in failed]
        print(f"{hour}: {len(todo) - len(bad)} of {len(todo)} ok, data {t1 - t:.0f} s, "
              f"test {time.time() - t1:.0f} s" + (f", FAILED {bad}" if bad else ""), flush=True)


def sums(work, dest):
    work = Path(work)
    windows = [json.loads(p.read_text()) for p in sorted((work / "out").glob("*.json"))]
    failed_file = work / "failed.json"
    out = {"windows": windows, "failed": json.loads(failed_file.read_text()) if failed_file.exists() else {}}
    with gzip.GzipFile(dest, "wb", mtime=0) as raw, io.TextIOWrapper(raw) as f:
        json.dump(out, f, indent=None, sort_keys=True, separators=(",", ":"))
        f.write("\n")
    print(f"{len(windows)} coin-hours -> {dest}")


def report(src, dest):
    import numpy as np
    from m9_pooled import wild_t

    with gzip.open(src, "rt") as f:
        s = json.load(f)
    ws = s["windows"]
    days = sorted({w["label"].split("_")[1] for w in ws})

    def rows(which, coins, reasons):
        """One dict of sums per day."""
        out = {d: {} for d in days}
        for w in ws:
            if w["coin"] not in coins:
                continue
            day = out[w["label"].split("_")[1]]
            for r in w[which]:
                c = dict(zip(w["columns"], r))
                if c["reason"] in reasons:
                    for k, v in c.items():
                        if k != "reason":
                            day[k] = day.get(k, 0.0) + v
        return out

    def block(which, coins, reasons, sim="sim_fill"):
        by_day = rows(which, coins, reasons)
        keys = [sim, "sim_ntl", "acc_fill", "acc_ntl"]
        have = [d for d in days if by_day[d].get("matched")]
        tot = {k: sum(by_day[d].get(k, 0.0) for d in days) for k in ws[0]["columns"][1:]}
        out = {"days": len(have), **tot}
        if not tot.get("matched") or not tot["acc_fill"]:
            return out
        stat = lambda x: (x[..., 0] / x[..., 1]) / (x[..., 2] / x[..., 3])  # noqa: E731
        m = np.array([[by_day[d].get(k, 0.0) for k in keys] for d in have], float)
        out["sim_rate"] = tot[sim] / tot["sim_ntl"]
        out["acc_rate"] = tot["acc_fill"] / tot["acc_ntl"]
        out["ratio"] = out["sim_rate"] / out["acc_rate"]
        out["size_gap"] = tot["sim_ntl"] / tot["acc_ntl"] - 1
        out["thin"] = tot["matched"] < MIN_MATCHED or len(have) < 3
        out["failed_balance"] = abs(out["size_gap"]) > MAX_SIZE_GAP
        if not out["thin"] and np.all(m[:, 2] > 0):
            with np.errstate(all="ignore"):
                t = wild_t(m, stat, np.random.default_rng(fj.SEED), fj.BOOT)
            if t["lo"] is not None:
                out.update({k: t[k] for k in ("lo", "hi", "leave_one_day_out")})
        return out

    every = fj.COINS
    groups = {"All ten coins": every, "BTC+ETH+SOL": fj.PERPS, "Seven other perps": fj.OTHERS}
    groups.update({c: [c] for c in every})
    res = {"days": days, "coin_hours": len(ws), "failed": s["failed"], "groups": {}, "reasons": {},
           "first_in_block": {}, "first_of_each": {}}
    pct = lambda x: f"{100 * x:.2f}%"  # noqa: E731

    def ratio(b):
        if "ratio" not in b:
            return "-"
        tail = f" [{b['lo']:.2f}, {b['hi']:.2f}]" if "lo" in b else (" (thin)" if b["thin"] else "")
        return f"{b['ratio']:.2f}{tail}" + (" FAILED balance" if b["failed_balance"] else "")

    out = ["# Rejected-order test: results", "",
           f"Built by `scripts/unsent_rejected.py report` from `{Path(src).name}`. {len(ws)} coin-hours, "
           f"{len(days)} days. Ratio: simulated fill rate of the rejected orders over the real fill rate of "
           "their paired accepted orders, by notional; 1.0 is no bias. Intervals: 95%, wild cluster "
           "bootstrap-t with days as clusters.", "",
           "## By group, all three reasons", "",
           "| | Rejected | Paired | Days | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | First rejected order of each kind | Size, rejected / paired |",
           "|---|---:|---:|---:|---:|---:|---|---|---|---:|"]

    def line(name, coins, reasons, into):
        b = block("all", coins, reasons)
        f = block("all", coins, reasons, "sim_fill_first")
        u = block("first_of_each", coins, reasons)
        into[name] = b
        res["first_in_block"][name] = f
        res["first_of_each"][name] = u
        if "ratio" not in b:
            out.append(f"| {name} | {b.get('rejected', 0):,.0f} | {b.get('matched', 0):,.0f} | {b['days']} | - | - | - | - | - | - |")
            return
        out.append(f"| {name} | {b['rejected']:,.0f} | {b['matched']:,.0f} | {b['days']} | {pct(b['sim_rate'])} | "
                   f"{pct(b['acc_rate'])} | {ratio(b)} | {ratio(f)} | {ratio(u)} ({u['matched']:,.0f}) | "
                   f"{1 + b['size_gap']:.3f} |")

    for name, coins in groups.items():
        line(name, coins, REASONS, res["groups"])
    out += ["", "## By rejection reason, all ten coins", "",
            "| | Rejected | Paired | Days | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | First rejected order of each kind | Size, rejected / paired |",
            "|---|---:|---:|---:|---:|---:|---|---|---|---:|"]
    for r in REASONS:
        line(r, every, [r], res["reasons"])

    timings = {"pair_added_before": "Pair added before the rejection",
               "pair_added_in_the_block": "Pair added in the same block",
               "pair_added_after": "Pair added after the rejection"}
    if all(k in ws[0] for k in timings):
        res["by_pair_timing"] = {}
        out += ["", "## Check made after the first result: by when the pair was added", "",
                "A wallet can be rejected for margin because an order of its own just filled. A pair added "
                "after the rejection cannot have caused it.", "",
                "| | Paired | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | Held-out recall of the pairs | Size, rejected / paired |",
                "|---|---:|---:|---:|---|---|---:|---:|"]
        for label, coins, reasons in (("all ten coins", every, REASONS), ("BTC+ETH+SOL", fj.PERPS, REASONS),
                                      ("seven other perps", fj.OTHERS, REASONS),
                                      ("too many open orders, all ten coins", every, REASONS[2:])):
            for key, name in timings.items():
                b = block(key, coins, reasons)
                f = block(key, coins, reasons, "sim_fill_first")
                res["by_pair_timing"][f"{name}, {label}"] = b
                if "ratio" not in b:
                    continue
                held = pct(b["held_twin"] / b["held_real"]) if b.get("held_real") else "-"
                out.append(f"| {name}, {label} | {b['matched']:,.0f} | {pct(b['sim_rate'])} | {pct(b['acc_rate'])} | "
                           f"{ratio(b)} | {ratio(f)} | {held} | {1 + b['size_gap']:.3f} |")

    a = res["groups"]["All ten coins"]
    if a.get("matched"):
        n = a["matched"]
        out += ["", "## What happened to the rejected orders, and the balance of the two arms", "",
                f"- Rejected post-only orders read: {a['rejected']:,.0f}. Price not on the coin's grid: {a['bad_price']:,.0f}. "
                f"After the hour's last block: {a['after_last_block']:,.0f}. No accepted order to pair with: "
                f"{a['unmatched']:,.0f}. Paired: {n:,.0f}.",
                f"- Simulated orders that would have crossed when placed: {a['crossed']:,.0f} "
                f"({pct(a['crossed'] / n)}); first in block: {a['crossed_first']:,.0f}.",
                f"- Orders with any fill: simulated {a['sim_filled_orders']:,.0f} ({pct(a['sim_filled_orders'] / n)}), "
                f"paired {a['acc_filled_orders']:,.0f} ({pct(a['acc_filled_orders'] / n)}).",
                f"- Mean order size: rejected {a['sim_ntl'] / n:,.0f} USD, paired {a['acc_ntl'] / n:,.0f} USD.",
                f"- Mean spread when placed: rejected {a['spread_rejected'] / n:.3f} bp, paired {a['spread_accepted'] / n:.3f} bp. "
                "Distance from the best price is equal by the pairing.",
                f"- Paired orders still resting when the hour ended: {a['acc_live_at_end']:,.0f}. Mean time on the "
                f"book of the others: {a['life_s'] / max(n - a['acc_live_at_end'], 1):.1f} s.",
                f"- Held-out recall of the paired orders the held-out test admits ({a['held']:,.0f} of {n:,.0f}): "
                + (f"{pct(a['held_twin'] / a['held_real'])}, at the exact place {pct(a['held_exact'] / a['held_real'])}."
                   if a["held_real"] else "none traded.")]

    tot = lambda key, i: sum(w[key][i] for w in ws)  # noqa: E731
    maker = sum(w["maker_fill_usd"] for w in ws)
    res["ioc"] = {"maker_fill_usd": maker,
                  "rejected": [tot("ioc_rejected", i) for i in range(3)],
                  "in_statuses": [tot("ioc_canceled_in_statuses", i) for i in range(3)]}
    r, q = res["ioc"]["rejected"], res["ioc"]["in_statuses"]
    out += ["", "## IOC orders cut off at their limit, all ten coins", "",
            f"- Maker fill notional of these coin-hours: {maker:,.0f} USD.",
            f"- IOC orders in the rejected files (`iocCancelRejected`): {r[0]:,.0f}, with {r[1]:,.0f} USD left "
            f"unfilled at their limit price ({pct(r[1] / maker)} of maker fills) of {r[2]:,.0f} USD sent.",
            f"- IOC orders with that status in the accepted files: {q[0]:,.0f}, {q[1]:,.0f} USD left "
            f"({pct(q[1] / maker)}) of {q[2]:,.0f} USD sent."]
    if s["failed"]:
        out += ["", "## Coin-hours that failed here", ""] + [f"- {k}: {v}" for k, v in sorted(s["failed"].items())]
    print("\n".join(out))
    if dest:
        with open(dest, "w") as f:
            json.dump(res, f, indent=1, sort_keys=True, allow_nan=False)
            f.write("\n")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("work")
    r.add_argument("binary")
    r.add_argument("july")
    r.add_argument("--only")
    r.add_argument("--jobs", type=int, default=1)
    q = sub.add_parser("sums")
    q.add_argument("work")
    q.add_argument("dest")
    t = sub.add_parser("report")
    t.add_argument("src")
    t.add_argument("--out")
    a = p.parse_args()
    if a.cmd == "run":
        run(a)
    elif a.cmd == "sums":
        sums(a.work, a.dest)
    else:
        report(a.src, a.out)


if __name__ == "__main__":
    main()
