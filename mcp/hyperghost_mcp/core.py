"""The work behind each MCP tool, with no MCP in it.

Every function takes plain arguments and returns plain dicts, so the tests
can call it directly and the server stays a thin layer of descriptions.
"""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from threading import Lock
from typing import Any

import hyperghost
import polars as pl

SUFFIXES = {
    "diffs": "_book_diffs.jsonl.gz",
    "statuses": "_order_statuses.bin.gz",
    "trades": "_trades.jsonl.gz",
}

MAX_BOOK_ROWS = 200
MAX_DEPTH = 10
MAX_HORIZON = 500

# One line each, returned with every simulation so no caller reads a fill
# without them. The long form is in the server instructions and README.
CAVEATS = [
    "Model: Hyperliquid matching as of December 2025 on Oxford L4 data, the only data this server loads (node files: use the Python package). No priority fees; nobody reacts to the hypothetical order.",
    "Invisible queue: resting orders the data never touches are not in the book, so the size ahead reported here is a lower bound. That does not make a resting order fill too soon: an order nothing touched had nothing trade past it.",
    "Held-out test (docs/fidelity.md): twins of hidden real Oxford orders got 61% [55, 67] of the real fill notional, so fills here run low for a single order. The older queue check (0 mismatches) is circular: consistency, not accuracy.",
    "A few in-block labels are wrong (docs/sorted-labels.md): a post-only add sent with a GTC or IOC is taken to run before the takers, and a modify's cancel half with the cancels. The studies correct them; this simulation does not.",
    "Without impact=True the order never changes the historical book; with it, the effect is first order only.",
]


class Refused(Exception):
    """A request the server will not run. The message says why."""


@dataclass
class Window:
    id: str
    coin: str
    stem: str
    replay: hyperghost.OxfordReplay
    report: dict[str, int]
    _top: tuple[int, pl.DataFrame] | None = None
    _top_lock: Any = field(default_factory=Lock, init=False, repr=False, compare=False)

    def top(self, depth: int) -> pl.DataFrame:
        # A deeper frame includes every shallower level. Retain one frame
        # per window and project its columns without copying the buffers.
        cached = self._top
        if cached is None or depth > cached[0]:
            # Sync tools can run concurrently. Recheck under a per-window
            # lock so a shallow replay cannot evict a deeper one in flight.
            with self._top_lock:
                cached = self._top
                if cached is None or depth > cached[0]:
                    frame = self.replay.top_of_book(depth=depth)
                    self._top = depth, frame
                    return frame
        levels, frame = cached
        if depth == levels:
            return frame
        extra = {
            f"{side}_{field}_{i}"
            for side in ("bid", "ask")
            for field in ("px", "sz")
            for i in range(depth, levels)
        }
        return frame[[name for name in frame.columns if name not in extra]]

    @property
    def blocks(self) -> int:
        return self.report["blocks"]


def _iso(ts_ns: int | None) -> str | None:
    if ts_ns is None:
        return None
    # Floating seconds can advance a sub-millisecond event into the next block time.
    seconds, nanos = divmod(ts_ns, 1_000_000_000)
    t = datetime.fromtimestamp(seconds, tz=timezone.utc).replace(microsecond=nanos // 1_000)
    return t.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def _resolve(path: str) -> Path:
    p = Path(os.path.expanduser(path))
    if not p.is_absolute():
        p = Path(os.environ.get("HYPERGHOST_DATA", ".")) / p
    # The supplied filename determines all three siblings, even when one
    # file is a symlink into another Oxford window.
    return p.parent.resolve() / p.name


class Store:
    """Loaded windows, keyed by an id the tools pass around."""

    def __init__(self) -> None:
        self._windows: dict[str, Window] = {}
        self._by_stem: dict[tuple[Path, str], tuple[tuple, str]] = {}
        self._issued: set[str] = set()
        self._load_lock = Lock()

    @staticmethod
    def _version(paths: dict[str, Path]) -> tuple:
        # Follow each stream's symlink. Detect replacements and in-place
        # writes without rereading gigabytes of unchanged compressed data.
        try:
            stats = (path.stat() for path in paths.values())
            return tuple((s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns) for s in stats)
        except OSError as exc:
            raise Refused(f"cannot inspect window files: {exc}") from None

    def get(self, window: str) -> Window:
        try:
            return self._windows[window]
        except KeyError:
            if window in self._issued:
                raise Refused(f"window {window!r} expired after refresh, call load_window again") from None
            raise Refused(f"no window {window!r}; call load_window first") from None

    def load(self, stem: str, coin: str | None = None) -> dict[str, Any]:
        """Load and reconcile one Oxford window, or refuse.

        ``stem="fixture"`` loads the three-minute BTC fixture that ships
        inside the hyperghost package.
        """
        # Sync MCP calls may run on separate threads. Only publish once
        # for a given version and never reuse a retired window id.
        with self._load_lock:
            return self._load(stem, coin)

    def _load(self, stem: str, coin: str | None) -> dict[str, Any]:
        if stem == "fixture":
            fixture_paths = getattr(hyperghost, "fixture_paths", None)
            if fixture_paths is None:
                raise Refused("this hyperghost has no bundled fixture; upgrade it, or give a stem")
            stem = fixture_paths()[0]
        base = _resolve(stem)
        for suffix in SUFFIXES.values():
            if base.name.endswith(suffix):
                prefix = base.name[: -len(suffix)]
                if not prefix:
                    raise Refused("the stream filename must include a window stem")
                base = base.with_name(prefix)
                break
        paths = {k: base.with_name(base.name + s) for k, s in SUFFIXES.items()}
        missing = [p.name for p in paths.values() if not p.is_file()]
        if missing:
            raise Refused(
                "missing files: " + ", ".join(missing) + ". A window is three files "
                "named <stem>_book_diffs.jsonl.gz, <stem>_order_statuses.bin.gz and "
                "<stem>_trades.jsonl.gz, as scripts/extract_oxford_fixture.py writes them"
            )
        coin = (coin or base.name.split("_", 1)[0]).upper()
        key = (base, coin)
        version = self._version(paths)
        cached = self._by_stem.get(key)
        if cached is not None and cached[0] == version:
            return self.summary(self._windows[cached[1]])
        try:
            replay = hyperghost.OxfordReplay(paths["diffs"], paths["statuses"], paths["trades"], coin=coin)
        except (RuntimeError, ValueError, OSError) as e:
            # The library reconciles on load; a failure means unverified data,
            # and nothing is served from it.
            raise Refused(f"refused: {base.name} did not reconcile, so nothing from it is served ({e})") from None
        if self._version(paths) != version:
            raise Refused("window files changed during reconciliation, retry with stable inputs")
        wid = base.name.lower()
        if not wid.startswith(coin.lower() + "_"):
            wid = f"{wid}-{coin.lower()}"
        # A real filename may already use the generated suffix.
        prefix, suffix = wid, len(self._issued)
        while wid in self._issued:
            wid = f"{prefix}-{suffix}"
            suffix += 1
        w = Window(wid, coin, base.name, replay, replay.report)
        result = self.summary(w)
        self._windows[wid] = w
        self._issued.add(wid)
        self._by_stem[key] = version, wid
        if cached is not None:
            # Keep just the current replay per stem and coin. Retire the
            # old id only after the replacement reconciles successfully.
            del self._windows[cached[1]]
        return result

    def summary(self, w: Window) -> dict[str, Any]:
        top = w.top(1)
        return {
            "window": w.id,
            "coin": w.coin,
            "stem": w.stem,
            "verified": True,
            "blocks": w.blocks,
            "first_block_time": _iso(top["ts_ns"][0]) if top.height else None,
            "last_block_time": _iso(top["ts_ns"][-1]) if top.height else None,
            "reconciliation": w.report,
            "note": "Every block passed the book invariants and every event matched its order status and trade. "
            "'block' is a running count inside this window, not a chain height.",
        }

    def book(self, window: str, start_block: int = 0, n_blocks: int = 20, depth: int = 1) -> dict[str, Any]:
        w = self.get(window)
        if not 1 <= depth <= MAX_DEPTH:
            raise Refused(f"depth must be 1 to {MAX_DEPTH}")
        if not 0 <= start_block < w.blocks:
            raise Refused(f"start_block must be 0 to {w.blocks - 1}")
        n = max(1, min(n_blocks, MAX_BOOK_ROWS))
        rows = w.top(depth).slice(start_block, n)
        out = []
        for r in rows.iter_rows(named=True):
            row: dict[str, Any] = {
                "block": r["block"],
                "time": _iso(r["ts_ns"]),
                "events": {k[2:]: r[k] for k in ("n_lead", "n_maker", "n_cancel", "n_taker")},
                "resting_orders": r["resting"],
            }
            for side in ("bid", "ask"):
                row[side + "s"] = [
                    [r[f"{side}_px_{i}"], r[f"{side}_sz_{i}"]]
                    for i in range(depth)
                    if r.get(f"{side}_px_{i}") is not None
                ]
            out.append(row)
        return {"window": w.id, "blocks": out, "truncated": start_block + n < w.blocks and n_blocks > n}

    def run_order(
        self,
        window: str,
        side: str,
        size: float,
        price: float | None = None,
        tif: str = "alo",
        after_block: int = 0,
        latency: int = 1,
        cancel_after_blocks: int | None = None,
        cancel_timing: str = "before_takers",
        maker_fee: float = 0.0,
        taker_fee: float = 0.0,
        impact: bool = False,
        *,
        _trajectory_limit: int | None = None,
    ) -> tuple[Window, _OneOrder, hyperghost.Simulation]:
        w = self.get(window)
        if side not in ("bid", "ask"):
            raise Refused("side must be 'bid' or 'ask'")
        if tif not in ("alo", "gtc", "ioc"):
            raise Refused("tif must be 'alo', 'gtc' or 'ioc'")
        if latency < 1:
            raise Refused("latency is in blocks and must be at least 1")
        if not 0 <= after_block < w.blocks - latency:
            raise Refused(f"after_block must be 0 to {w.blocks - latency - 1} so the order goes live inside the window")
        if cancel_after_blocks is not None and cancel_after_blocks < 1:
            raise Refused("cancel_after_blocks must be at least 1")
        s = _OneOrder(side, price, size, tif, after_block, cancel_after_blocks)
        s.trajectory_limit = _trajectory_limit
        try:
            sim = w.replay.simulate(
                s,
                latency=latency,
                cancel_timing=cancel_timing,
                maker_fee=maker_fee,
                taker_fee=taker_fee,
                impact=impact,
            )
        except (ValueError, RuntimeError) as e:
            raise Refused(str(e)) from None
        if s.error:
            raise Refused(s.error)
        s.inputs = {
            "hyperghost_version": hyperghost.__version__,
            "coin": w.coin,
            "stem": w.stem,
            "side": side,
            "size": size,
            "price": price,
            "tif": tif,
            "after_block": after_block,
            "latency": latency,
            "cancel_after_blocks": cancel_after_blocks,
            "cancel_timing": cancel_timing,
            "maker_fee": maker_fee,
            "taker_fee": taker_fee,
            "impact": impact,
        }
        return w, s, sim

    def simulate_order(self, window: str, **kw: Any) -> dict[str, Any]:
        w, s, sim = self.run_order(window, _trajectory_limit=1, **kw)
        order = sim.orders.row(0, named=True)
        fills = [
            {
                "block": f["block"],
                "time": _iso(f["ts_ns"]),
                "price": f["px"],
                "size": f["sz"],
                "liquidity": f["liquidity"],
            }
            for f in sim.fills.iter_rows(named=True)
        ]
        q = s.trajectory
        return {
            "window": w.id,
            "inputs": s.inputs,
            "order": {
                "side": order["side"],
                "price": order["px"],
                "size": order["sz"],
                "tif": order["tif"],
                "decided_after_block": s.after_block,
                "live_block": order["live_block"],
                "status": order["status"],
                "filled": order["filled"],
            },
            "book_at_decision": s.decision,
            "queue": {
                "ahead_at_first_close": q[0]["ahead"] if q else None,
                "first_close_block": q[0]["block"] if q else None,
                "ahead_at_entry": q[0]["ahead"] if q else None,  # Legacy alias.
                "blocks_resting": s.blocks_resting,
                "ahead_min": s.ahead_min,
                "note": "Size ahead at the first block close with the order still resting. "
                        "ahead_at_entry is a legacy alias for ahead_at_first_close. Both are null "
                        "if the order never rests at a close. A lower bound due to invisible orders.",
            },
            "fills": fills,
            "pnl": sim.pnl,
            "anomalies": sim.anomalies,
            "caveats": CAVEATS,
        }

    def queue_position(self, window: str, horizon_blocks: int = 50, **kw: Any) -> dict[str, Any]:
        h = max(1, min(horizon_blocks, MAX_HORIZON))
        w, s, sim = self.run_order(window, _trajectory_limit=h, **kw)
        order = sim.orders.row(0, named=True)
        return {
            "window": w.id,
            "inputs": s.inputs,
            "order": {
                "side": order["side"],
                "price": order["px"],
                "size": order["sz"],
                "live_block": order["live_block"],
                "final_status": order["status"],
                "filled": order["filled"],
            },
            "trajectory": s.trajectory,
            "truncated": s.blocks_resting > h,
            "note": "One row per block the order rests: size ahead of it at its price and its size left. "
            "Ahead is a lower bound (invisible queue).",
            "caveats": CAVEATS,
        }


class _OneOrder(hyperghost.Strategy):
    """Place one order after a given block, follow it, cancel it if asked."""

    def __init__(
        self,
        side: str,
        price: float | None,
        size: float,
        tif: str,
        after_block: int,
        cancel_after_blocks: int | None,
    ) -> None:
        self.side, self.price, self.size, self.tif = side, price, size, tif
        self.after_block = after_block
        self.cancel_after = cancel_after_blocks
        self.id: int | None = None
        self.error: str | None = None
        self.inputs: dict[str, Any] = {}
        self.decision: dict[str, Any] = {}
        self.trajectory: list[dict[str, Any]] = []
        self.trajectory_limit: int | None = None
        self.blocks_resting = 0
        self.ahead_min: float | None = None
        self.done = False
        self.canceled = False

    def on_block(self, ctx: hyperghost.Context) -> None:
        if self.done or self.error:
            return
        if self.id is None:
            if ctx.block != self.after_block:
                return
            self.decision = {
                "best_bid": ctx.best_bid,
                "bid_size": ctx.bid_size,
                "best_ask": ctx.best_ask,
                "ask_size": ctx.ask_size,
            }
            px = self.price
            if px is None:
                px = ctx.best_bid if self.side == "bid" else ctx.best_ask
                if px is None:
                    self.error = f"no {self.side} level after block {ctx.block} to join; give a price"
                    return
            try:
                self.id = ctx.submit(self.side, px, self.size, self.tif)
            except ValueError as e:
                self.error = str(e)
            return
        status = ctx.open.get(self.id)
        if status is None:
            self.done = True
            return
        r = ctx.resting.get(self.id)
        if r is not None:
            self.blocks_resting += 1
            if self.ahead_min is None or r[3] < self.ahead_min:
                self.ahead_min = r[3]
            if self.trajectory_limit is None or len(self.trajectory) < self.trajectory_limit:
                self.trajectory.append({"block": ctx.block, "ahead": r[3], "remaining": r[2]})
        if self.cancel_after is not None and not self.canceled and ctx.block >= self.after_block + self.cancel_after:
            ctx.cancel(self.id)
            self.canceled = True
