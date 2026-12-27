#!/usr/bin/env python3
"""In what order do the takers of one block run, by the priority fee they paid?

Reads node fills (--batch-by-block lines, plain, .gz or .zst via zstdcat) and,
for each block and coin with several aggressing orders, compares every pair of
neighbors in the order they traded: did the first pay at least the rate of the
second? The rate is priorityGas / notional, in HYPE per USDC, so one HYPE price
for the block cancels out. The node rounds each fill's fee up to 1e-8 HYPE; a
pair whose order the rounding could explain counts as "tie".

    scripts/taker_rank_check.py --coins BTC,ETH,SOL <node_fills file>...

Prints counts only. Used in docs/priority-fees.md, "Taker priority".
"""

import argparse
import gzip
import json
import subprocess
from collections import Counter


def lines(path):
    if path.endswith(".gz"):
        with gzip.open(path, "rt") as f:
            yield from f
    elif path.endswith(".zst"):
        with subprocess.Popen(["zstdcat", path], stdout=subprocess.PIPE, text=True) as p:
            yield from p.stdout
    else:
        with open(path) as f:
            yield from f


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("files", nargs="+")
    ap.add_argument("--coins", required=True)
    a = ap.parse_args()
    coins = a.coins.split(",")
    out = {c: Counter() for c in coins}
    for path in a.files:
        for line in lines(path):
            if not any(f'"{c}"' in line for c in coins):
                continue
            takers = {c: {} for c in coins}  # oid -> [gas, notional, fills], in trading order
            for _, f in json.loads(line)["events"]:
                if f["coin"] in takers and f["crossed"] and not f.get("twapId"):
                    t = takers[f["coin"]].setdefault(f["oid"], [0.0, 0.0, 0])
                    t[0] += float(f.get("priorityGas") or 0)
                    t[1] += float(f["px"]) * float(f["sz"])
                    t[2] += 1
            for c, by_oid in takers.items():
                n = out[c]
                ts = list(by_oid.values())
                n["blocks with takers"] += bool(ts)
                n["takers"] += len(ts)
                n["takers that paid"] += sum(t[0] > 0 for t in ts)
                for x, y in zip(ts, ts[1:]):
                    if x[0] > 0 and y[0] > 0:
                        # The true fee is in (gas - fills * 1e-8, gas].
                        if (x[0] - x[2] * 1e-8) / x[1] >= y[0] / y[1]:
                            n["paid, paid: higher rate first"] += 1
                        elif x[0] / x[1] < (y[0] - y[2] * 1e-8) / y[1]:
                            n["paid, paid: lower rate first"] += 1
                        else:
                            n["paid, paid: tie"] += 1
                    elif x[0] > 0:
                        n["paid, then unpaid"] += 1
                    elif y[0] > 0:
                        n["unpaid, then paid"] += 1
                    else:
                        n["neither paid"] += 1
    print(json.dumps({c: dict(sorted(n.items())) for c, n in out.items()}, indent=1))


if __name__ == "__main__":
    main()
