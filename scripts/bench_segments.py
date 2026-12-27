"""Peak memory and time of one simulation over a dataset archive, whole
against interval by interval (hyperghost.simulate_segments), and whether the
two give the same fills.

    python3 scripts/bench_segments.py ARCHIVE_DIR

ARCHIVE_DIR is one archive as scripts/build_dataset.py or
hyperghost.data.fetch_node writes it (docs/build-an-archive.md). Each mode runs in its own process, so
its peak resident set is its own. Prints one JSON object.
"""

import hashlib
import json
import resource
import subprocess
import sys
import time
from pathlib import Path


def paths_of(d: Path):
    m = json.loads((d / "manifest.json").read_text())
    by = {s: [str(d / f["path"]) for f in m["files"] if f["stream"] == s]
          for s in ("diffs", "fills", "statuses", "checkpoint")}
    return {"diffs": by["diffs"], "fills": by["fills"], "statuses": by["statuses"] or None,
            "checkpoints": by["checkpoint"], "coin": m["market"], "sz_decimals": m["sz_decimals"]}


def child(d: Path, mode: str):
    import hyperghost
    from hyperghost import data

    class Quoter(hyperghost.Strategy):
        """Join the touch with one lot each side, re-quote every 200 blocks."""

        def __init__(self):
            self.n = 0

        def on_block(self, ctx):
            self.n += 1
            if self.n % 200 == 1 and ctx.best_bid and ctx.best_ask:
                for oid in list(ctx.open):
                    ctx.cancel(oid)
                ctx.submit("bid", ctx.best_bid, self.lot, "alo")
                ctx.submit("ask", ctx.best_ask, self.lot, "alo")

    p = paths_of(d)
    q = Quoter()
    q.lot = {"BTC": 0.001, "ETH": 0.01, "SOL": 0.2}.get(p["coin"], 1.0)
    t = time.time()
    if mode == "whole":
        sim = hyperghost.NodeReplay(**p).simulate(q, latency=2)
    else:
        sim = hyperghost.simulate_segments(data.node_segments(p), q, latency=2)
    secs = time.time() - t
    h = hashlib.sha256(sim.fills.write_csv().encode()).hexdigest()
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss  # KiB on Linux
    print(json.dumps({"mode": mode, "seconds": round(secs, 1), "peak_rss_mb": round(peak / 1024),
                      "fills": sim.fills.height, "blocks": sim.blocks, "fills_sha256": h,
                      "hyperghost": hyperghost.__version__}))


def main():
    d = Path(sys.argv[1])
    if len(sys.argv) > 2:
        return child(d, sys.argv[2])
    out = {}
    for mode in ("segments", "whole"):
        r = subprocess.run([sys.executable, "-I", __file__, str(d), mode], capture_output=True, text=True)
        if r.returncode:
            sys.exit(r.stderr)
        out[mode] = json.loads(r.stdout)
    out["same_fills"] = out["whole"]["fills_sha256"] == out["segments"]["fills_sha256"]
    print(json.dumps(out, indent=1))


if __name__ == "__main__":
    main()
