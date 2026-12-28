"""The table of docs/random-delays.md: what delay luck alone does to two
baseline strategies on the bundled SOL fixture.

No real order log is public, so the delays are made up from the fixture's own
clocks: at every block the node wrote, the shortest delay an order sent at
that moment could have had, which is one more than the coin's blocks already
stamped by then. Cancels and post-only orders get that delay, takers four
blocks more.

    python scripts/random_delays_demo.py [runs]
"""

import bisect
import gzip
import json
import sys
from datetime import datetime

import hyperghost
from hyperghost import Delays, kit


def ns(text):
    whole, _, frac = text.partition(".")
    seconds = int(datetime.fromisoformat(whole + "+00:00").timestamp())
    return seconds * 10**9 + int((frac + "0" * 9)[:9])


def samples(diffs):
    stamped, written, touched, latest = [], [], [0], 0
    with gzip.open(diffs, "rt") as f:
        for line in f:
            block = json.loads(line)
            latest = max(latest, ns(block["local_time"]))
            stamped.append(ns(block["block_time"]))
            written.append(latest)
            touched.append(touched[-1] + bool(block["events"]))
    out = []
    for i, t in enumerate(written):
        j = bisect.bisect_right(stamped, t)
        if j < len(stamped):  # later blocks are not in the file
            k = touched[j] - touched[i + 1] + 1
            out += [(t, "alo", k), (t, "cancel", k), (t, "taker", k + 4)]
    return out


def main():
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200
    paths = hyperghost.node_fixture_paths()
    replay = hyperghost.NodeReplay(**paths)
    diffs = paths["diffs"]
    rows = samples(diffs if isinstance(diffs, str) else diffs[0])
    fees = {"maker_fee": 0.00015, "taker_fee": 0.00045}
    for name, make in (
        ("JoinTouch", lambda: kit.JoinTouch(size=0.5)),
        ("InventorySkew", lambda: kit.InventorySkew(size=0.5, skew=0.002, max_position=5)),
    ):
        for label, run_ms in (("stretches of 30 s", 30_000), ("every block on its own", 0.001)):
            d = Delays(rows, run_ms=run_ms)
            r = kit.delay_range(replay, make, d, runs=runs, **fees)
            net = {k: round(v, 2) for k, v in r["net"].items()}
            print(f"{name}, {label}: net {net}, sd {r['runs']['net'].std():.3f}, "
                  f"losing {r['losing']:.0%}, constant p50 {r['constant']['p50']:.2f} "
                  f"p90 {r['constant']['p90']:.2f}, mean fills {r['runs']['fills'].mean():.0f}")
    print({a: (d.quantile(a, 0.5), d.quantile(a, 0.9)) for a in ("cancel", "alo", "taker")})


if __name__ == "__main__":
    main()
