"""Unauthenticated Hyperliquid public perpetual data. No account or order methods."""

import json
import random
import sys
import time
from decimal import Decimal
from urllib.request import Request, urlopen

from websockets.exceptions import InvalidURI, WebSocketException
from websockets.sync.client import connect

from .store import append, prune

URL = "wss://api.hyperliquid.xyz/ws"
KINDS = {"l2Book": "book", "trades": "trade", "activeAssetCtx": "context"}


def info(query):
    req = Request(
        "https://api.hyperliquid.xyz/info",
        data=json.dumps(query).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urlopen(req, timeout=15) as response:
        return json.load(response)


def markets(coins=None, dex=None, all_dex=False):
    if coins:
        names = [x.strip() for x in coins.split(",")]
    else:
        dexes = (
            [""] + [d["name"] for d in info({"type": "perpDexs"}) if d]
            if all_dex
            else [dex or ""]
        )
        names = [
            m["name"]
            for d in dexes
            for m in info({"type": "meta", "dex": d})["universe"]
            if not m.get("isDelisted")
        ]
    if not names or not all(names):
        raise ValueError("no markets")
    return list(dict.fromkeys(names))


def positive(x):
    n = Decimal(str(x))
    if not n.is_finite() or n <= 0 or n > Decimal("1e30"):
        raise ValueError("invalid price or quantity")
    return str(x)


class SubscriptionError(ValueError):
    """A server rejection needs configuration changes, not a blind retry."""


def decode(message, recv, coins):
    channel = message["channel"]
    if channel == "error":
        raise SubscriptionError(str(message["data"]))
    if channel not in KINDS:
        return []
    data = message["data"]
    result = []
    for row in data if channel == "trades" else [data]:
        c = row["coin"]
        if c not in coins:
            raise ValueError("unexpected market")
        if channel == "trades":
            if row["side"] not in ("A", "B"):
                raise ValueError("unknown side")
            body = {
                "px": positive(row["px"]),
                "sz": positive(row["sz"]),
                "side": row["side"],
                "tid": int(row["tid"]),
            }
        elif channel == "l2Book":
            bids, asks = row["levels"]

            def levels(side):
                return [[positive(x["px"]), positive(x["sz"])] for x in side]

            body = {"bids": levels(bids), "asks": levels(asks)}
        else:
            body = {
                k: row["ctx"].get(k)
                for k in ("funding", "openInterest", "oraclePx", "markPx", "midPx")
            }
            for v in body.values():
                if v is not None and not Decimal(str(v)).is_finite():
                    raise ValueError("invalid context")
        ts = int(row["time"]) if channel != "activeAssetCtx" else None
        result.append((c, KINDS[channel], recv, ts, body))
    return result


def now():
    return time.time_ns() // 1_000_000


def capture(
    db,
    coins,
    *,
    lite=False,
    retention=None,
    url=URL,
    stop=lambda: False,
    pause=time.sleep,
):
    channels = ["trades", "activeAssetCtx"] + ([] if lite else ["l2Book"])
    if len(coins) * len(channels) > 1000:
        raise ValueError("subscription budget exceeded, narrow --coins or use --lite")
    if retention is not None and retention <= 0:
        raise ValueError("retention must be positive")
    last = db.execute("SELECT coalesce(max(recv),0) FROM events").fetchone()[0]
    if last > now() + 60000:
        raise ValueError("tape clock is in the future")

    def stamp():
        nonlocal last
        last = max(now(), last)
        return last

    def boundary(reason):
        t = stamp()
        append(db, [(c, "gap", t, None, {"reason": reason}) for c in coins])

    delay = 3
    next_prune = 0
    while not stop():
        boundary("session start")
        started = last
        try:
            with connect(
                url,
                open_timeout=12,
                close_timeout=3,
                ping_interval=15,
                ping_timeout=10,
                max_queue=256,
            ) as ws:
                for c in coins:
                    for ch in channels:
                        ws.send(
                            json.dumps(
                                {
                                    "method": "subscribe",
                                    "subscription": {"type": ch, "coin": c},
                                }
                            )
                        )
                pending = {(c, ch) for c in coins for ch in channels}
                start = time.monotonic()
                while not stop():
                    if pending and time.monotonic() - start > 20:
                        raise TimeoutError("subscription acknowledgement missing")
                    msg = json.loads(ws.recv(timeout=45))
                    if msg["channel"] == "subscriptionResponse":
                        sub = msg["data"]["subscription"]
                        pending.discard((sub["coin"], sub["type"]))
                    rows = decode(msg, stamp(), coins)
                    for _, kind, _, ts, body in rows:
                        if kind == "trade" and ts < started:
                            body["bootstrap"] = True
                    if rows:
                        append(db, rows)
                    if last >= next_prune:
                        if retention:
                            prune(db, last - retention * 86400000)
                        next_prune = last + 3600000
                    if time.monotonic() - start > 60:
                        delay = 3
        except (InvalidURI, SubscriptionError, TypeError) as exc:
            raise ValueError(f"check recorder configuration: {exc}") from exc
        except (
            OSError,
            WebSocketException,
            ValueError,
            ArithmeticError,
            KeyError,
        ) as exc:
            print(f"feed interrupted: {exc}", file=sys.stderr)
        finally:
            boundary("disconnected")
        if not stop():
            pause(delay + random.random())
            delay = min(90, delay * 2)


def snapshot(db, coins):
    for coin in coins:
        data = info({"type": "l2Book", "coin": coin})
        t = now()
        append(
            db,
            [
                (coin, "gap", t, None, {"reason": "isolated HTTP snapshot"}),
                *decode({"channel": "l2Book", "data": data}, t, coins),
            ],
        )
