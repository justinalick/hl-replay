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
    top = r.top_of_book(depth=5)   # one row per batch, top five levels
"""

from __future__ import annotations

from collections.abc import Iterator
from os import PathLike

import polars as pl

from ._hl_replay import load_oxford

__all__ = ["OxfordReplay"]
__version__ = "0.1.1"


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
        ``remove_reason`` (fill, cancel), and ``class`` (maker, cancel,
        taker: the action's place in Hyperliquid's in-batch sort).
        """
        return pl.DataFrame(self._session.events())

    def batches(self, depth: int = 1, chunk_batches: int = 10_000) -> Iterator[pl.DataFrame]:
        """Replay batch by batch, yielding frames of up to ``chunk_batches`` rows.

        One row per batch: ``batch``, ``ts_ns``, event counts per phase,
        ``resting`` orders, and ``bid_px_i``, ``bid_sz_i``, ``ask_px_i``,
        ``ask_sz_i`` for the top ``depth`` levels after the batch.
        """
        for cols in self._session.replay(depth, chunk_batches):
            yield pl.DataFrame(cols)

    def top_of_book(self, depth: int = 1) -> pl.DataFrame:
        """All batches from :meth:`batches` in one frame."""
        return pl.concat(list(self.batches(depth)))
