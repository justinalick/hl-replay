"""One read-only WebSocket session per account. A disconnect ends the session."""

import asyncio
import json
import re
import time
from decimal import Decimal, InvalidOperation
from math import isfinite

from .strategy import integer, units

CHANNELS = (
    "orderUpdates",
    "userFills",
    "userFundings",
    "userNonFundingLedgerUpdates",
    "clearinghouseState",
)


def address(account):
    if not re.fullmatch("0x[0-9a-fA-F]{40}", account):
        raise ValueError("account address")
    return account.lower()


def subscriptions(account, dex=""):
    for name in CHANNELS:
        sub = dict(type=name, user=address(account))
        if name == "clearinghouseState":
            sub["dex"] = dex
        yield {"method": "subscribe", "subscription": sub}


def lots(row, places, field="sz", *, convert=units):
    if row["side"] not in ("B", "A"):
        raise ValueError("side")
    return integer(convert(row[field], places)) * (1 if row["side"] == "B" else -1)


def _rows(rows):
    if type(rows) is not list:
        raise ValueError("expected private event array")
    return rows


def _page_units():
    # Scope the cache to a single large frame. Restrict it to wire
    # strings so malformed and non-string inputs keep their validation.
    from functools import lru_cache

    cached = lru_cache(maxsize=512)(units)

    def convert(value, places):
        return (cached if type(value) is str else units)(value, places)

    return convert


def normalize(message, account, instrument):
    """Scope orderUpdates to the dedicated connection. Keep uncommon ledger
    events intact for independent review instead of guessing cash deltas."""
    ch, data = message["channel"], message["data"]
    account = address(account)
    if ch in ("pong", "subscriptionResponse"):
        return
    if ch not in CHANNELS:
        raise ValueError("unexpected message")
    if ch != "orderUpdates" and address(data["user"]) != account:
        raise ValueError("wrong account")
    d = instrument.sz_decimals
    if ch == "clearinghouseState":
        state = data["clearinghouseState"]
        positions = state["assetPositions"]
        if type(positions) is not list or len(positions) > 1:
            raise ValueError("invalid positions on dedicated account")
        size = "0"
        if positions:
            position = positions[0]["position"]
            if position["coin"] != instrument.symbol:
                raise ValueError("unexpected position on dedicated account")
            size = position["szi"]
        yield dict(
            kind="balance",
            equity=units(state["marginSummary"]["accountValue"], 8),
            position=units(size, d),
            time=integer(state["time"]),
        )
        return
    if ch == "userNonFundingLedgerUpdates":
        for row in _rows(data["nonFundingLedgerUpdates"]):
            yield dict(
                kind="ledger",
                tx=row["hash"],
                delta=row["delta"],
                time=integer(row["time"]),
            )
        return
    rows = (
        data
        if ch == "orderUpdates"
        else data["fills" if ch == "userFills" else "fundings"]
    )
    rows = _rows(rows)
    convert = _page_units() if ch == "userFills" and len(rows) >= 8 else units
    for event in rows:
        row = event["order"] if ch == "orderUpdates" else event
        if row["coin"] != instrument.symbol:
            raise ValueError("unexpected market on dedicated account")
        if ch == "orderUpdates":
            yield dict(
                kind="status",
                client=row.get("cloid"),
                oid=integer(row["oid"], 1),
                status=event["status"],
                leaves=lots(row, d),
                original=lots(row, d, "origSz"),
                limit=integer(units(row["limitPx"], 6 - d), 1),
                time=integer(event["statusTimestamp"]),
            )
        elif ch == "userFills":
            q = lots(row, d, convert=convert)
            if not q or type(row["crossed"]) is not bool:
                raise ValueError("fill")
            yield dict(
                kind="fill",
                oid=integer(row["oid"], 1),
                trade=integer(row["tid"]),
                qty=q,
                price=integer(convert(row["px"], 6 - d), 1),
                fee=convert(row["fee"], 8),
                token=row["feeToken"],
                crossed=row["crossed"],
                pnl=convert(row["closedPnl"], 8),
                time=integer(row["time"]),
            )
        else:
            yield dict(
                kind="funding", time=integer(row["time"]), amount=units(row["usdc"], 8)
            )


def _wire_number(text):
    # units() reads the shortest decimal spelling of floats. A wire number
    # must preserve its value through that conversion, including at zero.
    value = float(text)
    try:
        if isfinite(value) and Decimal(str(value)) == Decimal(text):
            return value
    except InvalidOperation:
        pass
    # Keep ignored metadata opaque. A nonfinite marker cannot pass units()
    # or integer(), and is checked below for fields copied verbatim.
    return float("nan")


def _wire_events(raw, account, instrument):
    marked = False

    def number(text):
        nonlocal marked
        value = _wire_number(text)
        marked |= not isfinite(value)
        return value

    message = json.loads(
        raw, object_pairs_hook=_unique_fields, parse_float=number, parse_constant=number
    )
    for event in normalize(message, account, instrument):
        if marked:
            # Uncommon ledger deltas can contain nested fields that never
            # passed through a fixed-point converter. Refuse a marker there.
            json.dumps(event, allow_nan=False)
        yield event


def _unique_fields(pairs):
    row = {}
    for key, value in pairs:
        if key in row:
            raise ValueError(f"duplicate private feed field: {key}")
        row[key] = value
    return row


async def capture(
    account,
    instrument,
    append,
    invalidate,
    *,
    connect=None,
    timeout=25,
    network="testnet",
):
    """append must durably record the raw event before processing the next row."""
    if connect is None:
        from websockets.asyncio.client import connect
    invalidate("connecting")
    try:
        endpoint = {
            "testnet": "wss://api.hyperliquid-testnet.xyz/ws",
            "mainnet": "wss://api.hyperliquid.xyz/ws",
        }[network]
        async with connect(
            endpoint, max_queue=32, open_timeout=10, max_size=8 << 20
        ) as ws:
            dex = instrument.symbol.split(":")[0] if ":" in instrument.symbol else ""
            for sub in subscriptions(account, dex):
                await ws.send(json.dumps(sub))
            while True:
                try:
                    raw = await asyncio.wait_for(ws.recv(), timeout)
                except TimeoutError:
                    await ws.send(json.dumps({"method": "ping"}))
                    raw = await asyncio.wait_for(ws.recv(), min(5, timeout))
                stamp = time.monotonic_ns()
                if type(raw) is not str:
                    raise ValueError("binary message")
                append("raw", {"received": stamp, "wire": raw})
                for event in _wire_events(raw, account, instrument):
                    append("private", event)
    finally:
        invalidate("disconnected")
