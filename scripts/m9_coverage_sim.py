#!/usr/bin/env python3
"""Coverage of the M9 interval methods at 10 day clusters (docs/m9-analysis-plan.md, section 6).

Input: the per-minute sums of the two 0.1.2 hours (examples/study_sums), one
JSON file each. Their minutes, pooled, are the population: a simulated day is
1,440 minutes drawn from it with replacement, which keeps their heavy tail.
On top, every day gets its own shift of the primary statistic D (the joint
arm with unfilled IOCs minus the fills that happened, side-balanced bps): the
arm's profit on that day moves by `delta_d * notional / 1e4` on both sides.
delta_d is normal with a variance set so that it explains 0%, 30% or 60% of
the variance of D between hours. The true D of a design is the population's,
since delta has mean zero; it is also estimated from 10^6 simulated days as a
check.

Methods, each a 95% two-sided interval for D from 10 day clusters:
  jackknife   delete-one-day jackknife, Student's t with 9 df
  percentile  percentile bootstrap resampling days
  wild_t      wild cluster bootstrap-t with Webb's six-point weights and the
              null imposed, on the jackknife pseudo-values of D (D is a ratio
              of sums, so it is linearized through them)

Decision rule (plan, section 6): the method whose coverage is at least 94.0%
in all three designs, the one with the shortest median interval if several
are; otherwise the one with the highest worst-case coverage.

    python3 scripts/m9_coverage_sim.py hour0.json hour1.json --horizon 1 --out docs/m9-coverage.json
"""

import argparse
import json
import sys

import numpy as np

DAYS = 10
MINUTES_PER_DAY = 1440
T975_9 = 2.262_157
WEBB = np.array([-np.sqrt(1.5), -1.0, -np.sqrt(0.5), np.sqrt(0.5), 1.0, np.sqrt(1.5)])


def load(paths, h):
    """Per-minute vectors [n_ioc_bid, p_ioc_bid, n_ioc_ask, p_ioc_ask, n_base_bid, ...]."""
    rows = []
    for p in paths:
        with open(p) as fh:
            d = json.load(fh)
        for m in d["minutes"]:
            row = []
            for arm in ("joint_ioc", "baseline"):
                for side in (0, 1):
                    mk = m[arm]["by_side"][side][h]
                    row += [mk["notional"], mk["pnl"]]
            rows.append(row)
    return np.array(rows)


def stat(t):
    """D in bps from summed columns; t has shape (..., 8)."""
    sb = lambda n, p: 0.5 * (t[..., p] / t[..., n] + t[..., p + 2] / t[..., n + 2]) * 1e4
    return sb(0, 1) - sb(4, 5)


def shift(t, delta):
    """Move the arm's profit by delta bps of its notional, on both sides."""
    t = t.copy()
    t[..., 1] += delta * t[..., 0] / 1e4
    t[..., 3] += delta * t[..., 2] / 1e4
    return t


def day_sums(rng, pop, n_days):
    counts = rng.multinomial(MINUTES_PER_DAY, np.full(len(pop), 1 / len(pop)), size=n_days)
    return counts @ pop


def hour_sd_of_d(rng, pop, n=20000):
    counts = rng.multinomial(60, np.full(len(pop), 1 / len(pop)), size=n)
    return np.nanstd(stat(counts @ pop))


def intervals(days, rng, b):
    """(lo, hi) for each method from day sums of shape (10, 8)."""
    total = days.sum(0)
    d = stat(total)
    loo = stat(total - days)
    n = len(days)
    se = np.sqrt((n - 1) / n * ((loo - loo.mean()) ** 2).sum())
    out = {"jackknife": (d - T975_9 * se, d + T975_9 * se)}
    idx = rng.integers(0, n, size=(b, n))
    boot = stat(days[idx].sum(1))
    lo, hi = np.nanpercentile(boot, [2.5, 97.5])
    out["percentile"] = (lo, hi)
    # Wild bootstrap-t on pseudo-values, null imposed: the t of the mean of
    # w * (pseudo - mean), studentized each draw.
    pseudo = n * d - (n - 1) * loo
    c = pseudo - pseudo.mean()
    w = WEBB[rng.integers(0, 6, size=(b, n))]
    x = w * c
    m = x.mean(1)
    s = x.std(1, ddof=1) / np.sqrt(n)
    tstar = np.abs(m / s)
    if not np.any(pseudo != pseudo[0]):
        raise FloatingPointError("constant jackknife")
    q = np.percentile(tstar, 95)
    se_p = pseudo.std(ddof=1) / np.sqrt(n)
    out["wild_t"] = (d - q * se_p, d + q * se_p)
    if not np.isfinite(list(out.values())).all():
        raise FloatingPointError("undefined confidence interval")
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("hours", nargs="+")
    ap.add_argument("--horizon", type=int, default=1, help="index into horizons_ns (1 = 1 s)")
    ap.add_argument("--reps", type=int, default=20000)
    ap.add_argument("--boot", type=int, default=999)
    ap.add_argument("--truth-days", type=int, default=1_000_000)
    ap.add_argument("--seed", type=int, default=20251213)
    ap.add_argument("--out")
    a = ap.parse_args()

    rng = np.random.default_rng(a.seed)
    pop = load(a.hours, a.horizon)
    truth = float(stat(pop.sum(0)))
    sd_hour = float(hour_sd_of_d(rng, pop))
    result = {
        "minutes_in_population": len(pop),
        "horizon_index": a.horizon,
        "true_d_bps": truth,
        "sd_of_hourly_d_bps": sd_hour,
        "reps": a.reps,
        "bootstrap_draws": a.boot,
        "designs": {},
    }
    for share in (0.0, 0.3, 0.6):
        # Between-hour variance of D is sd_hour^2; a day effect explaining
        # `share` of it has variance share / (1 - share) times the rest.
        sd_day = sd_hour * np.sqrt(share / (1 - share)) if share else 0.0
        chunk, sims = 10000, []
        for start in range(0, a.truth_days, chunk):
            k = min(chunk, a.truth_days - start)
            dd = day_sums(rng, pop, k)
            sims.append(shift(dd, rng.normal(0, sd_day, size=k)).sum(0))
        truth_sim = float(stat(np.sum(sims, 0)))
        hits = {m: 0 for m in ("jackknife", "percentile", "wild_t")}
        widths = {m: [] for m in hits}
        bad = 0
        for _ in range(a.reps):
            days = shift(day_sums(rng, pop, DAYS), rng.normal(0, sd_day, size=DAYS))
            try:
                iv = intervals(days, rng, a.boot)
            except FloatingPointError:
                bad += 1
                continue
            for m, (lo, hi) in iv.items():
                hits[m] += lo <= truth <= hi
                widths[m].append(hi - lo)
        n = a.reps - bad
        if n <= 0:
            sys.exit(f"day share {share}: no valid replications for coverage comparison")
        result["designs"][f"day_share_{share:.1f}"] = {
            "sd_of_day_effect_bps": sd_day,
            "true_d_from_simulated_days": truth_sim,
            "failed_reps": bad,
            "coverage": {m: hits[m] / n for m in hits},
            "median_width_bps": {m: float(np.median(widths[m])) for m in widths},
        }
        print(json.dumps(result["designs"][f"day_share_{share:.1f}"]), file=sys.stderr, flush=True)
    worst = {m: min(d["coverage"][m] for d in result["designs"].values()) for m in ("jackknife", "percentile", "wild_t")}
    ok = [m for m, c in worst.items() if c >= 0.94]
    if ok:
        width = {m: max(d["median_width_bps"][m] for d in result["designs"].values()) for m in ok}
        pick = min(ok, key=width.get)
    else:
        pick = max(worst, key=worst.get)
    result["worst_case_coverage"] = worst
    result["chosen_method"] = pick
    text = json.dumps(result, indent=1, sort_keys=True, allow_nan=False)
    if a.out:
        with open(a.out, "w") as fh:
            fh.write(text + "\n")
    print(text)


if __name__ == "__main__":
    np.seterr(all="ignore")
    main()
