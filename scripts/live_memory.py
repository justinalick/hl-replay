#!/usr/bin/env python3
"""Does `hyperghost serve` keep growing on a mainnet-sized book?

    cargo build --release --features server
    python3 scripts/live_memory.py --checkpoints 144     # a day, in minutes

`live_soak.py` tests the logic with a tiny market, and its memory is flat
because nothing in it is large. This one has a book of 100,000 orders, a
busy or quiet spell between any two checkpoints (seeded, log-normal), and
checkpoint files that hold another 400,000 orders of other markets. It runs
the same data through one `serve` per --env, so that settings can be
compared, and prints each one's resident memory at every checkpoint: just
before it, when the most events are held, and just after.

    --env ""  --env MALLOC_MMAP_THRESHOLD_=131072     # the default

The data is synthetic. Linux only (it reads /proc).
"""

import argparse
import json
import os
import random
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from live_soak import BLOCK_NS, FIRST, USER, WebSocket, iso

START_NS = 1_800_000_000 * 10**9
MID = 100_000  # ticks
STREAMS = ("raw_book_diffs", "fills")


class Feed:
    """The files of a node with one large market, SOL."""

    def __init__(self, root, dirs, orders, other):
        self.rng = random.Random(5)
        self.root, self.dirs, self.orders = root, dirs, orders
        self.height, self.next_oid = FIRST - 1, 10**9
        self.levels = {"B": {}, "A": {}}
        self.oids, self.where = [], {}
        self.files = {}
        self.events = 0
        self.other = ",".join(
            f'{{"coin":"OTHER","side":"B","limitPx":"{i}","sz":"1.0","oid":{i}}}' for i in range(1, other + 1)
        )
        for _ in range(orders):
            self.add([])

    def line(self, oid, side, px, what):
        return (
            f'{{"user":"{USER}","oid":{oid},"coin":"SOL","side":"{side}",'
            f'"px":"{px / 1000:.3f}","raw_book_diff":{what}}}'
        )

    def add(self, out):
        oid, self.next_oid = self.next_oid, self.next_oid + 1
        side = "BA"[oid & 1]
        off = 1 + int(self.rng.random() ** 2 * 4000)
        px = MID - off if side == "B" else MID + off
        self.levels[side].setdefault(px, {})[oid] = True
        self.where[oid] = (side, px)
        self.oids.append(oid)
        out.append(self.line(oid, side, px, '{"new":{"sz":"1.0"}}'))

    def remove(self, out):
        i = self.rng.randrange(len(self.oids))
        oid, self.oids[i] = self.oids[i], self.oids[-1]
        self.oids.pop()
        side, px = self.where.pop(oid)
        del self.levels[side][px][oid]
        out.append(self.line(oid, side, px, '"remove"'))

    def ns(self):
        return START_NS + (self.height - FIRST) * BLOCK_NS

    def write(self, stream, text):
        t = time.gmtime(self.ns() // 10**9)
        path = f"{self.root}/node_{stream}_by_block/hourly/{time.strftime('%Y%m%d', t)}/{t.tm_hour}"
        was = self.files.get(stream)
        if was is None or was[0] != path:
            if was:
                was[1].close()
                if was[2]:
                    os.remove(was[2])
            os.makedirs(os.path.dirname(path), exist_ok=True)
            was = self.files[stream] = (path, open(path, "a", 1 << 16), was and was[0])  # noqa: SIM115
        was[1].write(text)

    def block(self, events):
        self.height += 1
        out = []
        for _ in range(events):
            up = len(self.oids) < self.orders or self.rng.random() < 0.5
            (self.add if up else self.remove)(out)
        self.events += events
        head = (
            f'{{"local_time":"{iso(time.time_ns())}","block_time":"{iso(self.ns())}",'
            f'"block_number":{self.height},"events":['
        )
        self.write("raw_book_diffs", head + ",".join(out) + "]}\n")
        self.write("fills", head + "]}\n")

    def flush(self):
        for f in self.files.values():
            f[1].flush()

    def checkpoint(self):
        sides = [
            ",".join(
                f'{{"coin":"SOL","side":"{s}","limitPx":"{px / 1000:.3f}","sz":"1.0","oid":{oid}}}'
                for px in sorted(self.levels[s], reverse=s == "B")
                for oid in self.levels[s][px]
            )
            for s in "BA"
        ]
        text = f'[{self.height}, [["OTHER",[[{self.other}],[]]],["SOL",[[{sides[0]}],[{sides[1]}]]]]]'
        for d in self.dirs:
            for old in sorted(f for f in os.listdir(d) if f.endswith(".json"))[:-2]:
                os.remove(f"{d}/{old}")
            with open(f"{d}/.new", "w") as f:
                f.write(text)
            os.rename(f"{d}/.new", f"{d}/{self.height}.json")


class Server:
    def __init__(self, binary, data, checkpoints, port, env, log):
        self.port = port
        self.p = subprocess.Popen(
            [binary, "serve", data, "--checkpoints", checkpoints, "--market", "SOL=2",
             "--listen", f"127.0.0.1:{port}", "--metrics", f"127.0.0.1:{port + 500}"],
            env={**os.environ, **env}, stdout=subprocess.DEVNULL, stderr=log,
        )

    def metrics(self):
        if self.p.poll() is not None:
            sys.exit(f"serve on port {self.port} ended with {self.p.returncode}")
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{self.port + 500}/metrics", timeout=30) as r:
                text = r.read().decode()
        except OSError:
            return {}
        return {k: float(v) for k, v in (ln.rsplit(" ", 1) for ln in text.splitlines() if ln[:1] != "#")}

    def wait(self, name, least):
        end = time.monotonic() + 120
        while (m := self.metrics()).get(name, 0) < least:
            if time.monotonic() > end:
                sys.exit(f"{name} is {m.get(name)} after 120 s, not {least}")
            time.sleep(0.05)
        return m

    def rss(self):
        """Resident memory in MB. The kernel's "kB" are 1,024 bytes."""
        with open(f"/proc/{self.p.pid}/status") as f:
            return next(int(ln.split()[1]) for ln in f if ln.startswith("VmRSS")) * 1024 / 1e6

    def visit(self):
        """A client that takes the book and a few blocks, and leaves."""
        ws = WebSocket(self.port)
        with ws.s:
            ws.send(1, b'{"method":"subscribe","subscription":{"type":"l4Book","coin":"SOL"}}')
            for i, _ in enumerate(ws):
                if i > 20:
                    return


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bin", default="target/release/hyperghost")
    ap.add_argument("--checkpoints", type=int, default=20)
    ap.add_argument("--blocks", type=int, default=8_300, help="between checkpoints (10 minutes on mainnet)")
    ap.add_argument("--orders", type=int, default=100_000)
    ap.add_argument("--other", type=int, default=400_000, help="orders of other markets in a checkpoint")
    ap.add_argument("--env", action="append", help="NAME=VALUE, comma-separated; one server each")
    ap.add_argument("--port", type=int, default=8100)
    ap.add_argument("--json", help="write every sample here")
    a = ap.parse_args()
    envs = a.env if a.env is not None else ["", "MALLOC_MMAP_THRESHOLD_=131072"]
    servers, rows = [], []
    with tempfile.TemporaryDirectory(prefix="live-memory-") as root:
        dirs = [f"{root}/l4-{i}" for i in range(len(envs))]
        for d in dirs:
            os.mkdir(d)
        feed = Feed(f"{root}/data", dirs, a.orders, a.other)
        for _ in range(50):
            feed.block(20)
        feed.checkpoint()
        for _ in range(50):
            feed.block(20)
        feed.flush()
        try:
            for i, e in enumerate(envs):
                env = dict(kv.split("=", 1) for kv in e.split(",") if kv)
                with open(f"{root}/log-{i}", "w") as log:
                    servers.append(Server(a.bin, f"{root}/data", dirs[i], a.port + i, env, log))
            for n in range(a.checkpoints):
                events = max(8, min(600, int(feed.rng.lognormvariate(3.6, 0.7))))
                for b in range(a.blocks):
                    feed.block(events)
                    if b % 1000 == 0:
                        feed.flush()
                        for s in servers:
                            s.wait("hyperghost_head_block", feed.height - 1500)
                    if b == a.blocks // 2:
                        for s in servers:
                            threading.Thread(target=s.visit, daemon=True).start()
                feed.flush()
                for s in servers:
                    s.wait("hyperghost_head_block", feed.height)
                before = [s.rss() for s in servers]
                feed.checkpoint()
                last = [s.wait("hyperghost_verified_block", feed.height) for s in servers]
                rows.append({
                    "blocks": feed.height - FIRST + 1, "events": feed.events, "events_per_block": events,
                    "before_mb": before, "after_mb": [s.rss() for s in servers],
                    "stops": [m["hyperghost_stops_total"] for m in last],
                    "parts_mb": [{k.split('"')[1]: v / 1e6 for k, v in m.items() if k.startswith("hyperghost_memory_bytes")}
                                 for m in last],
                })
                r = rows[-1]
                print(f"{n + 1:4} {r['blocks']:>9,} blocks {r['events'] / 1e6:6.1f}M events {events:4}/block  MB before",
                      *(f"{x:4.0f}" for x in r["before_mb"]), " after", *(f"{x:4.0f}" for x in r["after_mb"]), flush=True)
        finally:
            for s in servers:
                s.p.kill()
                s.p.wait()
    sixth = max(1, len(rows) // 6)
    for i, e in enumerate(envs):
        after = [r["after_mb"][i] for r in rows]
        print(f"{e or 'default settings'}: after a checkpoint, median MB by sixth of the run:",
              *(f"{statistics.median(after[k : k + sixth]):.0f}" for k in range(0, sixth * 6, sixth) if after[k:]),
              f"| peak {max(max(r['before_mb'][i], r['after_mb'][i]) for r in rows):.0f}, stops {rows[-1]['stops'][i]:.0f}")
        print("   held at the end:", ", ".join(f"{k} {v:.1f}" for k, v in rows[-1]["parts_mb"][i].items()))
    if a.json:
        with open(a.json, "w") as f:
            json.dump({"env": envs, "rows": rows}, f)


if __name__ == "__main__":
    main()
