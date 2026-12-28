"""Audit one uninterrupted live_watch.py JSONL recording against explicit limits."""

import argparse
import json
import math
import sys
from collections import Counter


def number(value):
    if type(value) not in (float, int) or not math.isfinite(value) or value < 0:
        raise ValueError("expected a finite nonnegative number")
    return value


def count(value):
    if not float(number(value)).is_integer():
        raise ValueError("expected an integer count")
    return value


def quantiles(samples):
    samples.sort()
    return {name: samples[math.ceil(len(samples) * p) - 1]
            for name, p in (("p50", .5), ("p99", .99), ("max", 1))} if samples else {}


def audit(rows, *, coins, min_seconds, max_age_ms, max_unverified,
          max_gap_seconds, max_compare_seconds):
    failures = Counter()
    times, ages = [], []
    checks = {coin: [] for coin in coins}
    first_checkpoint = last_checkpoint = None
    last_head = None
    peak = 0
    for row in rows:
        t = number(row["t"])
        kind = row["kind"]
        if kind == "compare":
            if row.get("equal") is not True:
                failures["comparison_failed"] += 1
            elif row["coin"] in checks:
                checks[row["coin"]].append(t)
            continue
        if kind == "snapshot":
            continue
        if kind in ("stop", "missed", "reconnect", "no_snapshot"):
            failures[kind] += 1
            continue
        if kind != "metrics":
            raise ValueError("unknown watch event")
        if times and t <= times[-1]:
            raise ValueError("metrics timestamps must increase")
        times.append(t)
        if row.get("health") != 200:
            failures["unhealthy"] += 1
        v = row["values"]
        if not isinstance(v, dict) or "metrics_error" in row or not v:
            failures["scrape_failed"] += 1
            continue
        if any(type(v.get(k)) not in (int, float) or v[k] != 1
               for k in ("hyperghost_serving", "hyperghost_healthy")):
            failures["not_ready"] += 1
        try:
            if count(v["hyperghost_checkpoint_mismatches_total"]):
                failures["mismatch_counter_nonzero"] += 1
            if count(v["hyperghost_stops_total"]):
                failures["stop_counter_nonzero"] += 1
            head = number(v["hyperghost_head_block_time_seconds"])
            distance = count(v["hyperghost_blocks_since_verified"])
            matched = count(v["hyperghost_checkpoints_matched_total"])
        except (KeyError, ValueError):
            failures["missing_or_invalid_metrics"] += 1
            continue
        if last_head is not None and head < last_head:
            failures["head_time_regressed"] += 1
        last_head = head
        if first_checkpoint is None:
            first_checkpoint = matched
        elif matched < last_checkpoint:
            failures["counter_reset"] += 1
        last_checkpoint = matched
        peak = max(peak, distance)
        if distance > max_unverified:
            failures["too_far_from_checkpoint"] += 1
        # Subtract in milliseconds to avoid rounding across integer thresholds.
        age = t * 1000 - head * 1000
        if age < 0:
            failures["future_head"] += 1
        else:
            ages.append(age)
            if age > max_age_ms:
                failures["stale"] += 1

    if len(times) < 2:
        raise ValueError("need at least two metrics rows")
    duration = times[-1] - times[0]
    if duration < min_seconds:
        failures["too_short"] += 1
    if last_checkpoint is None or last_checkpoint <= first_checkpoint:
        failures["no_new_checkpoint"] += 1
    gap = max(b - a for a, b in zip(times, times[1:]))
    if gap > max_gap_seconds:
        failures["scrape_gap"] += 1
    coverage = {}
    for coin, stamps in checks.items():
        inside = sorted(t for t in stamps if times[0] <= t <= times[-1])
        edges = [times[0], *inside, times[-1]]
        longest = max(b - a for a, b in zip(edges, edges[1:]))
        coverage[coin] = dict(count=len(inside), max_gap_seconds=longest)
        if not inside or longest > max_compare_seconds:
            failures["comparison_gap_" + coin] += 1
    return dict(passed=not failures, failures=dict(failures), seconds=duration,
                samples=len(times), max_gap_seconds=gap, comparisons=coverage,
                age_samples=len(ages), age_ms=quantiles(ages),
                max_blocks_since_verified=peak if last_head is not None else None)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("log")
    p.add_argument("--coin", dest="coins", action="append", required=True)
    for flag in ("min-seconds", "max-age-ms", "max-gap-seconds", "max-compare-seconds"):
        p.add_argument("--" + flag, type=float, required=True)
    p.add_argument("--max-unverified", type=int, required=True)
    args = vars(p.parse_args())
    path = args.pop("log")
    try:
        for key, value in args.items():
            if key != "coins":
                number(value)
        with open(path, encoding="utf-8") as log:
            result = audit(map(json.loads, log), **args)
        print(json.dumps(dict(limits=args, **result), allow_nan=False, sort_keys=True))
        return 0 if result["passed"] else 1
    except (OSError, KeyError, ValueError, TypeError, OverflowError) as error:
        print(f"invalid watch report input: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
