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

from ._hl_replay import load_oxford

__all__ = ["OxfordReplay"]
__version__ = "0.2.0"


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

    def top_of_book(self, depth: int = 1) -> pl.DataFrame:
        """All blocks from :meth:`blocks` in one frame."""
        return pl.concat(list(self.blocks(depth)))
