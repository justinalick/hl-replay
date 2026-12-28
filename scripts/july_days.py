"""The worked example of docs/july-days.md: two strategies on ten days of SOL
from the July 2026 dataset.

    python scripts/july_days.py july --out docs/july-days-results.json

The first argument is where the hours go; those already there are kept. The
settings below were written down before the ten days were run. 19 July was
seen while the code was built.
"""

import argparse
import json
import platform
import resource
import time
from pathlib import Path

import hyperghost
from hyperghost import backtest, data

# Every UTC day from 19 July on for which the dataset lists at least 20 whole
# hours. Restarts of its node, found on download, take away a few more.
DAYS = [*(f"2026-07-{d}" for d in range(19, 28)), "2026-07-30"]
SIMULATE = {"maker_fee": 0.00015}


def configs(dest):
    days = [w for d in DAYS for w in data.july_2026_days("SOL", d, d, dest=dest)]
    return {
        "break_even": {"strategy": "join_touch", "params": {"size": 1}, "latencies": [1, 2, 4, 8, 16],
                       "simulate": SIMULATE, "windows": days},
        "walk_forward": {"strategy": "inventory_skew", "grid": {"size": [1, 10], "skew": [0, 0.002, 0.01]},
                         "simulate": {"latency": 4, **SIMULATE}, "steps": days, "train_steps": 3},
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dest")
    ap.add_argument("--out")
    ap.add_argument("--workers", type=int, default=4)
    a = ap.parse_args()

    start = time.time()
    left_out = [x for d in DAYS for x in data.fetch_july_2026_hours("SOL", d, 24, dest=a.dest, progress=print)["left_out"]]
    fetched = time.time() - start
    manifests = [json.loads(p.read_text()) for d in DAYS
                 for p in Path(a.dest).glob(f"sol_{d.replace('-', '')}_*_3600s/*_manifest.json")]
    kinds = ("book_diffs", "order_statuses", "trades")
    cost = {
        "hours": len(manifests),
        # What fetching SOL alone reads: the files of the dataset it came from.
        "download_gb": sum(s["bytes"] for m in manifests for k in kinds for s in m[k]["source_members"]) / 1e9,
        "disk_gb": sum(f.stat().st_size for d in DAYS
                       for f in Path(a.dest).glob(f"sol_{d.replace('-', '')}_*_3600s/*")) / 1e9,
        "fetch_seconds": round(fetched),
    }

    run = {"break_even": backtest.break_even, "walk_forward": backtest.walk_forward}
    results = {}
    for name, cfg in configs(a.dest).items():
        start = time.time()
        results[name] = run[name](cfg, workers=a.workers)
        cost[f"{name}_seconds"] = round(time.time() - start)
    cost |= {"workers": a.workers, "machine": platform.machine(), "python": platform.python_version(),
             # ru_maxrss is in KB on Linux: the largest single worker.
             "peak_gb_per_worker": resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1e6}

    out = {"dataset": data.JULY_2026_DOI, "hyperghost_version": hyperghost.__version__, "days": DAYS,
           "left_out": left_out, "cost": cost, **results}
    if a.out:
        text = json.dumps(out, indent=1, allow_nan=False).replace(json.dumps(a.dest), '"july"')
        Path(a.out).write_text(text + "\n")
    b, w = results["break_even"], results["walk_forward"]
    money = lambda r: (f"{r['net']:9.2f}  minutes [{r['low']:.2f}, {r['high']:.2f}]  "  # noqa: E731
                       f"days [{r['day_low']:.2f}, {r['day_high']:.2f}]  {r['verdict']}")
    for r in b["rows"]:
        print(f"delay {r['latency']:2} blocks, {r['delay_ms']:5.0f} ms, {r['fills']:6} fills  {money(r)}")
    print("held-out days:", money(w["test"]))
    for f in w["folds"]:
        print(f["test_step"], f["chosen"], "train", round(f["train"]["net"], 2), "test", round(f["test"]["net"], 2))
    print(json.dumps(cost, indent=1))


if __name__ == "__main__":
    main()
