#!/usr/bin/env python3
"""Run `hyperghost serve` against a fake node that misbehaves, faster than
the chain, and check every book it serves.

The fake node keeps its own book, in plain dicts that share no code with
hyperghost, and writes the by-block files a real node writes: one block every
80 ms of chain time, hourly files, finished hours compressed and old ones
deleted as a cron job would, and an info server for snapshots. While it runs
it breaks things in turn (FAULTS below). A websocket client in another
process rebuilds the book from `l4Book` and digests it every 500 blocks. The
run fails if any digest differs from the fake node's own, if serving stops
for a fault that should not stop it, if a fault that should stop it goes
unnoticed, or if memory keeps growing.

It needs only Python and a build with the server feature:

    cargo build --release --features server
    python3 scripts/live_soak.py --blocks 1200000     # 26.7 h of chain time

The data is synthetic: one small market. It tests the logic and memory over
a long run, not speed on mainnet-sized blocks.
"""

import argparse
import base64
import collections
import gzip
import hashlib
import json
import multiprocessing as mp
import os
import random
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

FIRST = 2_000_000_000  # first block written
BLOCK_NS = 80_000_000
EVERY = 500  # blocks between digests
STREAMS = ("raw_book_diffs", "fills")
USER = "0x" + "0" * 39 + "1"
SZ, PX = 100, 1000  # lots per coin, ticks per dollar

# name -> does it have to stop serving?
FAULTS = {
    "one stream skips blocks": True,
    "both streams skip blocks": True,
    "node restarts and rewrites blocks": False,
    "a block rewritten with other content": True,
    "node killed inside a line": True,
    "a line written in two halves": False,
    "one stream stalls": False,
    "hyperghost killed (SIGKILL)": False,
    "info server down": False,
    "info server writes half a snapshot": False,
}


def dec(n, per):
    whole, part = divmod(n, per)
    return f"{whole}.{part:0{len(str(per)) - 1}d}".rstrip("0") if part else f"{whole}.0"


def iso(ns):
    s, frac = divmod(ns, 1_000_000_000)
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(s)) + f".{frac:09d}"


def digest(book):
    """Of {side: {px: {oid: sz}}}, levels in price order, orders in queue order."""
    h = hashlib.blake2b(digest_size=12)
    for side in "BA":
        for px in sorted(book[side]):
            h.update(f"{side}{px}:{list(book[side][px].items())}".encode())
    return h.hexdigest()


def insert(level, oid, sz, before):
    if before is None:
        level[oid] = sz
        return level
    if before not in level:
        raise ValueError(f"order {oid}: insertBefore {before} is not at this level")
    out = {}
    for o, s in level.items():
        if o == before:
            out[oid] = sz
        out[o] = s
    return out


class Exchange:
    """A small order book that trades, and the node lines for each block."""

    def __init__(self, seed, start_ns):
        self.rng = random.Random(seed)
        self.book = {"B": {}, "A": {}}
        self.where = {}  # oid -> (side, px)
        self.oids = []
        self.next_oid = 1_000_000
        self.tid = 1
        self.height = FIRST - 1
        self.start_ns = start_ns
        self.mid = 100 * PX
        for _ in range(400):
            self.add([], self.rng.choice("BA"))

    def ns(self, height):
        return self.start_ns + (height - FIRST) * BLOCK_NS

    def diff(self, out, oid, side, px, what):
        out.append(
            f'{{"user":"{USER}","oid":{oid},"coin":"SOL","side":"{side}",'
            f'"px":"{dec(px, PX)}","raw_book_diff":{what}}}'
        )

    def add(self, out, side):
        rng = self.rng
        off = 1 + min(int(rng.expovariate(0.25)), 40)
        px = self.mid - off if side == "B" else self.mid + off
        oid, sz = self.next_oid, rng.randint(1, 5000)
        self.next_oid += rng.randint(1, 5)
        level = self.book[side].setdefault(px, {})
        before = rng.choice(list(level)) if level and rng.random() < 0.15 else None
        self.book[side][px] = insert(level, oid, sz, before)
        self.where[oid] = (side, px)
        self.oids.append(oid)
        extra = "" if before is None else f',"insertBefore":{before}'
        self.diff(out, oid, side, px, f'{{"new":{{"sz":"{dec(sz, SZ)}"{extra}}}}}')

    def drop(self, oid):
        side, px = self.where.pop(oid)
        level = self.book[side][px]
        del level[oid]
        if not level:
            del self.book[side][px]
        return side, px

    def pick(self):
        """A random resting order (gone ones are swept out of the list)."""
        while self.oids:
            i = self.rng.randrange(len(self.oids))
            oid = self.oids[i]
            if oid in self.where:
                return oid
            self.oids[i] = self.oids[-1]
            self.oids.pop()
        return None

    def trade(self, diffs, fills, ms):
        side = self.rng.choice("BA")
        levels = self.book[side]
        if not levels:
            return
        px = max(levels) if side == "B" else min(levels)
        left, taker = self.rng.randint(1, 8000), self.next_oid
        self.next_oid += 1
        gone = []
        for oid, sz in list(levels[px].items()):
            if left == 0:
                break
            f = min(left, sz)
            left -= f
            levels[px][oid] = sz - f
            self.diff(
                diffs, oid, side, px,
                f'{{"update":{{"origSz":"{dec(sz, SZ)}","newSz":"{dec(sz - f, SZ)}"}}}}',
            )
            other = "A" if side == "B" else "B"
            for o, s, crossed in ((oid, side, "false"), (taker, other, "true")):
                fills.append(
                    f'["{USER}",{{"coin":"SOL","px":"{dec(px, PX)}","sz":"{dec(f, SZ)}",'
                    f'"side":"{s}","time":{ms},"startPosition":"0.0","dir":"Open Long",'
                    f'"closedPnl":"0.0","oid":{o},"crossed":{crossed},"fee":"0.0",'
                    f'"tid":{self.tid},"feeToken":"USDC","twapId":null}}]'
                )
            self.tid += 1
            if f == sz:
                gone.append(oid)
        for oid in gone:
            s, p = self.drop(oid)
            self.diff(diffs, oid, s, p, '"remove"')
        if self.rng.random() < 0.5:
            step = 1 if side == "A" else -1
            if 50 * PX < self.mid + step < 200 * PX:
                # Move only where nothing rests, so the book never crosses.
                best = self.best("A" if step > 0 else "B")
                if best is None or (self.mid + step - best) * step < 0:
                    self.mid += step

    def hand_over(self, fills, ms):
        """A position taken over away from the book: two fills, no diff."""
        oid, self.next_oid = self.next_oid, self.next_oid + 1
        for s, crossed in (("A", "false"), ("B", "true")):
            fills.append(
                f'["{USER}",{{"coin":"SOL","px":"{dec(self.mid, PX)}","sz":"1.00","side":"{s}",'
                f'"time":{ms},"startPosition":"0.0","dir":"Liquidated Isolated Long",'
                f'"closedPnl":"0.0","oid":{oid},"crossed":{crossed},"fee":"0.0",'
                f'"tid":{self.tid},"feeToken":"USDC","twapId":null}}]'
            )
        self.tid += 1

    def best(self, side):
        levels = self.book[side]
        return None if not levels else (max(levels) if side == "B" else min(levels))

    def block(self):
        """Advance one block: the lines of each stream."""
        self.height += 1
        ns, rng = self.ns(self.height), self.rng
        diffs, fills = [], []
        for _ in range(rng.choice((0, 0, 1, 2, 3, 4))):
            if len(self.where) < 300 or (len(self.where) < 500 and rng.random() < 0.5):
                self.add(diffs, rng.choice("BA"))
            else:
                oid = self.pick()
                side, px = self.drop(oid)
                self.diff(diffs, oid, side, px, '"remove"')
        if rng.random() < 0.15:
            self.trade(diffs, fills, ns // 1_000_000)
        if rng.random() < 0.01:
            self.hand_over(fills, ns // 1_000_000)
        head = f'{{"local_time":"{iso(time.time_ns())}","block_time":"{iso(ns)}","block_number":{self.height},"events":['
        return head + ",".join(diffs) + "]}\n", head + ",".join(fills) + "]}\n"

    def checkpoint(self):
        sides = [
            ",".join(
                f'{{"coin":"SOL","side":"{s}","limitPx":"{dec(px, PX)}","sz":"{dec(sz, SZ)}","oid":{o}}}'
                for px in sorted(self.book[s], reverse=s == "B")
                for o, sz in self.book[s][px].items()
            )
            for s in "BA"
        ]
        return f'[{self.height}, [["SOL",[[{sides[0]}],[{sides[1]}]]]]]'


class Node:
    """Files, retention and the info server."""

    def __init__(self, root, ex):
        self.root, self.ex = root, ex
        self.lock = threading.Lock()
        self.down = self.half = False
        self.held = {s: [] for s in STREAMS}  # lines of a stalled stream
        self.stalled = None
        self.recent = collections.deque(maxlen=200)  # (height, lines)
        self.hour = None
        self.crons = []
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.addr = "127.0.0.1:%d" % self.sock.getsockname()[1]
        threading.Thread(target=self.info, daemon=True).start()

    def path(self, stream, height):
        t = time.gmtime(self.ex.ns(height) // 1_000_000_000)
        day = os.path.join(self.root, f"node_{stream}_by_block", "hourly", time.strftime("%Y%m%d", t))
        os.makedirs(day, exist_ok=True)
        return os.path.join(day, str(t.tm_hour))

    def append(self, stream, height, text):
        if stream == self.stalled:
            self.held[stream].append((height, text))
            return
        with open(self.path(stream, height), "a") as f:
            f.write(text)

    def resume(self):
        stream, self.stalled = self.stalled, None
        for height, text in self.held[stream]:
            self.append(stream, height, text)
        self.held[stream].clear()

    def cron(self, height):
        """At each new hour, compress the finished one and delete old ones."""
        hour = self.path(STREAMS[0], height)
        if hour == self.hour:
            return
        self.hour = hour
        for s in STREAMS:
            base = os.path.join(self.root, f"node_{s}_by_block", "hourly")
            files = sorted(
                (os.path.join(d, f) for d in os.listdir(base) for f in os.listdir(os.path.join(base, d))
                 for d in [os.path.join(base, d)]),
                key=lambda p: (os.path.dirname(p), int(os.path.basename(p).split(".")[0])),
            )
            for p in files[:-4]:
                os.remove(p)
            for d in os.listdir(base):
                if not os.listdir(os.path.join(base, d)):
                    os.rmdir(os.path.join(base, d))
            done = [p for p in files[-4:-2] if not p.endswith(".gz")]

            def squeeze(paths):
                for p in paths:
                    with open(p, "rb") as i, gzip.open(p + ".gz", "wb", 1) as o:
                        shutil.copyfileobj(i, o)
                    os.remove(p)

            t = threading.Thread(target=squeeze, args=(done,))
            t.start()
            self.crons.append(t)

    def info(self):
        while True:
            c, _ = self.sock.accept()
            with c:
                if self.down:
                    continue
                req = b""
                while not req.endswith(b"}}") and b'"outPath"' not in req:
                    got = c.recv(65536)
                    if not got:
                        break
                    req += got
                out = json.loads(req.split(b"\r\n\r\n", 1)[1])["outPath"]
                with self.lock:
                    text = self.ex.checkpoint()
                if self.half:
                    self.half = False
                    text = text[: len(text) // 2]
                with open(out, "w") as f:
                    f.write(text)
                c.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nnull")


class WebSocket:
    """Enough of RFC 6455 to read a server's text messages, fast."""

    def __init__(self, port):
        self.s = socket.create_connection(("127.0.0.1", port), 5)
        self.s.settimeout(60)
        self.buf = bytearray()
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(
            f"GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode()
        )
        while (end := self.buf.find(b"\r\n\r\n")) < 0:
            self.more()
        if not self.buf.startswith(b"HTTP/1.1 101"):
            raise ConnectionError(bytes(self.buf[:60]))
        del self.buf[: end + 4]

    def more(self):
        got = self.s.recv(1 << 20)
        if not got:
            raise ConnectionError("closed")
        self.buf += got

    def send(self, op, data):
        mask = os.urandom(4)
        head = bytes([0x80 | op]) + (bytes([0x80 | len(data)]) if len(data) < 126 else b"\xfe" + len(data).to_bytes(2, "big"))
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def __iter__(self):
        at = 0
        while True:
            have = len(self.buf) - at
            head, n = 2, 0
            if have >= 2:
                n = self.buf[at + 1] & 127
                if n >= 126:
                    wide = 2 if n == 126 else 8
                    head += wide
                    n = int.from_bytes(self.buf[at + 2 : at + 2 + wide], "big") if have >= head else 0
            if have < head or have < head + n:
                del self.buf[:at]
                at = 0
                self.more()
                continue
            op = self.buf[at]
            data = bytes(self.buf[at + head : at + head + n])
            at += head + n
            if op == 0x81:
                yield data
            elif op == 0x89:
                self.send(0xA, data)
            elif op == 0x88:
                raise ConnectionError("closed by the server")
            else:
                raise ValueError(f"unexpected frame {op:#x}")


def resting_level(where, change, price):
    """Check supplied routing fields before removing or resizing an order."""
    oid = change["oid"]
    side, px = where[oid]
    if change.get("side", side) != side or ("px" in change and price(change["px"]) != px):
        raise ValueError(f"order {oid}: diff disagrees with resting level")
    return side, px


def client(port, out):
    """Rebuild the book from the stream; report digests, stops, snapshots."""
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    lot = lambda s: round(float(s) * SZ)  # noqa: E731
    tick = lambda s: round(float(s) * PX)  # noqa: E731
    while True:
        try:
            ws = WebSocket(port)
            with ws.s:
                for sub in ({"type": "l4Book", "coin": "SOL"}, {"type": "status"}):
                    ws.send(1, json.dumps({"method": "subscribe", "subscription": sub}).encode())
                book, where, at = None, {}, None
                for raw in ws:
                    m = json.loads(raw)
                    d = m["data"]
                    if m["channel"] == "error":
                        book = None
                        if d.startswith("STOPPED"):
                            out.put(("stop", time.monotonic(), d))
                    elif m["channel"] != "l4Book":
                        continue
                    elif "Snapshot" in d:
                        s = d["Snapshot"]
                        book, where, at = {"B": {}, "A": {}}, {}, s["height"]
                        for o in s["levels"][0] + s["levels"][1]:
                            px = tick(o["limitPx"])
                            book[o["side"]].setdefault(px, {})[o["oid"]] = lot(o["sz"])
                            where[o["oid"]] = (o["side"], px)
                        out.put(("snapshot", time.monotonic(), at))
                        out.put(("digest", at, digest(book)))
                    else:
                        u = d["Updates"]
                        # The book after the last mark before this block.
                        mark = (u["height"] - 1) // EVERY * EVERY
                        if mark >= at:
                            out.put(("digest", mark, digest(book)))
                        at = u["height"]
                        for x in u["book_diffs"]:
                            oid, what = x["oid"], x["raw_book_diff"]
                            if what == "remove":
                                side, px = resting_level(where, x, tick)
                                del where[oid]
                                del book[side][px][oid]
                                if not book[side][px]:
                                    del book[side][px]
                            elif "new" in what:
                                side, px = x["side"], tick(x["px"])
                                level = book[side].get(px, {})
                                book[side][px] = insert(level, oid, lot(what["new"]["sz"]), what["new"].get("insertBefore"))
                                where[oid] = (side, px)
                            else:
                                side, px = resting_level(where, x, tick)
                                assert book[side][px][oid] == lot(what["update"]["origSz"])
                                book[side][px][oid] = lot(what["update"]["newSz"])
        except OSError:
            pass
        except Exception as e:  # noqa: BLE001  the harness must hear of it
            out.put(("broken", time.monotonic(), repr(e)))
            raise
        time.sleep(0.05)


class Server:
    """`hyperghost serve`, restarted when it ends, as systemd would."""

    def __init__(self, binary, root, node, log):
        self.args = [binary, "serve", root, "--checkpoints", os.path.join(root, "ck"), "--market", "SOL=2",
                     "--info-server", node.addr, "--snapshot-every", "1"]
        self.ports = [self.free(), self.free()]
        self.args += ["--listen", f"127.0.0.1:{self.ports[0]}", "--metrics", f"127.0.0.1:{self.ports[1]}"]
        self.log = log
        self.totals = collections.Counter()
        self.last = {}
        self.exits = 0
        self.start()

    @staticmethod
    def free():
        with socket.create_server(("127.0.0.1", 0)) as s:
            return s.getsockname()[1]

    def start(self):
        self.p = subprocess.Popen(self.args, stderr=self.log, stdout=self.log)

    def watch(self):
        if self.p.poll() is not None:
            self.exits += 1
            self.carry()
            self.start()

    def kill(self):
        self.p.kill()
        self.p.wait()
        self.carry()
        self.start()

    def carry(self):
        for k, v in self.last.items():
            if k.split("{")[0].endswith("_total"):
                self.totals[k] += v
        self.last = {}

    def total(self, k):
        return self.totals[k] + self.last.get(k, 0)

    def metrics(self):
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{self.ports[1]}/metrics", timeout=3) as r:
                text = r.read().decode()
        except (OSError, urllib.error.URLError):
            return self.last
        self.last = {m[1]: float(m[2]) for m in re.finditer(r"^(\w+(?:\{[^}]*\})?) (\S+)$", text, re.M)}
        return self.last


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", default="target/release/hyperghost")
    ap.add_argument("--blocks", type=int, default=60_000)
    ap.add_argument("--fault-every", type=int, default=5_000, help="blocks between faults")
    ap.add_argument("--max-lag", type=int, default=2_000, help="blocks the reader may be behind before the node waits")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--json", help="write the summary here")
    a = ap.parse_args()

    root = tempfile.mkdtemp(prefix="hyperghost-soak-")
    os.mkdir(os.path.join(root, "ck"))
    ex = Exchange(a.seed, time.time_ns() - a.blocks * BLOCK_NS)
    node = Node(root, ex)
    marks = {}
    rng = random.Random(a.seed + 1)

    def write(n, streams=STREAMS):
        """`n` more blocks, one append per stream and hour file."""
        with node.lock:
            texts = {}
            for _ in range(n):
                both = ex.block()
                h = ex.height
                if h % EVERY == 0:
                    marks[h] = digest(ex.book)
                node.recent.append((h, both))
                for s, line in zip(STREAMS, both):
                    if s in streams:
                        texts.setdefault((s, node.path(s, h)), [h, []])[1].append(line)
            for (s, _), (h, ls) in texts.items():
                node.append(s, h, "".join(ls))
            node.cron(ex.height)

    write(300)
    log = open(os.path.join(root, "serve.log"), "w")
    srv = Server(a.bin, root, node, log)
    q = mp.Queue()
    cl = mp.Process(target=client, args=(srv.ports[0], q), daemon=True)
    cl.start()

    seen = collections.Counter()
    wrong, stops, outages, down_since = [], [], [], None
    waiting = {}
    checked = FIRST  # the client has reported books up to here

    def listen():
        nonlocal down_since, checked
        while not q.empty():
            kind, x, y = q.get()
            seen[kind] += 1
            if kind == "digest":
                waiting[x] = y
                checked = max(checked, x)
            elif kind == "stop":
                stops.append(y)
                down_since = down_since or x
            elif kind == "snapshot" and down_since:
                outages.append(x - down_since)
                down_since = None
            elif kind == "broken":
                wrong.append(("client", y))
        for h in [h for h in waiting if h % EVERY == 0 and h in marks]:
            if waiting.pop(h) != marks[h]:
                wrong.append((h, "book differs from the exchange's"))
        for h in [h for h in waiting if h % EVERY]:
            del waiting[h]

    rss = []

    def settle(serving=False, lag=a.max_lag, limit=60):
        """Wait until the reader is within `lag` blocks (and serving)."""
        t0 = time.monotonic()
        while True:
            srv.watch()
            m = srv.metrics()
            listen()
            if checked < ex.height - 3 * EVERY - lag and time.monotonic() - t0 < limit:
                time.sleep(0.002)  # the client is behind
                continue
            if ex.height - m.get("hyperghost_head_block", 0) <= lag and (
                not serving or m.get("hyperghost_serving") == 1
            ):
                return True
            if time.monotonic() - t0 > limit:
                return False
            time.sleep(0.01)

    def stops_now():
        srv.metrics()
        return srv.total("hyperghost_stops_total")

    def fault(name):
        nonlocal rude
        if name.endswith("skip blocks") or name.endswith("skips blocks"):
            write(rng.randint(1, 40), () if name.startswith("both") else (rng.choice(STREAMS),))
        elif name.startswith("node restarts"):
            for h, both in list(node.recent)[-rng.randint(2, 150):]:
                for s, line in zip(STREAMS, both):
                    node.append(s, h, line)
        elif name.startswith("a block rewritten"):
            h, both = node.recent[-rng.randint(2, 100)]
            node.append(STREAMS[0], h, both[0].replace('"events":[', '"events":[' + (
                f'{{"user":"{USER}","oid":7,"coin":"ETH","side":"B","px":"1.0","raw_book_diff":"remove"}}'
            ) + ("," if '"events":[]' not in both[0] else "")))
        elif name.startswith("node killed"):
            with node.lock:
                both = ex.block()
                node.append(STREAMS[0], ex.height, both[0][: len(both[0]) // 2])
                for h, old in [*list(node.recent)[-20:], (ex.height, both)]:
                    for s, line in zip(STREAMS, old):
                        node.append(s, h, line)
                if ex.height % EVERY == 0:
                    marks[ex.height] = digest(ex.book)
                node.recent.append((ex.height, both))
        elif name.startswith("a line written"):
            with node.lock:
                both = ex.block()
                if ex.height % EVERY == 0:
                    marks[ex.height] = digest(ex.book)
                node.recent.append((ex.height, both))
                node.append(STREAMS[1], ex.height, both[1])
                node.append(STREAMS[0], ex.height, both[0][:60])
                time.sleep(0.05)
                node.append(STREAMS[0], ex.height, both[0][60:])
        elif name.startswith("one stream stalls"):
            node.stalled = rng.choice(STREAMS)
            write(1_500)
            time.sleep(0.3)
            node.resume()
        elif name.startswith("hyperghost killed"):
            srv.kill()
        elif name.startswith("info server down"):
            node.down = True
            write(2_000)
            time.sleep(2.5)
            node.down = False
        elif name.startswith("info server writes"):
            node.half = True
        # And someone connects and never reads or finishes the handshake.
        for s in rude:
            s.close()
        rude = [socket.create_connection(("127.0.0.1", srv.ports[0])) for _ in range(3)] if srv.p.poll() is None and port_open(srv.ports[0]) else []

    def port_open(port):
        try:
            socket.create_connection(("127.0.0.1", port), 0.2).close()
            return True
        except OSError:
            return False

    rude = []
    problems = []
    done = collections.Counter()
    order = list(FAULTS)
    t0 = time.monotonic()
    time.sleep(1)
    write(100)  # it starts after a snapshot of the last block written
    if not settle(serving=True, limit=20):
        srv.p.kill()
        sys.exit(f"never served: see {root}/serve.log")
    next_fault, said = FIRST + a.fault_every, time.monotonic()
    while ex.height < FIRST + a.blocks:
        write(100)
        settle()
        if ex.height >= next_fault:
            next_fault += a.fault_every
            name = order[sum(done.values()) % len(order)]
            settle(serving=True, lag=0)
            before = stops_now()
            fault(name)
            done[name] += 1
            write(50)
            if not settle(serving=True, lag=0):
                problems.append(f"{name}: not serving again within 60 s")
            stopped = stops_now() - before
            if FAULTS[name] and stopped < 1:
                problems.append(f"{name}: went unnoticed at block {ex.height}")
            if not FAULTS[name] and stopped > 0:
                problems.append(f"{name}: stopped serving at block {ex.height}")
            if "hyperghost killed" not in name and srv.last.get("process_resident_memory_bytes"):
                rss.append((ex.height, srv.last["process_resident_memory_bytes"]))
        if time.monotonic() - said > 60:
            said = time.monotonic()
            print(f"  {ex.height - FIRST:,} blocks, {sum(done.values())} faults, {seen['digest']:,} books checked, "
                  f"{len(wrong)} wrong, {srv.last.get('process_resident_memory_bytes', 0) / 1e6:.0f} MB", flush=True)
    while (ex.height + 1) % EVERY != 1:
        write(1)
    write(20)  # a later block with events, so the last mark is reported
    if not settle(serving=True, lag=0):
        problems.append("not serving at the end")
    time.sleep(1.0)
    listen()
    wall = time.monotonic() - t0

    # Idle now: how much CPU does it use with half-open connections waiting?
    def cpu():
        f = open(f"/proc/{srv.p.pid}/stat").read().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

    c0 = cpu()
    time.sleep(3)
    idle_cpu = (cpu() - c0) / 3
    left = [f for f in os.listdir(os.path.join(root, "ck")) if f.endswith(".json")]
    srv.metrics()
    third = max(len(rss) // 3, 1)
    mid = max((r for _, r in rss[third:2 * third]), default=0)
    end = max((r for _, r in rss[2 * third:]), default=0)
    if end > mid * 1.25 + 20e6:
        problems.append(f"memory still growing: {mid / 1e6:.0f} MB, then {end / 1e6:.0f} MB")
    if srv.exits:
        problems.append(f"serve ended by itself {srv.exits} times")
    if wrong:
        problems.append(f"{len(wrong)} wrong books: {wrong[:3]}")
    if seen["digest"] < a.blocks / EVERY * 0.8:
        problems.append(f"only {seen['digest']} books checked")
    outages.sort()
    summary = {
        "blocks": ex.height - FIRST + 1,
        "chain_hours": round((ex.height - FIRST) * BLOCK_NS / 3.6e12, 1),
        "wall_seconds": round(wall),
        "faults": dict(done),
        "books_checked": seen["digest"],
        "wrong_books": len(wrong),
        "stops": srv.total("hyperghost_stops_total"),
        "checkpoints_matched": srv.total("hyperghost_checkpoints_matched_total"),
        "checkpoint_mismatches": srv.total("hyperghost_checkpoint_mismatches_total"),
        "outage_seconds_median": round(outages[len(outages) // 2], 2) if outages else None,
        "outage_seconds_max": round(outages[-1], 2) if outages else None,
        "rss_mb_middle_third_max": round(mid / 1e6),
        "rss_mb_last_third_max": round(end / 1e6),
        "idle_cpu_share": round(idle_cpu, 3),
        "snapshot_files_left": len(left),
        "problems": problems,
    }
    print(json.dumps(summary, indent=2))
    if a.json:
        with open(a.json, "w") as f:
            json.dump(summary, f, indent=2)
            f.write("\n")
    srv.p.kill()
    cl.kill()
    for t in node.crons:
        t.join()
    if problems:
        print(f"files and log kept in {root}", file=sys.stderr)
        return 1
    log.close()
    shutil.rmtree(root)
    return 0


if __name__ == "__main__":
    sys.exit(main())
