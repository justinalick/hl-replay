"""Replay the Oxford L4 Hyperliquid dataset into Polars DataFrames.

Example::

    import hl_replay

    r = hl_replay.OxfordReplay(
        "btc_20251201_00_book_diffs.jsonl.gz",
        "btc_20251201_00_order_statuses.bin.gz",
        "btc_20251201_00_trades.jsonl.gz",
        coin="BTC",
    )
    events = r.events()            # one row per book event
    top = r.top_of_book(depth=5)   # one row per block, top five levels
"""

from __future__ import annotations

from collections.abc import Iterator
from os import PathLike

import polars as pl

from ._hl_replay import Context, load_oxford

__all__ = ["Context", "OxfordReplay", "Simulation", "Strategy"]
__version__ = "0.3.0"


class Strategy:
    """Base class for a strategy run by :meth:`OxfordReplay.simulate`.

    Override :meth:`on_block`, and :meth:`on_start` to act before the first
    block. Both get a :class:`Context` with the book's top level, the fills
    since the last call, the open orders (``open``, with their status) and
    the resting ones (``resting``: side, price, size left and size ahead in
    the queue), and act through its
    ``submit``, ``cancel`` and ``modify`` methods. Every action takes effect
    ``latency`` blocks later, so a strategy never acts inside the block it
    reacted to.
    """

    def on_start(self, ctx: Context) -> None:
        """Called once, before the first block, on the seeded book."""

    def on_block(self, ctx: Context) -> None:
        """Called after every block."""


class Simulation:
    """Result of :meth:`OxfordReplay.simulate`.

    ``fills`` and ``orders`` are Polars frames; ``pnl`` holds ``position``
    (coins), ``cash``, ``mark`` (the mid at the end), ``inventory``,
    ``gross``, ``fees``, ``net``, ``maker_notional``, ``taker_notional`` and
    ``fills``, in quote currency. ``gross``, ``net`` and ``inventory`` are
    None when a position is open and the book has no mid. ``anomalies``
    counts trades the queue model could not explain (0 under strict FIFO).
    """

    def __init__(self, raw: dict) -> None:
        self.fills = pl.DataFrame(raw["fills"])
        self.orders = pl.DataFrame(raw["orders"])
        self.pnl: dict = dict(raw["pnl"])
        self.anomalies: int = raw["anomalies"]
        self.blocks: int = raw["blocks"]


class OxfordReplay:
    """One coin's Oxford L4 window, reconciled on load.

    The three files are the dataset's book diffs, order statuses and
    trades for the same time window. Loading fails with ``RuntimeError``
    if they do not reconcile (book invariants at every block, every event
    against its order status, every fill against its trade), so every
    frame this class returns comes from a verified replay.
    """

    def __init__(
        self,
        diffs: str | PathLike[str],
        statuses: str | PathLike[str],
        trades: str | PathLike[str],
        coin: str = "BTC",
    ) -> None:
        self._session = load_oxford(diffs, statuses, trades, coin)

    @property
    def report(self) -> dict[str, int]:
        """Reconciliation counts."""
        return dict(self._session.report())

    def events(self) -> pl.DataFrame:
        """Every joined book event in stream order.

        Columns: ``ts_ns``, ``seq``, ``oid``, ``side``, ``px``, ``kind``
        (add, fill, resize, remove), ``size_before``, ``size_after``,
        ``remove_reason`` (fill, cancel, system_cancel), and ``class`` (lead,
        maker, cancel, taker: where the event runs inside its block; lead
        events are the exchange's own, such as TWAP slices, and a modify
        carries the class of the order it places).
        """
        return pl.DataFrame(self._session.events())

    def blocks(self, depth: int = 1, chunk_blocks: int = 10_000) -> Iterator[pl.DataFrame]:
        """Replay block by block, yielding frames of up to ``chunk_blocks`` rows.

        One row per block that touches the coin: ``block`` (a running
        count, not a block height), ``ts_ns``, ``batches`` (sorted runs
        inside the block, almost always 1), event counts per class
        (``n_lead``, ``n_maker``, ``n_cancel``, ``n_taker``), ``resting``
        orders, and ``bid_px_i``, ``bid_sz_i``, ``ask_px_i``, ``ask_sz_i``
        for the top ``depth`` levels after the block.
        """
        for cols in self._session.replay(depth, chunk_blocks):
            yield pl.DataFrame(cols)

    def simulate(
        self,
        strategy: Strategy,
        latency: int = 1,
        cancel_timing: str = "before_takers",
        maker_fee: float = 0.0,
        taker_fee: float = 0.0,
        impact: bool = False,
    ) -> Simulation:
        """Run ``strategy`` over the replay with hypothetical orders.

        ``latency`` is in blocks (at least 1). ``cancel_timing`` is
        ``"before_takers"`` (Hyperliquid's rule) or ``"after_takers"`` (the
        counterfactual). Fees are fractions of notional, so ``0.00015`` is
        1.5 bp; a negative maker fee is a rebate. By default hypothetical
        orders never change the historical book. ``impact=True`` turns on
        market-impact mode (DESIGN.md section 7): hypothetical takers take
        size from the orders they hit, and hypothetical resting orders take
        each lot of historical flow once, in price-time priority. First
        order only: nobody reacts to the hypothetical orders.
        """
        raw = self._session.simulate(strategy, latency, cancel_timing, maker_fee, taker_fee, impact)
        return Simulation(raw)

    def top_of_book(self, depth: int = 1) -> pl.DataFrame:
        """All blocks from :meth:`blocks` in one frame."""
        return pl.concat(list(self.blocks(depth)))
