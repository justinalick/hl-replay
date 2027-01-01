#!/usr/bin/env python3
"""Pooled M9 analysis from per-hour sums (docs/m9-analysis-plan.md, sections 4 to 7).

Input: a directory of `<coin>_<YYYYMMDD>_<HH>.json` files, one per coin-hour,
written by `examples/study_sums`. Every number is a ratio of sums over fills,
so it is computed from the per-minute sums alone.

Inference uses the method the coverage check chose (docs/m9-coverage.json):
a wild cluster bootstrap-t with Webb's six-point weights and the null imposed,
on the delete-one-day pseudo-values of each statistic, with days as clusters.
p-values for the 9 primary tests (3 coins x 1, 10, 60 s) are Holm-adjusted.

    python3 scripts/m9_pooled.py <sums dir> --out docs/m9-results.json > docs/m9-results.md
"""

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np

COINS = ("BTC", "ETH", "SOL")
HORIZONS = {0: "block end", 1: "1 s", 2: "10 s", 3: "60 s"}
PRIMARY_H = (1, 2, 3)
ARMS = ("joint_ioc", "joint", "baseline")
WEBB = np.array([-np.sqrt(1.5), -1.0, -np.sqrt(0.5), np.sqrt(0.5), 1.0, np.sqrt(1.5)])
NAME = re.compile(r"^(BTC|ETH|SOL)_(\d{8})_(\d{2})\.json$")

# One minute's sums as a flat vector: for each arm, size, then for each side
# and horizon (notional, pnl).
NH = 4


def idx(arm, side=None, h=None, field=None):
    a = ARMS.index(arm) * (1 + 2 * NH * 2)
    if side is None:
        return a
    return a + 1 + (side * NH + h) * 2 + (0 if field == "notional" else 1)


# Outside audit A2 (0.4.0): the joint IOC arm's fills by source, as
# (size, notional) per source in study::Source order. Sums written before
# 0.4.0 lack them; those columns are NaN and every source statistic is
# skipped.
SOURCES = ("print", "residual", "ioc")
SRC0 = len(ARMS) * (1 + 2 * NH * 2)
WIDTH = SRC0 + 2 * len(SOURCES)


def src_idx(source, field):
    return SRC0 + 2 * SOURCES.index(source) + (0 if field == "size" else 1)


def check_hour(data, name, *, latency=False):
    """Validate the study_sums identity before pooling by filename."""
    if data.get("label") != name:
        sys.exit(f"{name}: sums label does not match the requested hour")
    if latency:  # latency_sums has no coin or horizon fields
        return
    if data.get("coin") != name.split("_")[0]:
        sys.exit(f"{name}: sums coin does not match the requested market")
    if data.get("horizons_ns") != [0, 10**9, 10**10, 60 * 10**9]:
        sys.exit(f"{name}: unexpected markout horizons")


def vec(minute):
    v = np.zeros(WIDTH)
    by_source = minute["joint_ioc"].get("by_source")
    for i, source in enumerate(SOURCES):
        v[src_idx(source, "size")] = by_source[i]["size"] if by_source else np.nan
        v[src_idx(source, "notional")] = by_source[i]["notional"] if by_source else np.nan
    for arm in ARMS:
        v[idx(arm)] = minute[arm]["size"]
        for side in (0, 1):
            for h in range(NH):
                m = minute[arm]["by_side"][side][h]
                v[idx(arm, side, h, "notional")] = m["notional"]
                v[idx(arm, side, h, "pnl")] = m["pnl"]
    return v


def sb(t, arm, h):
    """Side-balanced bps of an arm from summed vectors (any leading shape)."""
    out = 0
    for side in (0, 1):
        n = t[..., idx(arm, side, h, "notional")]
        p = t[..., idx(arm, side, h, "pnl")]
        out = out + 0.5 * p / n * 1e4
    return out


def gap(arm, h):
    return lambda t: sb(t, arm, h) - sb(t, "baseline", h)


def notional(t, arm):
    """Dollar notional of an arm's fills (both sides, at the block end)."""
    return t[..., idx(arm, 0, 0, "notional")] + t[..., idx(arm, 1, 0, "notional")]


def share(arm, pooled=False):
    """Size the arm adds over the fills that happened. Across coins sizes
    are in different units, so the pooled share weighs fills by notional
    (plan, section 4)."""
    if pooled:
        return lambda t: notional(t, arm) / notional(t, "baseline")
    return lambda t: t[..., idx(arm)] / t[..., idx("baseline")]


def source_share(sources, pooled=False):
    """Joint IOC arm fills from `sources` over the fills that happened:
    ("print",) is displaced volume, ("residual", "ioc") is added volume.
    Pooled across coins it weighs by notional, as share() does."""
    field = "notional" if pooled else "size"
    def stat(t):
        num = sum(t[..., src_idx(s, field)] for s in sources)
        den = notional(t, "baseline") if pooled else t[..., idx("baseline")]
        return num / den
    return stat


def wild_t(days, stat, rng, b):
    """Estimate, 95% interval, p-value for 0, se, leave-one-day range."""
    n = len(days)
    total = days.sum(0)
    d = float(stat(total))
    loo = stat(total - days)
    pseudo = n * d - (n - 1) * loo
    # Consume the same weights even for unavailable estimates so later
    # tests keep their seeded draws. The mean of identical floats can round
    # away from them, so std alone cannot establish variation.
    draws = rng.integers(0, 6, size=(b, n))
    reason = "zero or undefined standard error"
    se = pseudo.std(ddof=1) / np.sqrt(n) if n > 1 else np.nan
    valid = (np.isfinite(d) and np.isfinite(se) and se > 0 and
             np.all(np.isfinite(loo)) and np.any(pseudo != pseudo[0]))
    if valid:
        x = WEBB[draws] * (pseudo - pseudo.mean())
        with np.errstate(divide="ignore", invalid="ignore"):
            tstar = np.abs(x.mean(1) / (x.std(1, ddof=1) / np.sqrt(n)))
            q = float(np.percentile(tstar, 95))
        # A studentized draw can be infinite (notably for two days).
        # Keep it in the tail. Never publish a nonfinite critical value.
        valid = np.isfinite(q)
        reason = "undefined bootstrap critical value"
    if not valid:
        # No inference is defined: a zero or undefined standard error would
        # make every bootstrap draw "smaller" and give the smallest p by
        # construction. Report the estimate alone, and why.
        return {
            "value": float(d) if np.isfinite(d) else None, "lo": None, "hi": None, "p": None,
            "se": None, "mde_80": None, "leave_one_day_out": None,
            "status": f"no inference: {reason}",
        }
    t_obs = abs(d / se)
    p = float((1 + np.sum(tstar >= t_obs)) / (b + 1))
    return {
        "value": d, "lo": d - q * se, "hi": d + q * se, "p": p, "se": float(se),
        "mde_80": 2.8 * float(se),
        "leave_one_day_out": [float(np.nanmin(loo)), float(np.nanmax(loo))],
    }


def holm(ps):
    if any(p is None or not np.isfinite(p) for p in ps):
        raise SystemExit("a planned test has no p-value; the Holm family is fixed, so the run stops")
    ps = np.asarray(ps, dtype=float)
    order = np.argsort(ps)
    m = len(ps)
    adj = np.empty(m)
    running = 0.0
    for rank, i in enumerate(order):
        running = max(running, (m - rank) * ps[i])
        adj[i] = min(1.0, running)
    return adj


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("sums", type=Path)
    ap.add_argument("--boot", type=int, default=9999)
    ap.add_argument("--seed", type=int, default=20251201)
    ap.add_argument("--expect-days", type=int, default=10)
    ap.add_argument("--out", type=Path)
    a = ap.parse_args()
    rng = np.random.default_rng(a.seed)
    # A separate stream for the source split, so that adding it leaves every
    # earlier statistic's draws as they were.
    rng_src = np.random.default_rng(a.seed + 1)

    minutes = defaultdict(list)  # (coin, day) -> list of (hour, minute vectors)
    hours_meta = {}
    for f in sorted(a.sums.glob("*.json")):
        m = NAME.match(f.name)
        if not m:
            continue
        coin, day, hour = m.groups()
        d = json.loads(f.read_text())
        check_hour(d, f.stem)
        if d["queue_model"]["mismatches"] or d["study"]["anomalies"]:
            sys.exit(f"{f.name}: mismatches or anomalies; the plan forbids using it")
        vs = np.array([vec(x) for x in d["minutes"]])
        minutes[(coin, day)].append((hour, vs))
        hours_meta[(coin, day, hour)] = {
            "blocks": d["reconciled"]["blocks"],
            "blocks_with_several_batches": d["reconciled"]["blocks_with_several_batches"],
            "queue_orders": d["queue_model"]["orders"],
            "unfilled_iocs": d["study"]["unfilled_iocs"],
            "unfilled_iocs_with_twins": d["study"]["unfilled_iocs_with_twins"],
        }
    days = sorted({day for _, day in minutes})
    missing = [f"{c}_{day}_{h:02d}" for c in COINS for day in days for h in range(24)
               if (c, day, f"{h:02d}") not in hours_meta]

    def day_matrix(coins, drop=None):
        """Day sums, shape (days, WIDTH). drop(hour vectors) -> kept rows."""
        rows = []
        for day in days:
            t = np.zeros(WIDTH)
            for c in coins:
                for _, vs in minutes.get((c, day), []):
                    t += (drop(vs) if drop else vs).sum(0)
            rows.append(t)
        return np.array(rows)

    out = {"days": days, "hours": len(hours_meta), "missing_hours": missing,
           "method": "wild cluster bootstrap-t, Webb weights, null imposed, days as clusters",
           "bootstrap_draws": a.boot, "coins": {}, "pooled": {}}
    groups = {c: (c,) for c in COINS}
    groups["pooled"] = COINS
    for g, coins in groups.items():
        dm = day_matrix(coins)
        pooled = g == "pooled"
        r = {
            "share_ioc": wild_t(dm, share("joint_ioc", pooled), rng, a.boot),
            "share_joint": wild_t(dm, share("joint", pooled), rng, a.boot),
            "notional_usd": {arm: float(notional(dm, arm).sum()) for arm in ARMS},
            "gap_ioc": {HORIZONS[h]: wild_t(dm, gap("joint_ioc", h), rng, a.boot) for h in range(NH)},
            "gap_joint": {HORIZONS[h]: wild_t(dm, gap("joint", h), rng, a.boot) for h in range(NH)},
            "bps": {arm: {HORIZONS[h]: float(sb(dm.sum(0), arm, h)) for h in range(NH)} for arm in ARMS},
            "pnl_usd": {arm: {HORIZONS[h]: float(sum(dm[:, idx(arm, s, h, "pnl")].sum() for s in (0, 1)))
                              for h in range(NH)} for arm in ARMS},
        }
        # Robustness (plan, section 7): drop each hour's top minute by
        # absolute 1 s profit on the fills that happened.
        top = lambda vs: np.delete(vs, np.argmax(np.abs(
            vs[:, idx("baseline", 0, 1, "pnl")] + vs[:, idx("baseline", 1, 1, "pnl")])), axis=0)
        dm_top = day_matrix(coins, top)
        r["gap_ioc_without_top_minute_per_hour"] = {
            HORIZONS[h]: wild_t(dm_top, gap("joint_ioc", h), rng, a.boot) for h in PRIMARY_H}
        allv = np.concatenate([vs for c in coins for day in days for _, vs in minutes.get((c, day), [])])
        p1 = np.abs(allv[:, idx("baseline", 0, 1, "pnl")] + allv[:, idx("baseline", 1, 1, "pnl")])
        cut = np.quantile(p1, 0.99)
        drop1 = lambda vs: vs[np.abs(vs[:, idx("baseline", 0, 1, "pnl")] + vs[:, idx("baseline", 1, 1, "pnl")]) < cut]
        dm_1 = day_matrix(coins, drop1)
        r["gap_ioc_without_top_1pct_minutes"] = {
            HORIZONS[h]: wild_t(dm_1, gap("joint_ioc", h), rng, a.boot) for h in PRIMARY_H}
        # Top-minute share of each hour's 1 s profit on the fills that happened.
        shares = []
        for c in coins:
            for day in days:
                for _, vs in minutes.get((c, day), []):
                    p = vs[:, idx("baseline", 0, 1, "pnl")] + vs[:, idx("baseline", 1, 1, "pnl")]
                    if p.sum() != 0:
                        shares.append(float(p[np.argmax(np.abs(p))] / p.sum()))
        r["top_minute_share"] = {"median": float(np.median(shares)), "p90": float(np.quantile(shares, 0.9)),
                                 "max": float(np.max(shares)), "hours": len(shares)}
        if not pooled:
            r["size"] = {arm: float(dm[:, idx(arm)].sum()) for arm in ARMS}
        if not np.isnan(dm[:, SRC0:]).any():
            r["by_source"] = {
                "displaced_share": wild_t(dm, source_share(("print",), pooled), rng_src, a.boot),
                "added_share": wild_t(dm, source_share(("residual", "ioc"), pooled), rng_src, a.boot),
                "notional_usd": {s: float(dm[:, src_idx(s, "notional")].sum()) for s in SOURCES},
            }
            if not pooled:
                r["by_source"]["size"] = {s: float(dm[:, src_idx(s, "size")].sum()) for s in SOURCES}
        r["per_day"] = {day: {"share_ioc": float(share("joint_ioc", pooled)(dm[i])),
                              "gap_ioc_1s": float(gap("joint_ioc", 1)(dm[i]))} for i, day in enumerate(days)}
        (out["pooled"] if g == "pooled" else out["coins"].setdefault(g, {})).update(r)

    # Holm over the 9 primary tests.
    keys = [(c, HORIZONS[h]) for c in COINS for h in PRIMARY_H]
    ps = np.array([out["coins"][c]["gap_ioc"][h]["p"] for c, h in keys])
    for (c, h), adj in zip(keys, holm(ps)):
        out["coins"][c]["gap_ioc"][h]["p_holm"] = float(adj)
    out["any_primary_significant"] = bool(min(holm(ps)) < 0.05)
    if len(days) != a.expect_days or missing:
        print(f"warning: {len(days)} days, {len(missing)} hours missing", file=sys.stderr)
    text = json.dumps(out, indent=1, sort_keys=True, allow_nan=False)
    if a.out:
        a.out.write_text(text + "\n")
    report(out)


def fmt(e, pct=False):
    if e["value"] is None:
        return "n/a"
    if e["lo"] is None:
        return f"{100 * e['value']:.2f}%" if pct else f"{e['value']:+.2f}"
    if pct:
        return f"{100 * e['value']:.2f}% [{100 * e['lo']:.2f}%, {100 * e['hi']:.2f}%]"
    return f"{e['value']:+.2f} [{e['lo']:+.2f}, {e['hi']:+.2f}]"


def report(out):
    print(f"Days: {', '.join(out['days'])}. Coin-hours: {out['hours']}. Missing: {len(out['missing_hours'])}.\n")
    print("| | " + " | ".join([*COINS, "pooled"]) + " |")
    print("|---|" + "---:|" * 4)
    rows = [("Fills to canceled quotes, takers before cancels incl. unfilled IOCs, share of fills that"
             " happened (not added volume)", lambda r: fmt(r["share_ioc"], True)),
            ("Same, without unfilled IOCs (0.1.2 arm)", lambda r: fmt(r["share_joint"], True))]
    if "by_source" in out["pooled"]:
        rows += [("Of which displaced: prints other makers had", lambda r: fmt(r["by_source"]["displaced_share"], True)),
                 ("Of which added: unfilled IOCs and resting takers (upper bound)",
                  lambda r: fmt(r["by_source"]["added_share"], True))]
    for h in PRIMARY_H:
        rows.append((f"Markout gap at {HORIZONS[h]}, bps", lambda r, h=h: fmt(r["gap_ioc"][HORIZONS[h]])))
    for name, f in rows:
        cells = [f(out["coins"][c]) for c in COINS] + [f(out["pooled"])]
        print(f"| {name} | " + " | ".join(cells) + " |")
    print("\nHolm-adjusted p-values, primary tests:")
    for c in COINS:
        print(f"- {c}: " + ", ".join(f"{h} {out['coins'][c]['gap_ioc'][h]['p_holm']:.4f}"
                                      for h in (HORIZONS[x] for x in PRIMARY_H)))


if __name__ == "__main__":
    np.seterr(all="ignore")
    main()
