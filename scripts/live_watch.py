#!/usr/bin/env python3
"""Watch a running `hyperghost serve` for as long as it runs.

Two checks from outside the server. A client rebuilds every market's book
from one `l4Book` snapshot and the updates after it; every --every seconds a
second client starts from a fresh snapshot, and 200 blocks on the two must be
equal at the same block, order by order and in queue order. And /healthz and /metrics are saved
every 10 seconds. (Whether the server's book equals the exchange's is what the
server itself checks at each checkpoint: see the metrics.)

    python3 scripts/live_watch.py --coin SOL --coin xyz:GOLD --out watch.jsonl

One JSON object a line: `metrics`, `compare`, `stop`, `snapshot`, `reconnect`.
"""

import argparse
import http.client
import json
import math
import threading
import time
import urllib.error
import urllib.request

from live_soak import WebSocket, digest, insert, resting_level

LOCK = threading.Lock()
AHEAD = 200  # blocks, about 16 s: time for a slow snapshot to arrive


def subscribe(ws, kind, **more):
    sub = {"type": kind, **more}
    ws.send(1, json.dumps({"method": "subscribe", "subscription": sub}).encode())


class Book:
    def __init__(self, snapshot):
        self.levels, self.where, self.at = {"B": {}, "A": {}}, {}, snapshot["height"]
        self.through = self.at
        for o in snapshot["levels"][0] + snapshot["levels"][1]:
            if o["oid"] in self.where:
                raise ValueError(f"duplicate snapshot order {o['oid']}")
            self.levels[o["side"]].setdefault(o["limitPx"], {})[o["oid"]] = o["sz"]
            self.where[o["oid"]] = (o["side"], o["limitPx"])

    def apply(self, updates):
        for x in updates["book_diffs"]:
            oid, what = x["oid"], x["raw_book_diff"]
            if what == "remove":
                side, px = resting_level(self.where, x, str)
                del self.where[oid]
                del self.levels[side][px][oid]
                if not self.levels[side][px]:
                    del self.levels[side][px]
            elif "new" in what:
                if oid in self.where:
                    raise ValueError(f"duplicate live order {oid}")
                side, px, new = x["side"], x["px"], what["new"]
                level = self.levels[side].setdefault(px, {})
                self.levels[side][px] = insert(level, oid, new["sz"], new.get("insertBefore"))
                self.where[oid] = (side, px)
            else:
                side, px = resting_level(self.where, x, str)
                if self.levels[side][px][oid] != what["update"]["origSz"]:
                    raise ValueError(f"order {oid}: size differs from origSz")
                self.levels[side][px][oid] = what["update"]["newSz"]
        self.at = self.through = updates["height"]


def books_of(ws, coins, on_error=lambda why: None, on_snapshot=lambda book, coin: None, mark=lambda *_: None):
    """Rebuild the books from a new connection, for ever. `mark(coin, book,
    h)` is called with each book as it stood before block `h`."""
    books = {}
    for c in coins:
        subscribe(ws, "l4Book", coin=c)
    # Last, so that it is sent after the books: every book is then complete
    # up to the block it names, also a coin that saw no change.
    subscribe(ws, "status")
    for raw in ws:
        m = json.loads(raw)
        d = m["data"]
        if m["channel"] == "error":
            books.clear()
            on_error(d)
        elif m["channel"] == "status":
            for c, b in books.items():
                head = d["head"]
                if type(head) is not int or head < b.through:
                    raise ValueError(f"{c}: status height regressed from {b.through} to {head}")
                mark(c, b, head + 1)
                # Status follows all book updates, including for quiet markets.
                b.through = head
        elif m["channel"] == "l4Book" and "Snapshot" in d:
            s = d["Snapshot"]
            books[s["coin"]] = b = Book(s)
            on_snapshot(b, s["coin"])
        elif m["channel"] == "l4Book":
            u = d["Updates"]
            coin, height = u["coin"], u["height"]
            book = books[coin]
            if type(height) is not int or height <= book.through:
                raise ValueError(f"{coin}: update height {height} already complete through {book.through}")
            mark(coin, book, height)
            book.apply(u)


def follow(a, write, target, reached):
    """The long-lived client."""

    def on_snapshot(b, c):
        write("snapshot", coin=c, height=b.at, orders=len(b.where))

    def mark(c, b, h):
        with LOCK:
            t = target.get(c)
            if t is None or h <= t:
                return
            del target[c]
            # Too late to know the book at `t` if it is already past it.
            reached[c] = (t, digest(b.levels) if b.at <= t else None)

    while True:
        try:
            ws = WebSocket(a.port)
            with ws.s:
                books_of(ws, a.coin, lambda why: write("stop", why=why), on_snapshot, mark)
        except OSError as e:
            write("reconnect", why=str(e))
        except (KeyError, ValueError) as e:
            # A stream that can't be applied is the server's fault.
            write("compare", equal=False, why=repr(e))
        time.sleep(1)


class Done(Exception):
    pass


def compare(a, write, target, reached):
    """Start again from a snapshot, run on for AHEAD blocks, and compare each
    book there with the long-lived client's at the same block."""
    mine, aim = {}, {}
    with LOCK:
        target.clear()
        reached.clear()

    def on_error(why):
        raise ConnectionError(why)

    def on_snapshot(b, c):
        aim[c] = b.at + AHEAD
        with LOCK:
            target[c] = aim[c]

    def mark(c, b, h):
        if c not in mine and h > aim[c]:
            mine[c] = (digest(b.levels), len(b.where))
            if len(mine) == len(a.coin):
                raise Done

    ws = WebSocket(a.port)
    try:
        with ws.s:
            books_of(ws, a.coin, on_error, on_snapshot, mark)
    except Done:
        pass
    time.sleep(12)  # a quiet coin's mark waits for the next status
    with LOCK:
        for c, (d, orders) in mine.items():
            t, theirs = reached.get(c, (None, None))
            if theirs is None:
                write("missed", coin=c, height=aim[c])
            else:
                write("compare", coin=c, height=t, equal=theirs == d, orders=orders)


def compare_often(a, write, target, reached):
    time.sleep(min(a.every, 60))
    while True:
        try:
            compare(a, write, target, reached)
        except OSError as e:
            write("no_snapshot", why=str(e))
        except (KeyError, ValueError) as e:
            write("compare", equal=False, why=repr(e))
        time.sleep(a.every)


def get(url):
    try:
        with urllib.request.urlopen(url, timeout=5) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        with e:
            try:
                return e.code, e.read().decode()
            except (http.client.HTTPException, OSError, UnicodeError):
                return e.code, str(e)
    except (http.client.HTTPException, UnicodeError) as e:
        return 0, str(e)
    except OSError as e:
        return 0, str(e)


def sample(base, write):
    """Keep the watch running across failed scrapes, with an explicit gap."""
    code, why = get(base + "/healthz")
    status, text = get(base + "/metrics")
    values = {}
    error = None
    if status != 200:
        error = f"metrics request failed ({status})"
    else:
        try:
            for line in text.splitlines():
                if not line.strip() or line.startswith("#"):
                    continue
                key, value = line.rsplit(None, 1)
                number = float(value)
                if not math.isfinite(number) or key in values:
                    raise ValueError
                values[key] = number
            if "hyperghost_serving" not in values:
                raise ValueError
        except ValueError:
            values.clear()
            error = "invalid or incomplete metrics"
    write("metrics", health=code, why=why.strip() if code != 200 else None,
          values=values, **({"metrics_error": error} if error else {}))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--coin", action="append", required=True)
    p.add_argument("--port", type=int, default=8000)
    p.add_argument("--metrics", default="http://127.0.0.1:9184")
    p.add_argument("--every", type=float, default=600, help="seconds between comparisons")
    p.add_argument("--seconds", type=float, default=float("inf"))
    p.add_argument("--out", required=True)
    a = p.parse_args()
    out, start = open(a.out, "a", buffering=1), time.monotonic()

    def write(kind, **more):
        out.write(json.dumps({"t": round(time.time(), 3), "kind": kind, **more}) + "\n")

    target, reached = {}, {}
    for f in (follow, compare_often):
        threading.Thread(target=f, args=(a, write, target, reached), daemon=True).start()
    while (now := time.monotonic()) < start + a.seconds:
        sample(a.metrics, write)
        time.sleep(max(0, 10 - (time.monotonic() - now)))


if __name__ == "__main__":
    main()
