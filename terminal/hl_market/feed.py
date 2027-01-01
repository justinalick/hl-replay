"""Unauthenticated Hyperliquid public perpetual data. No account or order methods."""

import json
import random
import sys
import time
from decimal import Decimal, InvalidOperation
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
        return json.load(response, parse_float=_amount)


def _amount(text):
    # Keep ordinary numeric fields unchanged. An inexact float would
    # round an amount before positive() or numeric() can validate it.
    try:
        exact = Decimal(text)
    except InvalidOperation as exc:
        raise ValueError("invalid numeric field") from exc
    value = float(text)
    return value if Decimal(str(value)) == exact else exact


def markets(coins=None, dex=None, all_dex=False):
    if coins is not None:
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


def numeric(x):
    try:
        if "_" in str(x):
            raise ValueError("invalid numeric field")
        n = Decimal(str(x))
    except InvalidOperation as exc:
        raise ValueError("invalid numeric field") from exc
    if not n.is_finite() or n.copy_abs() > Decimal("1e30") or (n and float(n) == 0):
        raise ValueError("out-of-range numeric field")
    return n


def positive(x):
    if numeric(x) <= 0:
        raise ValueError("invalid price or quantity")
    return str(x)


def integer(x):
    if type(x) is not int and not (
        isinstance(x, str) and x.isascii() and x.isdecimal()
    ):
        raise ValueError("expected unsigned integer")
    n = int(x)
    if not 0 <= n < 2**63:
        raise ValueError("integer outside SQLite range")
    return n


class SubscriptionError(ValueError):
    """A server rejection needs configuration changes, not a blind retry."""


class MalformedFrame(ValueError):
    """A frame of the wrong shape. The recorder records a gap and reconnects."""


def decode(message, recv, coins):
    try:
        return _decode(message, recv, coins)
    except (TypeError, AttributeError) as exc:
        # For example data:null, a list where an object belongs or ctx:null.
        raise MalformedFrame(f"malformed frame: {exc!r}") from exc


def _decode(message, recv, coins):
    channel = message["channel"]
    if channel == "error":
        raise SubscriptionError(str(message["data"]))
    if channel not in KINDS:
        return []
    data = message["data"]
    result = []
    if channel == "trades" and not isinstance(data, list):
        raise MalformedFrame("expected a trade array")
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
                "tid": integer(row["tid"]),
            }
        elif channel == "l2Book":
            sides = row["levels"]
            if not isinstance(sides, list) or len(sides) != 2:
                raise MalformedFrame("expected two book sides")
            bids, asks = sides

            def levels(side):
                if not isinstance(side, list):
                    raise MalformedFrame("expected a book level array")
                return [[positive(x["px"]), positive(x["sz"])] for x in side]

            body = {"bids": levels(bids), "asks": levels(asks)}
        else:
            body = {
                k: row["ctx"].get(k)
                for k in ("funding", "openInterest", "oraclePx", "markPx", "midPx")
            }
            for key, v in body.items():
                if v is not None:
                    numeric(v)
                    if isinstance(v, Decimal):
                        body[key] = str(v)
        ts = integer(row["time"]) if channel != "activeAssetCtx" else None
        if ts is not None and ts > 8640000000000000:
            raise ValueError("timestamp outside supported date range")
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
                    timeout = 45
                    if pending:
                        timeout = 20 - (time.monotonic() - start)
                        if timeout <= 0:
                            raise TimeoutError("subscription acknowledgement missing")
                    try:
                        msg = json.loads(ws.recv(timeout=timeout), parse_float=_amount)
                    except TimeoutError as exc:
                        if pending:
                            raise TimeoutError("subscription acknowledgement missing") from exc
                        raise
                    try:
                        if msg["channel"] == "subscriptionResponse":
                            sub = msg["data"]["subscription"]
                            pending.discard((sub["coin"], sub["type"]))
                    except (TypeError, AttributeError) as exc:
                        raise MalformedFrame(f"malformed frame: {exc!r}") from exc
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
            # Frame contents raise MalformedFrame instead, so a TypeError here
            # comes from connect() or the subscribe requests.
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
        if not isinstance(data, dict) or "coin" not in data:
            raise MalformedFrame("malformed snapshot market")
        if data["coin"] != coin:
            raise ValueError("snapshot market mismatch")
        t = max(
            now(), db.execute("SELECT coalesce(max(recv),0) FROM events").fetchone()[0]
        )
        try:
            book = decode({"channel": "l2Book", "data": data}, t, coins)
        except KeyError as exc:
            raise MalformedFrame(f"malformed snapshot, missing {exc}") from exc
        append(
            db,
            [
                (coin, "gap", t, None, {"reason": "isolated HTTP snapshot"}),
                *book,
            ],
        )
