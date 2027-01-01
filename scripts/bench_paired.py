"""Compare two installed package directories on identical offline workloads.

Install each wheel with pip install --no-deps --target DIR in the same
environment. Run python scripts/bench_paired.py BASE_DIR CANDIDATE_DIR.
Time one operation per fresh interpreter after warming it up. Alternate
which build runs first. A changed result fails regardless of the timings.
Use --max-slowdown 0.15 to fail on consistent CPU regressions over 15%.
"""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
from random import Random
from statistics import median
import subprocess
import sys
import time


def sample(root):
    sys.path.insert(0, str(root))
    import hyperghost as hg
    from hyperghost.quote_optimizer import Quote, optimize
    from hyperghost.research import _cohort

    if Path(hg.__file__).resolve().parent != root / "hyperghost":
        raise RuntimeError(f"wrong package imported from {hg.__file__}")
    replay = hg.NodeReplay(**hg.node_fixture_paths("SOL"))
    events = replay.events()
    start = events["ts_ns"][30]
    end = start + 60_000_000_000
    initial = {o: q for o, q, s in replay.book_at(time_ns=start)
               .select("oid", "sz", "side").iter_rows() if s == "ask"}
    changes = [e for e in events.iter_rows(named=True)
               if e["side"] == "ask" and start < e["ts_ns"] <= end]
    rng = Random(194)
    groups = [[Quote(100 + i, n if i < 3 else -n, rng.randrange(2),
                     tuple(rng.randrange(n + 1) for _ in range(16)),
                     tuple(rng.randint(-3, 6) for _ in range(16)))
               for n in (1, 2)] for i in range(6)]
    results = {}

    def measure(name, run, canonical):
        run()
        cpu = time.process_time_ns()
        wall = time.perf_counter_ns()
        value = run()
        elapsed = time.perf_counter_ns() - wall
        used = time.process_time_ns() - cpu
        digest = hashlib.sha256(canonical(value)).hexdigest()
        results[name] = dict(cpu_ns=used, wall_ns=elapsed, digest=digest)

    # SOL sizes have two decimal places. Compare queue sizes in lots to
    # tolerate sub-lot float summation noise across implementations.
    def queues(pair):
        ahead, filled = pair
        return json.dumps([[round(x * 100) for x in ahead], filled]).encode()

    def cohort(row):
        row = dict(row)
        for k in ("initial", "remaining", "new_depth"):
            row[k] = round(row[k] * 100)
        row["departed"] = {k: round(v * 100) for k, v in row["departed"].items()}
        row["survival"] = round(row["survival"], 12)
        return json.dumps(row, sort_keys=True, allow_nan=False).encode()

    measure("replay", replay.top_of_book, lambda frame: frame.write_json().encode())
    measure("queues", lambda: replay._session.queue_observations(5_000_000_000), queues)
    measure("cohort", lambda: _cohort(initial, changes, start, end), cohort)
    measure("quotes", lambda: optimize(groups, ["1/3", "3/7", "0.05", 2] * 4,
                                      position=0, limit=15, budget=5, penalty="0.01"),
            lambda plan: repr(plan).encode())
    return results


def compare(pairs, limit):
    summary = {}
    for name in pairs[0][0]:
        rows = [(a[name], b[name]) for a, b in pairs]
        if len({x["digest"] for pair in rows for x in pair}) != 1:
            raise ValueError(f"{name} output differs between runs or builds")
        ratios = [b["cpu_ns"] / a["cpu_ns"] for a, b in rows]
        slower = limit is not None and sum(r > 1 + limit for r in ratios) * 5 >= 4 * len(rows)
        summary[name] = dict(base_ms=median(a["cpu_ns"] for a, _ in rows) / 1e6,
                             candidate_ms=median(b["cpu_ns"] for _, b in rows) / 1e6,
                             median_ratio=median(ratios), regression=slower)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path, nargs="?")
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--max-slowdown", type=float)
    parser.add_argument("--sample", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.sample:
        print(json.dumps(sample(args.base.resolve())))
        return 0
    if args.candidate is None or args.pairs < 3:
        parser.error("supply both package directories and at least three pairs")
    limit = args.max_slowdown
    if limit is not None and (not math.isfinite(limit) or limit < 0):
        parser.error("max slowdown must be finite and nonnegative")

    pairs = []
    for i in range(args.pairs):
        order = [args.base, args.candidate]
        if i % 2:
            order.reverse()
        runs = [json.loads(subprocess.check_output(
            [sys.executable, "-I", __file__, "--sample", str(root)],
            env=dict(os.environ, POLARS_MAX_THREADS="1", RAYON_NUM_THREADS="1")
        )) for root in order]
        pairs.append(runs[::-1] if i % 2 else runs)
    summary = compare(pairs, limit)
    print(json.dumps(dict(summary=summary, pairs=pairs), indent=2))
    return int(any(item["regression"] for item in summary.values()))


if __name__ == "__main__":
    sys.exit(main())
