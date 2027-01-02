"""Replay Hyperliquid's L4 order book into Polars DataFrames, and simulate
hypothetical orders against it: would my order have filled, when, and what
was ahead of it?

Two sources: your own node's files (:class:`NodeReplay`, current rules,
priority placements included) and two public L4 datasets, July 2026 and
Oxford's December 2025 (:class:`OxfordReplay`; ``hyperghost.data`` fetches
them). Both classes ship a small fixture::

    import hyperghost

    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    events = r.events()            # one row per book event
    top = r.top_of_book(depth=5)   # one row per block, top five levels
"""

from __future__ import annotations

from collections.abc import Iterable, Iterator
from operator import index
from os import PathLike, fsdecode
import sys
import tempfile
from pathlib import Path

import polars as pl

from ._hyperghost import Context, check_json, export_hftbacktest_node, load_node, load_oxford, node_dir_files, node_dir_segments
from ._hyperghost import oids_in_export
from ._hyperghost import order_latency_json as _order_latency_json
from ._hyperghost import simulate_segments as _simulate_segments
from ._hyperghost import archive_files, archive_segments, extract_json
from ._hyperghost import Markets
from ._hyperghost import NativeDemo as _NativeDemo
from ._hyperghost import NativeLive as _NativeLive
from ._hyperghost import AloRates, read_replica as _read_replica

from .execution import cost, review, benchmark, request as _cost_request
from .delays import Delays, split as _split_latency
from .caveats import PRIORITY_FEES_LIVE_NS as _PRIORITY_FEES_LIVE_NS, caveats as _caveats

__all__ = [
    "cost", "review", "benchmark",
    "AloRates",
    "Context",
    "Delays",
    "Live",
    "LiveDemo",
    "Markets",
    "NodeReplay",
    "OwnOrders",
    "OxfordReplay",
    "Simulation",
    "Strategy",
    "check",
    "simulate_segments",
    "export_hftbacktest",
    "extract",
    "fixture_paths",
    "node_fixture_dir",
    "node_fixture_paths",
    "order_latency",
    "read_replica",
]
__version__ = "0.15.0"


def __getattr__(name: str):
    """Load ``hyperghost.data`` (public data coverage and ``fetch_oxford``) on
    first use, so ``import hyperghost`` needs none of its imports."""
    if name == "data":
        import importlib

        return importlib.import_module(".data", __name__)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")

_FIXTURE = Path(__file__).parent / "fixture"

# A table shorter than this is built from lists, one Python object per value.
# Unpacking bytes costs most of a millisecond before the first row and the
# lists a tenth of that. The bytes catch up between four and eight thousand
# rows without NumPy, and between one and four thousand with it. One limit
# above both leaves every shorter table exactly as fast as it was.
_RAW_ROWS = 8192
# This many rows are worth importing NumPy for, in one table or in the
# chunks of one recording: NumPy takes about 0.06 s to import, and without
# it a million rows cost about 0.15 s more.
_NUMPY_ROWS = 500_000
_numpy_failed = False


def _numpy(rows: int):
    """NumPy for ``rows`` rows of tables, or ``None`` for the plain route.

    NumPy turns a column's raw bytes into a column without visiting each
    value. The plain route needs nothing but Polars and makes a Python
    number for every value, at about three times the cost. NumPy is used
    when the program has already imported it, and imported here only for
    rows enough to repay the import: never by ``import hyperghost``, and
    not for a table of a few thousand rows.
    """
    global _numpy_failed
    np = sys.modules.get("numpy")
    if np is None and rows >= _NUMPY_ROWS and not _numpy_failed:
        try:
            import numpy as np
        except Exception:  # not installed, or broken: the plain route needs neither
            _numpy_failed = True
    return np


def _column(raw: bytes, code: str, dtype, np) -> pl.Series:
    """A column from its values' raw bytes in this machine's byte order.
    ``code`` is the value type, spelled as ``struct`` and NumPy both do."""
    values = memoryview(raw).cast(code) if np is None else np.frombuffer(raw, dtype=code)
    return pl.Series("", values, dtype=dtype)


def _events_table(session, offset: int = 0, limit: int | None = None,
                  overrides: dict | None = None) -> pl.DataFrame:
    """Events ``offset`` to ``offset + limit`` of a session as a frame.

    For a long table the extension hands each column over as raw bytes, so
    that no Python object is made per value. The frame is the one
    ``pl.DataFrame`` builds from the lists of ``session.events``, column
    types included: a column with no value in it has type ``Null`` unless
    ``overrides`` names another.
    """
    overrides = overrides or {}
    raw = session.events_raw(offset, limit, _RAW_ROWS)
    if raw is None:  # a short table, or one the bytes cannot carry
        return pl.DataFrame(session.events(offset, limit), schema_overrides=overrides)
    rows, columns = raw
    np = _numpy(rows)
    out, worked_out = {}, []
    for name, kind, words, data in columns:
        out[name] = None
        if data is None:  # no row has a value
            continue
        if kind == "code":  # an index into the words; their count where there is no value
            words = pl.lit(pl.Series("", [*words, None], dtype=pl.String))
            codes = pl.lit(_column(data, "B", pl.UInt8, np)).cast(pl.UInt32)
            worked_out.append(words.gather(codes).alias(name))
        elif kind == "int":
            out[name] = _column(data, "q", pl.Int64, np)
        elif kind == "int_or_none":  # -1 where there is no value
            col = pl.lit(_column(data, "q", pl.Int64, np))
            worked_out.append(pl.when(col >= 0).then(col).alias(name))
        elif kind == "float":
            out[name] = _column(data, "d", pl.Float64, np)
        else:  # float_or_none: NaN where there is no value
            col = pl.lit(_column(data, "d", pl.Float64, np))
            worked_out.append(pl.when(col.is_not_nan()).then(col).alias(name))
    # One query for the columns that take work, so that Polars does them
    # side by side.
    for col in pl.select(worked_out).get_columns():
        out[col.name] = col
    for name, col in out.items():
        want = overrides.get(name)
        if col is None or (want is None and col.null_count() == rows):
            out[name] = pl.Series("", [None], dtype=want or pl.Null).new_from_index(0, rows)
        elif want is not None:
            out[name] = col.cast(want)
    return pl.DataFrame(out)


def _level_types(depth):
    """Keep an absent price or size numeric even in an entirely empty column."""
    return {f"{side}_{field}_{i}": pl.Float64
            for side in ("bid", "ask") for i in range(depth) for field in ("px", "sz")}


class Live:
    """A verified L4 book from a running node, kept up to date as the node
    writes its ``--batch-by-block`` files (see ``docs/live.md``).

    ``markets`` maps coin to ``szDecimals``, e.g. ``{"SOL": 2,
    "xyz:GOLD": 4}``. ``checkpoints`` is a directory of L4 checkpoints named
    by height (``hl-node compute-l4-snapshots`` output, or info-server
    snapshots: give ``info_server="127.0.0.1:3001"`` to have them taken
    every ``snapshot_every_s``). Books are served only while seeded from a
    checkpoint and read with no gap or conflicting copy since; between
    checkpoints, ``health()["blocks_since_verified"]`` counts the blocks not
    yet confirmed against the exchange's state.

    ::

        live = hyperghost.Live("~/hl/data", "~/hl/l4", {"SOL": 2})
        for u in live.updates(seconds=60):
            print(u["block"], live.l2("SOL", 1))

    To place hypothetical orders that pay for priority (``place(...,
    rate_bps=)``), give ``replica_cmds``, the node's own
    ``~/hl/data/replica_cmds`` (it must run with ``--replica-cmds-style
    actions-and-responses``), and ``asset_ids`` for markets other than BTC,
    ETH and SOL. For IOC orders ``hype_px``, the price of HYPE, is enough
    (keep it current with ``set_hype_px``).

    The hypothetical orders resting in one market share its trades, each
    traded lot filling at most one of them, as in
    :meth:`NodeReplay.simulate`; ``flow="per_order"`` fills each on its own.
    """

    def __init__(
        self,
        root: str | PathLike[str],
        checkpoints: str | PathLike[str],
        markets: dict[str, int],
        statuses: bool | None = None,
        info_server: str | None = None,
        snapshot_every_s: float = 600.0,
        max_unverified: int = 30_000,
        stall_s: float = 5.0,
        watch: bool = True,
        keep_snapshots: bool = False,
        *,
        replica_cmds: str | PathLike[str] | None = None,
        asset_ids: dict[str, int] | None = None,
        hype_px: float | None = None,
        flow: str = "shared",
    ) -> None:
        assets = {"BTC": 0, "ETH": 1, "SOL": 5} | (asset_ids or {})
        if replica_cmds is not None and (missing := [c for c in markets if c not in assets]):
            raise ValueError(f"replica_cmds needs asset_ids for {', '.join(missing)}")
        self._n = _NativeLive(
            str(Path(root).expanduser()),
            str(Path(checkpoints).expanduser()),
            list(markets.items()),
            statuses,
            info_server,
            snapshot_every_s,
            max_unverified,
            stall_s,
            watch,
            keep_snapshots,
            None if replica_cmds is None else str(Path(replica_cmds).expanduser()),
            [] if replica_cmds is None else [assets[c] for c in markets],
            hype_px,
            flow,
        )

    def poll(self) -> dict:
        """Read what is new without waiting: ``{"blocks", "notes"}``."""
        blocks, notes = self._n.poll()
        return {"blocks": blocks, "notes": notes}

    def poll_block(self, depth: int = 20, *, include_l4: bool = True) -> dict:
        """Read at most one complete block, including empty blocks.

        A non-null block includes block_time_ns and markets[coin] with l2,
        l4 and executions. With include_l4=False the l4 key is omitted, while
        every execution and the aggregate levels are still delivered.
        Use these captured rows during catch-up because
        head() and l4() can already reflect a later block. A null block can
        carry health or checkpoint transitions. Use a dedicated Live reader.
        """
        return self._n.poll_block(depth, include_l4)

    def block_updates(
        self, depth: int = 20, seconds: float | None = None, *, include_l4: bool = True
    ) -> Iterator[dict]:
        """Yield every served block and control notifications, in order.

        Executions contain maker_oid, seq, px, sz and aggressor side B/A.
        Pass include_l4=False to omit per-order queues from each market.
        Depth bounds the queues, never the executions. A reset invalidates
        previous state before applying the returned block, if present.
        """
        import time

        end = None if seconds is None else time.monotonic() + seconds
        while end is None or time.monotonic() < end:
            u = self.poll_block(depth, include_l4=include_l4)
            if u["block"] is not None or u["notes"]:
                yield u
            elif not u["blocks"]:
                self.wait(0.1 if end is None else max(0.0, min(0.1, end - time.monotonic())))

    def updates(self, seconds: float | None = None, every_ms: float = 0.0, idle_ms: float = 2.0) -> Iterator[dict]:
        """Poll until ``seconds`` pass (or forever) and yield, at most every
        ``every_ms``, ``{"block", "block_time_ns", "blocks", "notes",
        "health"}`` whenever blocks were applied or something was noted.
        With nothing new it waits for the node to write (``wait``), or,
        when not watching, sleeps ``idle_ms``."""
        import time

        end = None if seconds is None else time.monotonic() + seconds
        last = 0.0
        blocks, notes = 0, []
        while end is None or time.monotonic() < end:
            b, n = self._n.poll()
            blocks += b
            notes += n
            now = time.monotonic()
            if (blocks or notes) and (now - last) * 1000 >= every_ms:
                last = now
                head = self._n.head()
                yield {
                    "block": None if head is None else head[0],
                    "block_time_ns": None if head is None else head[1],
                    "blocks": blocks,
                    "notes": notes,
                    "health": self._n.health(),
                }
                blocks, notes = 0, []
            elif not b and not n:
                left = 0.1 if end is None else max(0.0, end - time.monotonic())
                if self._n.watching():
                    self._n.wait(min(0.1, left))
                else:
                    time.sleep(min(idle_ms / 1000, left))

    def wait(self, timeout_s: float = 0.1) -> bool:
        """Wait up to ``timeout_s`` for the node to write (at most 100 ms
        while watching, the poll interval otherwise); True if woken by a
        change. Use between ``poll`` calls in your own loop."""
        return self._n.wait(timeout_s)

    def watching(self) -> bool:
        """True when the node's directories are watched for changes
        (inotify on Linux); False when polling (``watch=False``, or the
        watch failed: see ``watch_error``)."""
        return self._n.watching()

    def watch_error(self) -> str | None:
        """Why the directory watch could not be set up, if it could not."""
        return self._n.watch_error()

    def health(self) -> dict:
        """``serving``, ``verified_at`` and ``blocks_since_verified``, or
        ``reason`` and ``need`` (the lowest checkpoint height that can seed
        the book again)."""
        return self._n.health()

    def head(self) -> tuple[int, int] | None:
        """(block, block time ns) of the last block read."""
        return self._n.head()

    def l2(self, coin: str, depth: int = 5) -> list[tuple[str, float, float, int]] | None:
        """(side, px, sz, orders), bids then asks, best first; None when not
        serving."""
        return self._n.l2(coin, depth)

    def l4(self, coin: str) -> list[tuple[str, float, int, float]] | None:
        """Every resting order as (side, px, oid, sz), best level first and
        queue order within a level; None when not serving."""
        return self._n.l4(coin)

    def queue_ahead(self, coin: str, oid: int) -> float | None:
        """Size resting ahead of your order ``oid`` at its level."""
        return self._n.queue_ahead(coin, oid)

    def watch_cloid(self, cloid: str) -> None:
        """Follow a client order id; needs the node's order statuses."""
        self._n.watch_cloid(cloid)

    def cloid_oid(self, cloid: str) -> int | None:
        """The oid of a followed cloid, once the node shows it open."""
        return self._n.cloid_oid(cloid)

    def place(
        self, coin: str, side: str, px: float, sz: float, latency: int = 1, tif: str = "alo",
        rate_bps: float = 0.0,
    ) -> int:
        """Place a hypothetical order that arrives
        ``latency`` chain blocks from now (the offline simulator counts
        only blocks that touch the coin), sorted into that block as the
        simulator sorts it; returns an id for ``virtual_order``. ``tif``:
        ``"alo"`` (post-only: rejected if it would cross, else rests at the
        back of its level), ``"gtc"`` (takes what crosses from the book,
        rests the rest) or ``"ioc"`` (takes what crosses, the rest
        expires). Taking does not change the real book (no impact).

        ``rate_bps`` is what it pays for priority, as in ``simulate``: on
        its resting notional for ``"alo"`` (needs ``replica_cmds``), on
        what it fills for ``"ioc"``; ``"gtc"`` can't pay."""
        return self._n.place(coin, side, px, sz, latency, tif, _rate_units("rate_bps", rate_bps))

    def set_hype_px(self, px: float | None) -> None:
        """The price of HYPE in USDC, which turns the fees real takers paid
        into rates. None: unknown, so they rank ahead of a paying order."""
        self._n.set_hype_px(px)

    def priority_error(self) -> str | None:
        """Why ``replica_cmds`` can no longer be read, if it can't."""
        return self._n.priority_error()

    def virtual_order(self, id: int, *, maker_start=0, taker_start=0) -> dict:
        """``state`` (pending, resting, filled, expired, dropped),
        ``reason`` (for dropped), ``ahead`` (while resting), ``remaining``,
        ``fills`` while resting as (block, size), ``taker_fills`` on
        arrival as (block, price, size), ``priority_fee`` in USDC,
        ``priority_jumped`` and ``priority_passed`` (as in
        ``Simulation.orders``), and ``rates_missing``, the blocks whose
        rates came too late to place it by. Optional offsets skip prior
        maker and taker executions independently."""
        return self._n.virtual_order(id, maker_start, taker_start)

    def stats(self) -> dict:
        """Blocks, events, latency (node write to book) and per-block cost
        quantiles in ns. For each timing below, _count, _ns_sum and
        _ns_max cover the reader lifetime. The maximum is None until a
        sample arrives. poll counts every native poll, even idle calls.
        delivery covers native calls returning a block. python_delivery
        includes construction of the Python frame, while write_to_delivery
        starts at the last node write of a fresh block and ends at native
        delivery. Waits and strategy code are outside the call timers.
        """
        return self._n.stats()


def check(
    path: str | PathLike, checkpoints: str | PathLike | None = None, *, clocks: bool = False
) -> dict:
    """Check a node's output before replaying it; same report as
    ``hyperghost check --json``.

    Reads every by-block file under ``path`` (book diffs, fills, order
    statuses; plain, ``.gz`` or ``.zst``) and the checkpoints whose file
    names carry their height. Returns per stream and file the first and
    last block, missing blocks, rewinds, repeats, conflicting copies and
    malformed lines, and ``windows``: block ranges present in every
    stream, with no conflicting copy, starting right after a checkpoint.
    ``problems == 0`` means clean. ``checkpoints`` is a directory of L4
    checkpoints named by height, if they are kept apart from ``path``.
    Set ``clocks=True`` to report invalid times, ties and reversals in raw
    adjacent block headers separately from coverage. See ``docs/check.md``.
    """
    import json

    cks = None if checkpoints is None else _home(checkpoints)
    return json.loads(check_json(_home(path), cks, clocks=clocks))


def export_hftbacktest(
    data_dir: str | PathLike[str],
    checkpoints_dir: str | PathLike[str],
    markets: dict[str, int],
    out_dir: str | PathLike[str] = ".",
    from_block: int | None = None,
    to_block: int | None = None,
    feed_latency_ns: int = 0,
) -> dict[str, dict]:
    """Export your node's data to hftbacktest, one ``.npy`` per market;
    same as ``hyperghost export hftbacktest``.

    ``markets`` maps coin to ``szDecimals``, e.g. ``{"SOL": 2,
    "xyz:GOLD": 4}``. The range is read one checkpoint interval at a time,
    each verified against the node's checkpoint before it is written, so
    memory stays at one interval. Files are named after the coin
    (``xyz:GOLD`` -> ``xyz_GOLD.npy``). Returns, per coin, the file and
    the export report (see :meth:`NodeReplay.save_hftbacktest`). Existing files are replaced
    only after all feeds have been verified, written and flushed. Renames
    are atomic per file, so a later rename failure can leave a mixed set.
    Feed latency must be nonnegative.
    """
    out = Path(out_dir).expanduser()
    out.mkdir(parents=True, exist_ok=True)
    coins = list(markets)
    paths = [str(out / ("".join(c if c.isascii() and (c.isalnum() or c == "-") else "_" for c in coin) + ".npy"))
             for coin in coins]
    reports = export_hftbacktest_node(_home(data_dir), _home(checkpoints_dir), [(c, markets[c]) for c in coins], paths,
                                      from_block, to_block, feed_latency_ns)
    return {c: {"file": p, **r} for c, p, r in zip(coins, paths, reports)}


def extract(
    data: str | PathLike | list[str | PathLike] | None,
    out: str | PathLike,
    coins: list[str],
    from_block: int | None = None,
    to_block: int | None = None,
    checkpoints: str | PathLike | None = None,
    sz_decimals: dict[str, int] | None = None,
    diffs: list[str | PathLike] | None = None,
    fills: list[str | PathLike] | None = None,
    statuses: list[str | PathLike] | None = None,
    verify: bool = True,
) -> dict:
    """Keep only the coins and blocks you replay; same as ``hyperghost extract``.

    Reads node files once (``data``: a node data directory or any directory
    ``check`` reads, or files named in ``diffs``, ``fills`` and
    ``statuses``) and writes a new archive directory ``out``: the lines of
    every block from the checkpoint before ``from_block`` to the last
    checkpoint at or before ``to_block``, with other coins' events removed,
    gzip-compressed, one file per stream per checkpoint interval, and the
    checkpoints cut to ``coins``. With ``verify`` it then replays every coin
    through every interval and requires the book to equal each checkpoint
    exactly, which needs each coin's ``szDecimals`` (``sz_decimals``; BTC,
    ETH and SOL are built in). ``.parquet`` checkpoints (Hydromancer's
    ``l4_snapshots`` layout) in ``checkpoints`` are converted first.
    Returns the manifest. Open the archive with
    :meth:`NodeReplay.from_archive`. See ``docs/extract.md``.
    """
    import json

    data_list = [] if data is None else [_home(p) for p in _paths(data)]
    cks = None if checkpoints is None else Path(checkpoints).expanduser()
    with tempfile.TemporaryDirectory() as tmp:
        if cks is not None and cks.is_dir() and any(cks.rglob("*.parquet")):
            conv = Path(tmp) / "checkpoints"
            conv.mkdir()
            for p in sorted(cks.rglob("*.parquet")):
                _parquet_checkpoint_many(p, list(coins), conv)
            for p in cks.rglob("*"):
                if p.is_file() and p.suffix != ".parquet":
                    (conv / p.name).symlink_to(p.resolve())
            cks = conv
        text = extract_json(
            data_list, _home(out), list(coins), from_block, to_block,
            None if cks is None else str(cks), sz_decimals,
            None if diffs is None else [_home(p) for p in diffs],
            None if fills is None else [_home(p) for p in fills],
            None if statuses is None else [_home(p) for p in statuses],
            verify,
        )
    return json.loads(text)


def fixture_paths() -> tuple[str, str, str]:
    """Paths of the bundled fixture: book diffs, order statuses, trades.

    Three minutes of BTC from 2025-12-01 00:00 UTC, extracted from the
    Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff; Zenodo,
    doi:10.5281/zenodo.18184441) under CC BY 4.0. What was changed and
    how to reproduce it is in ``ATTRIBUTION.md`` next to the files. Pass
    the tuple straight to :class:`OxfordReplay`.
    """
    return (
        str(_FIXTURE / "btc_20251201_00_book_diffs.jsonl.gz"),
        str(_FIXTURE / "btc_20251201_00_order_statuses.bin.gz"),
        str(_FIXTURE / "btc_20251201_00_trades.jsonl.gz"),
    )


def node_fixture_dir(market: str = "SOL") -> str:
    """The directory of a bundled node fixture (``"SOL"`` or
    ``"xyz:GOLD"``, see :func:`node_fixture_paths`), e.g. for
    ``hyperghost live --demo``."""
    return str(Path(node_fixture_paths(market)["diffs"]).parent)


class LiveDemo:
    """A fake node for trying :class:`Live` without one: plays a recorded
    node fixture (by default the bundled one of ``market``) into a temporary
    directory as a node writes it, block by block at the recorded pace
    times ``speed``, stamping each line's ``local_time`` as it is written.
    The first checkpoint is there from the start and the closing one lands
    when its block is written. ``live`` follows it::

        with hyperghost.LiveDemo(speed=20) as demo:
            for u in demo.live.updates(seconds=30, every_ms=1000):
                print(u["block"], demo.live.l2("SOL", 1))

    ``market`` is ``"SOL"`` or ``"xyz:GOLD"``. The directory is removed by
    ``close()`` (or leaving the ``with`` block).
    """

    def __init__(
        self,
        speed: float = 1.0,
        market: str = "SOL",
        **live_options,
    ) -> None:
        sz = node_fixture_paths(market)["sz_decimals"]
        self._d = _NativeDemo(node_fixture_dir(market), speed)
        self.live = Live(self._d.root(), self._d.checkpoints(), {market: sz}, **live_options)

    @property
    def blocks(self) -> tuple[int, int]:
        """First and last block of the recording."""
        return self._d.blocks()

    def written(self) -> int:
        """Last block written so far."""
        return self._d.written()

    def finished(self) -> bool:
        """True once every block is written."""
        return self._d.finished()

    def close(self) -> None:
        """Stop writing and remove the directory."""
        self._d.close()

    def __enter__(self) -> "LiveDemo":
        return self

    def __exit__(self, *exc) -> None:
        self.close()


def node_fixture_paths(market: str = "SOL") -> dict:
    """Keyword arguments for :class:`NodeReplay` on a bundled node fixture.

    ``"SOL"`` (default): ten thousand mainnet blocks of SOL (2026-12-16
    19:16 to 19:28 UTC, blocks 1260150001 to 1260160000), diffs and fills.
    ``"xyz:GOLD"``: ten thousand blocks of a HIP-3 perp on the ``xyz`` dex
    (2026-12-17 03:43 to 03:54 UTC, blocks 1260580001 to 1260590000), with
    order statuses too. Both were recorded by our own non-validator node,
    with the two node checkpoints that bound them. Every user address is
    replaced by a pseudonym; the ``README.md`` next to the files says what
    else was changed. Use it as ``NodeReplay(**node_fixture_paths())``.
    """
    fixtures = {
        "SOL": ("node", "sol", 1_260_150_000, 1_260_160_000, 2, False),
        "xyz:GOLD": ("node_hip3", "xyzGOLD", 1_260_580_000, 1_260_590_000, 4, True),
    }
    if market not in fixtures:
        raise ValueError(f"no bundled node fixture for {market!r}: choose from {sorted(fixtures)}")
    sub, prefix, seed, end, sz_decimals, statuses = fixtures[market]
    d = _FIXTURE / sub
    base = f"{prefix}_{seed + 1}_{end}"
    out = {
        "diffs": str(d / f"{base}_node_raw_book_diffs.jsonl.gz"),
        "fills": str(d / f"{base}_node_fills.jsonl.gz"),
        "checkpoints": [
            str(d / f"{prefix}_{seed}_l4_checkpoint.json.gz"),
            str(d / f"{prefix}_{end}_l4_checkpoint.json.gz"),
        ],
        "coin": market,
        "sz_decimals": sz_decimals,
    }
    if statuses:
        out["statuses"] = str(d / f"{base}_node_order_statuses.jsonl.gz")
    return out


class Strategy:
    """Base class for a strategy run by ``simulate`` on a replay.

    Override :meth:`on_block`, and :meth:`on_start` to act before the first
    block. Both get a :class:`Context` with the book's top level, the fills
    since the last call, the open orders (``open``, with their status) and
    the resting ones (``resting``: side, price, size left and size ahead in
    the queue), and act through its
    ``submit``, ``cancel`` and ``modify`` methods. Every action takes effect
    ``latency`` blocks later, so a strategy never acts inside the block it
    reacted to.

    Queue actions on the callback thread while that call is running.
    They take effect after the call returns. A saved Context can be read
    or released on another thread. It still shows what its own call saw.
    Calling ``submit``, ``cancel`` or ``modify`` from another thread or
    after the callback returns raises ``ValueError``.
    """

    def on_start(self, ctx: Context) -> None:
        """Called once, before the first block, on the seeded book."""

    def on_block(self, ctx: Context) -> None:
        """Called after every block."""


def _fee_inputs(maker_fee, taker_fee, hype_px):
    # Resolve each numeric input once, before callbacks can change it.
    def number(name, value):
        if (isinstance(value, (bool, str, bytes, bytearray))
                or getattr(getattr(value, "dtype", None), "kind", None) == "b"):
            raise TypeError(f"{name} must be numeric")
        return float(value)

    return (number("maker_fee", maker_fee), number("taker_fee", taker_fee),
            None if hype_px is None else number("hype_px", hype_px))


def _rate_units(name: str, bps: float) -> int:
    """A rate in bp as the exchange's units of 10^-8."""
    if isinstance(bps, bool) or getattr(getattr(bps, "dtype", None), "kind", None) == "b":
        raise TypeError(f"{name} must be numeric")
    from decimal import Context, Decimal, MAX_PREC

    if isinstance(bps, Decimal):
        if not bps.is_finite():
            raise ValueError(f"{name} must be finite and representable")
        if bps < 0:
            raise ValueError(f"{name} must not be negative")
        if bps > 2**64:
            raise ValueError(f"{name} exceeds the unsigned rate range")
        # Scale before rounding, independently of the caller's precision
        # and traps. Rounding to the nearest integer still ties to even.
        bps = bps.scaleb(4, context=Context(prec=MAX_PREC))
        rate = round(bps)
        if rate > 2**64 - 1:
            raise ValueError(f"{name} exceeds the unsigned rate range")
        return rate
    if bps < 0:
        raise ValueError(f"{name} must not be negative")
    try:
        # Fixed-width scalars can wrap or round before Python sees the
        # scaled rate. Promote them to the corresponding Python scalar.
        kind = getattr(getattr(bps, "dtype", None), "kind", None)
        if kind in ("i", "u"):
            bps = int(bps)
        elif kind == "f" and bps.dtype.itemsize < 8:
            bps = float(bps)
        rate = round(bps * 10_000)
    except (ValueError, OverflowError) as exc:
        raise ValueError(f"{name} must be finite and representable") from exc
    if rate > 2**64 - 1:
        raise ValueError(f"{name} exceeds the unsigned rate range")
    return rate


class Simulation:
    """Result of ``simulate`` on a replay.

    ``fills`` and ``orders`` are Polars frames; ``pnl`` holds ``position``
    (coins), ``cash``, ``mark`` (the mid at the end), ``inventory``,
    ``gross``, ``fees`` (trading fees plus the two priority fees),
    ``alo_priority_fees``, ``taker_priority_fees``, ``net``, ``maker_notional``, ``taker_notional``
    and ``fills``, in quote currency. ``gross``, ``net`` and ``inventory`` are
    None when a position is open and the book has no mid. ``anomalies``
    counts trades the queue model could not explain (0 under strict FIFO).

    Pass the Python bool ``risk=True`` to ``simulate`` for a ``risk`` dict
    with ``blocks`` equal to the replayed coin block count and ``mark="mid"``.
    ``risk["peak_abs_position"]`` samples absolute inventory in coins after each
    fill. ``max_drawdown`` measures the largest drop in net P&L from the
    initial zero or an earlier block end, in quote currency. It uses the
    historical midpoint and includes placement fees. ``peak_block`` and
    ``trough_block`` are the earliest zero-based coin block indices on ties.
    The seed peak has index None. Both indices are None for zero drawdown.
    If any open position cannot be marked, those three fields are None.
    ``observed_drawdown`` uses only valued blocks and the seed, without
    filling gaps. Flat blocks always count towards ``marked_blocks``.
    ``unmarked_blocks`` counts missing valuations. ``final_net`` equals
    ``pnl["net"]``. Block sampling misses intrablock losses and the midpoint
    does not account for liquidation costs.

    One order's predicted fills err low (``docs/fidelity.md``). Copies of
    hidden real orders got 64.1% of the real maker fill notional in BTC, ETH
    and SOL on ten days of July 2026 (``docs/fidelity-july.md``), 56.8% in
    seven other perps, and 61.2% on Oxford data.
    That is not the share of your own fills found: hiding an order also
    deletes the trades that hit it, and of what was left the copies got
    91% (Oxford) and 94% (July). An Oxford window starts with only the resting orders
    some event in it touches, so the size ahead it reports is a lower
    bound; on held-out data that changed no resting order's predicted
    fills (0 of 1,155,257), but it can matter for hypothetical takers and
    for post-only rejection. The seed is also chosen by the future: every
    seed order is touched at least once in the window, so the book and
    queue a strategy sees reflect later events. Node data starts from a
    checkpoint that lists every resting order, so it has neither gap; use
    it for strategy research.

    The fills must have a line for every block of the diffs, and a
    checkpoint after the first must fall inside the files, or loading
    fails. Without ``statuses``, adds of unknown type are taken as
    post-only (``report["adds_tif_guessed"]``).

    Without ``alo_rates``, simulated orders pay no priority fee. On data
    from 2026-04-13 on, GTC
    and IOC orders trade after the real takers of a block where one paid a
    fee (``report["priority_fills"]``), and for 400 ms after a post-only
    order rests, real adds that paid a fee (``insertBefore``) go ahead of
    it, with the younger orders they skipped, which paid too.

    With ``alo_rates`` (from :func:`read_replica`) the rates every real
    post-only order paid are known, and simulated post-only orders pay
    ``alo_rate_bps``: see ``docs/priority-fees.md``. ``orders`` then has
    ``priority_jumped`` (size the order went ahead of when placed) and
    ``priority_passed`` (size that went ahead of it afterwards), and
    ``alo_priority_fees`` is the fee charged in USDC, which Hyperliquid
    takes at placement whether or not the order fills; ``pnl["fees"]`` and
    ``pnl["net"]`` include it.

    ``assumptions`` records what the result rests on, as a dict of plain
    JSON values (``json.dumps(sim.assumptions, allow_nan=False)`` works),
    so it can travel with exported fills. It is built from the replay and
    the ``simulate`` call alone, and two identical runs give equal dicts.
    Keys (``schema`` 1):

    - ``schema`` (1), ``hyperghost_version``, ``source`` (``"oxford"`` or
      ``"node"``), ``loader`` (``"OxfordReplay"``, ``"NodeReplay"``,
      ``"NodeReplay.from_node_dir"`` or ``"NodeReplay.from_archive"``),
      ``market`` and ``strategy`` (the strategy's class name).
    - ``window``, the simulated blocks: ``blocks`` (blocks that touch the
      coin, as ``Simulation.blocks``), ``first_height`` and
      ``last_height`` (None on Oxford data), ``first_ts_ns``,
      ``last_ts_ns``, ``first_time_utc`` and ``last_time_utc`` (of the
      first and last event).
    - ``verification``, what loading checked: ``kind``
      (``"node_checkpoints"`` or ``"oxford_cross_stream"``), ``checked``
      (in words), ``seed_height``, ``verified_to`` and
      ``checkpoints_compared`` (node data; every simulated block lies in
      ``seed_height + 1 .. verified_to``), ``full_seed_book`` (whether the
      starting book lists every resting order), ``order_statuses``
      (whether order statuses with any content were given for every window: the loader
      reports no count of status records, so files that are empty once
      decompressed count as none), and
      ``input_counts``: the ``report`` counters, which describe the input
      files as loaded (``input_counts_scope`` is ``"input"``), not the
      simulated window; for instance ``blocks_unchecked`` counts blocks
      left out of the replay.
    - ``options``: ``latency`` with ``latency_unit`` (``"blocks"``),
      ``delays`` (None, or with :class:`Delays` its ``describe()`` and the
      ``seed``, and ``latency`` is None),
      ``cancel_timing``, ``flow``, ``impact``, ``risk``, ``maker_fee``,
      ``taker_fee`` and ``order_rules_checked`` (always True).
    - ``priority``: ``cutover_ns`` and ``cutover_utc`` (2026-04-13, when
      priority fees went live), ``window_vs_cutover`` (``"before"``,
      ``"after"``, ``"straddles"`` or ``"unknown"`` for an empty window),
      ``paid_takers`` (``"from_node_fills"``: which real takers paid is
      known; ``"not_in_data"``), ``alo_rates_supplied``,
      ``own_rate_bps`` and ``own_rate_units`` (the rate simulated
      post-only orders pay, as used: units of 10^-8 of resting notional),
      and ``alo_rates``: None, or the rates' ``info()`` counts with
      ``covers_window`` (whether their block times span the window; the
      rates are not checked order by order). ``own_taker_rate_bps`` and
      ``own_taker_rate_units`` are the rate simulated IOC orders pay, on
      filled notional, and ``hype_px`` the HYPE price given to rank them.

    ``caveats`` is a short list of ``{"code", "text", "doc"}`` dicts
    derived from ``assumptions`` alone (:func:`hyperghost.caveats.caveats`):
    the limits of the model that apply to this result. ``doc`` is the
    entry in ``docs/limits.md`` that gives the trigger and the evidence.
    """

    def __init__(self, raw: dict, assumptions: dict | None = None) -> None:
        self.fills = pl.DataFrame(raw["fills"])
        self.orders = pl.DataFrame(raw["orders"])
        self.pnl: dict = dict(raw["pnl"])
        if "risk" in raw:
            self.risk: dict = dict(raw["risk"])
        self.anomalies: int = raw["anomalies"]
        self.blocks: int = raw["blocks"]
        self.alo_priority_fees: float = raw["alo_priority_fees"]
        self.taker_priority_fees: float = raw["taker_priority_fees"]
        self.assumptions: dict = {} if assumptions is None else assumptions
        self.caveats: list[dict] = _caveats(self.assumptions)


def read_replica(paths: str | PathLike | list[str | PathLike], assets: int | list[int]) -> AloRates:
    """Read the post-only (ALO) orders of ``assets`` (asset ids: BTC 0,
    ETH 1, SOL 5; HIP-3 ``100000 + 10000 * dex index + coin index``) and
    the priority rates they paid from a node's ``replica_cmds`` files, in
    order (plain, ``.gz`` or ``.zst``; decompress Hyperliquid's ``.lz4``
    archive first). ``rates()`` maps oid to rate in units of 10^-8 of
    resting notional (10,000 = 1 bp); ``info()`` gives counts and the block
    times covered."""
    ps = [paths] if isinstance(paths, (str, PathLike)) else list(paths)
    a = [assets] if isinstance(assets, int) else list(assets)
    return _read_replica([str(p) for p in ps], a)


def _simulation_integer(name, value):
    if isinstance(value, bool):
        raise TypeError(f"{name} must be an integer, not bool")
    return index(value)


def _simulation_delay(latency):
    blocks, delays = _split_latency(latency)
    return _simulation_integer("latency", blocks), delays


def _latency_options(blocks, delays, seed):
    # Snapshot the same delays passed to Rust before any strategy or
    # window iterator can change the caller's settings.
    return {
        "latency": int(blocks) if delays is None else None,
        "delays": delays and {**delays.describe(), "seed": int(seed)},
        "latency_unit": "blocks",
    }


class _Replay:
    """Shared by :class:`NodeReplay` and :class:`OxfordReplay`."""

    _session: object
    _source = ""
    _loader = ""
    _window: tuple | None = None

    def _first_last(self) -> tuple:
        """(height, ts_ns) of the first and of the last event, or Nones."""
        if self._window is None:
            self._window = self._session.event_bounds() or (None, None, None, None)
        return self._window

    def _assumptions(self, strategy, latency_options, cancel_timing, maker_fee, taker_fee,
                     impact, rate, alo_rates, risk, raw, taker_rate=0, hype_px=None,
                     flow="shared") -> dict:
        """What a simulation result rests on: see :class:`Simulation`."""
        h0, t0, h1, t1 = self._first_last()
        report = {str(k): int(v) for k, v in self._session.report().items()}
        node = self._source in ("node", "spot")
        if node:
            bounds = self._session.node_bounds
            verification = {
                "kind": "node_checkpoints",
                "checked": "the replayed book equalled every node checkpoint compared, "
                           "queue order included; the replay ends at the last one",
                "seed_height": int(bounds[0]),
                "verified_to": int(bounds[1]),
                "checkpoints_compared": report.get("checkpoints_checked"),
                "full_seed_book": True,
                "order_statuses": self._statuses_given,
            }
        else:
            verification = {
                "kind": "oxford_cross_stream",
                "checked": "book invariants at every block (the book's own bookkeeping at "
                           "the price levels each block changed, and across the whole "
                           "book after input_counts['whole_book_checks'] of its blocks), "
                           "every event against its order status, every fill against "
                           "its trade",
                "seed_height": None,
                "verified_to": None,
                "checkpoints_compared": None,
                "full_seed_book": False,
                "order_statuses": True,
            }
        verification["input_counts_scope"] = "input"
        verification["input_counts"] = report
        if t0 is None:
            vs = "unknown"
        elif t0 >= _PRIORITY_FEES_LIVE_NS:
            vs = "after"
        elif t1 >= _PRIORITY_FEES_LIVE_NS:
            vs = "straddles"
        else:
            vs = "before"
        rates_info = None
        if alo_rates is not None:
            info = dict(alo_rates.info())
            rates_info = {str(k): (None if v is None else int(v)) for k, v in sorted(info.items())}
            f, l = rates_info.get("first_ts_ns"), rates_info.get("last_ts_ns")
            rates_info["covers_window"] = (
                None if t0 is None or f is None or l is None else bool(f <= t0 and l >= t1)
            )
        return {
            "schema": 1,
            "hyperghost_version": __version__,
            "source": self._source,
            "loader": self._loader,
            "market": self._coin,
            "strategy": type(strategy).__name__,
            "window": {
                "blocks": int(raw["blocks"]),
                "first_height": h0,
                "last_height": h1,
                "first_ts_ns": t0,
                "last_ts_ns": t1,
                "first_time_utc": _utc(t0),
                "last_time_utc": _utc(t1),
            },
            "verification": verification,
            "options": {
                **latency_options,
                "cancel_timing": cancel_timing,
                "flow": flow,
                "impact": bool(impact),
                "risk": risk,
                "maker_fee": float(maker_fee),
                "taker_fee": float(taker_fee),
                "order_rules_checked": True,
            },
            "priority": {
                "cutover_ns": _PRIORITY_FEES_LIVE_NS,
                "cutover_utc": _utc(_PRIORITY_FEES_LIVE_NS),
                "window_vs_cutover": vs,
                "paid_takers": "from_node_fills" if node else "not_in_data",
                "alo_rates_supplied": alo_rates is not None,
                "own_rate_bps": rate / 10_000,
                "own_rate_units": rate,
                "alo_rates": rates_info,
                "own_taker_rate_bps": taker_rate / 10_000,
                "own_taker_rate_units": taker_rate,
                "hype_px": None if hype_px is None else float(hype_px),
            },
        }

    @property
    def report(self) -> dict[str, int]:
        """Reconciliation counts."""
        return dict(self._session.report())

    def event_chunks(self, size: int = 16384) -> Iterator[pl.DataFrame]:
        """Yield bounded column batches from the native session in event order.

        The columns are those of ``events``. Their types are the same in
        every batch, whatever rows it holds. Heights are ``UInt64``.
        Each of ``oid``, ``insert_before`` and ``ts_ns`` uses ``Int64``
        unless a value anywhere in that column needs ``UInt64``.
        """
        if size < 1:
            raise ValueError("size must be positive")
        if size >= _RAW_ROWS:
            # Batches this long are built from bytes, and those of a long
            # recording repay an import of NumPy together, as one table does.
            _numpy(self._session.report().get("events", 0))
        # A late order can widen the first chunk. Scan the native IDs
        # once per recording and keep only the two flags.
        if not hasattr(self, "_wide_ids"):
            self._wide_ids = getattr(self._session, "_wide_event_ids", (False, False))
        oid, ahead = self._wide_ids
        types = {
            "height": pl.UInt64, "size_before": pl.Float64,
            "size_after": pl.Float64, "remove_reason": pl.String,
            "insert_before": pl.UInt64 if ahead else pl.Int64,
        }
        if oid:
            types["oid"] = pl.UInt64
        if getattr(self._session, "_wide_clock", False):
            types["ts_ns"] = pl.UInt64
        offset = 0
        while True:
            chunk = _events_table(self._session, offset, size, types)
            if chunk.height == 0:
                break
            # The caller can extend the frame in place before resuming.
            rows = chunk.height
            partial = rows < size
            offset += rows
            yield chunk
            if partial:
                break

    def events(self) -> pl.DataFrame:
        """Every joined book event in stream order.

        Columns: ``ts_ns``, ``height`` (block height; node data only),
        ``seq``, ``oid``, ``side``, ``px``, ``kind``
        (add, fill, resize, remove), ``size_before``, ``size_after``,
        ``remove_reason`` (fill, cancel, system_cancel, unknown), and ``class`` (lead,
        maker, cancel, taker: where the event runs inside its block; lead
        events are the exchange's own, such as TWAP slices, and a modify
        carries the class of the order it places), and ``insert_before``
        (for an add that paid for post-only priority, node data only: the
        oid of the order it was placed directly in front of; null when it
        joins the back of its level).
        """
        return _events_table(self._session)

    def blocks(self, depth: int = 1, chunk_blocks: int = 10_000) -> Iterator[pl.DataFrame]:
        """Replay block by block, yielding frames of up to ``chunk_blocks`` rows.

        One row per block that touches the coin: ``block`` (a running
        count, not a block height), ``ts_ns``, ``batches`` (sorted runs
        inside the block, almost always 1), event counts per class
        (``n_lead``, ``n_maker``, ``n_cancel``, ``n_taker``), ``resting``
        orders, and ``bid_px_i``, ``bid_sz_i``, ``ask_px_i``, ``ask_sz_i``
        for the top ``depth`` levels after the block.
        """
        chunks = self._session.replay(depth, chunk_blocks)
        types = _level_types(depth)
        if self._session._wide_clock:
            types["ts_ns"] = pl.UInt64
        for cols in chunks:
            yield pl.DataFrame(cols, schema_overrides=types)

    def simulate(
        self,
        strategy: Strategy,
        latency: int | Delays | dict = 1,
        cancel_timing: str = "before_takers",
        maker_fee: float = 0.0,
        taker_fee: float = 0.0,
        impact: bool = False,
        alo_rate_bps: float = 0.0,
        alo_rates: AloRates | None = None,
        *,
        risk: bool = False,
        taker_rate_bps: float = 0.0,
        hype_px: float | None = None,
        flow: str = "shared",
        seed: int = 0,
    ) -> Simulation:
        """Run ``strategy`` over the replay with hypothetical orders.

        ``latency`` is in blocks (at least 1), one constant for every order
        and cancel. A :class:`Delays` (or its ``to_dict``) instead gives
        cancels, post-only orders and takers their own, constant or drawn
        from measured ones; ``seed`` then numbers the run, and
        :func:`hyperghost.kit.delay_range` runs many. ``orders`` shows
        ``live_block`` as null for an order that never landed.
        ``cancel_timing`` is
        ``"before_takers"`` (Hyperliquid's rule) or ``"after_takers"`` (the
        counterfactual). Fees are fractions of notional, so ``0.00015`` is
        1.5 bp. Both rates must be finite. A negative maker fee is a rebate.
        Inventory is marked at the unrounded historical midpoint, including
        half price units. By default hypothetical
        orders never change the historical book, and those resting at the
        same time share what traded: each traded lot fills at most one of
        them, in price then time priority. ``flow="per_order"`` fills each
        on its own instead, for many unrelated what-ifs in one run; their
        fills must then not be added up, since several can fill on the same
        lots (the default up to 0.13.0). ``impact=True`` turns on
        market-impact mode (DESIGN.md section 7): hypothetical takers also
        take size from the orders they hit, so two of them never take the
        same size. First order only: nobody reacts to the hypothetical
        orders.

        ``alo_rates`` (from :func:`read_replica`, covering the replayed
        blocks) models post-only priority from the rates real orders paid,
        and ``alo_rate_bps`` is the rate every simulated post-only order
        pays (in bp of resting notional, in steps of 0.0001 bp).

        ``taker_rate_bps`` is the rate every simulated IOC order pays, in bp
        of what it fills (node data only). It arrives about 45 ms sooner per
        1 bp, up to 8 bp, in whole blocks, and in its block runs right after
        the last real taker that paid at least as much. What real takers
        paid comes from ``alo_rates`` where it has them, else from the fee
        on their fills, which is in HYPE: give ``hype_px``, the price of
        HYPE in USDC. With neither, it runs after every taker that paid.
        See ``docs/priority-fees.md``.

        Set ``risk=True`` to add a streaming risk summary to the result.
        See :class:`Simulation` for mark coverage and sampling rules, and
        for the result's ``assumptions`` and ``caveats``.
        """
        if not isinstance(risk, bool):
            raise TypeError("risk must be a bool")
        maker_fee, taker_fee, hype_px = _fee_inputs(maker_fee, taker_fee, hype_px)
        rate = _rate_units("alo_rate_bps", alo_rate_bps)
        taker = _rate_units("taker_rate_bps", taker_rate_bps)
        seed = _simulation_integer("seed", seed)
        blocks, delays = _simulation_delay(latency)
        latency_options = _latency_options(blocks, delays, seed)
        raw = self._session.simulate(
            strategy, blocks, cancel_timing, maker_fee, taker_fee, impact, rate, alo_rates, risk,
            taker, hype_px, flow, delays and delays._native, seed
        )
        return Simulation(raw, self._assumptions(
            strategy, latency_options, cancel_timing, maker_fee, taker_fee, impact, rate, alo_rates, risk, raw,
            taker, hype_px, flow
        ))

    def priority_fees(self, alo_rates: AloRates) -> dict:
        """What real post-only orders paid for priority in this replay:
        counts, the share that paid, rate quantiles in bp and fees in USDC,
        overall (``all``), ``by_distance`` from the best price and
        ``by_hour``. Same report as ``hyperghost priority-fees --json``."""
        import json

        return json.loads(self._session.priority_fees(alo_rates))

    def _verified_height(self, block) -> int | None:
        """Refuse a block height the data was not verified at. Node data
        is checked from the seed checkpoint to the last one compared; a
        height outside them has no book in this replay, and answering with
        the seed or the last book would put another block's book under the
        height asked for."""
        bounds = self._session.node_bounds
        if block is None:
            return None
        if isinstance(block, bool):
            raise ValueError("block must be an integer height")
        height = index(block)
        if bounds and not bounds[0] <= height <= bounds[1]:
            raise ValueError(
                f"block {height} is outside the verified range {bounds[0]}..={bounds[1]} of this "
                f"replay (its seed checkpoint and the last checkpoint compared): there is no book "
                f"for it here. Load data that covers the block")
        return height

    def cost(self, side: str, *, block=None, time_ns=None, **kwargs) -> dict:
        """Walk the reconstructed book at a block or timestamp without mutation.

        On node data ``block`` must lie in the verified range, from the seed
        checkpoint to the last checkpoint compared, as for
        :meth:`NodeReplay.cost_series`: a height outside it raises
        ``ValueError``. A ``time_ns`` has no such bound: before the first
        event it gives the seed book (with a warning, since that book
        carries no time), and after the last event the last book, so check
        the returned ``time_ns``.
        """
        import json
        block = self._verified_height(block)
        result = json.loads(self._session.cost_json(_cost_request(side, **kwargs), block, time_ns))
        if time_ns is not None and result["time_ns"] is None:
            import warnings

            warnings.warn(
                "No coin event at or before the requested time. "
                "Cost uses the seed book without an observed timestamp.",
                stacklevel=2,
            )
        result["market"] = self._coin
        return result

    def top_of_book(self, depth: int = 1) -> pl.DataFrame:
        """All blocks from :meth:`blocks` in one frame."""
        chunks = list(self.blocks(depth))
        if chunks:
            return pl.concat(chunks)
        # A verified window need not contain any changes to this coin.
        counts = ("block", "ts_ns", "batches", "n_lead", "n_maker", "n_cancel", "n_taker", "resting")
        return pl.DataFrame(schema={**dict.fromkeys(counts, pl.Int64), **_level_types(depth)})

    def book_at(self, block: int | None = None, time_ns: int | None = None) -> pl.DataFrame:
        """The full order book after block height ``block``, or after every
        block at or before ``time_ns``. Give exactly one.

        One row per resting order, best price first and queue order kept:
        ``side``, ``px``, ``sz``, ``oid``, ``level`` (0 = best),
        ``place`` (0 = front of the queue) and ``size_ahead``. The frame's
        rebuilt state is checked only where the data has checkpoints; build
        the replay with checkpoints to have every window verified. On node
        data a ``block`` outside the verified range (seed checkpoint to
        last checkpoint compared) raises ``ValueError``; a ``time_ns``
        before the first event gives the seed book and one after the last
        event the last book.
        """
        block = self._verified_height(block)
        cols, _height, _ts = self._session.book_at(block, time_ns)
        # Empty seed books still need a typed key for joins with events.
        if not cols["oid"]:
            return pl.DataFrame(schema={
                "side": pl.String, "px": pl.Float64, "sz": pl.Float64,
                "oid": pl.Int64, "level": pl.Int64, "place": pl.Int64,
                "size_ahead": pl.Float64,
            })
        return pl.DataFrame(cols)

    def l2_at(self, depth: int = 10, block: int | None = None, time_ns: int | None = None) -> pl.DataFrame:
        """The best ``depth`` price levels per side after the block:
        ``side``, ``px``, ``sz`` (total) and ``orders`` (count). Blocks
        and times are bounded as in :meth:`book_at`."""
        block = self._verified_height(block)
        cols = self._session.l2_at(depth, block, time_ns)
        if not cols["orders"]:
            return pl.DataFrame(schema={
                "side": pl.String, "px": pl.Float64, "sz": pl.Float64, "orders": pl.Int64,
            })
        return pl.DataFrame(cols)

    def save_l4(self, path: str, coin: str, block: int | None = None, time_ns: int | None = None) -> int | None:
        """Write the book after the block as a node L4 checkpoint
        (``hl-node compute-l4-snapshots`` layout; gzip if ``path`` ends in
        ``.gz``), so it can seed a later replay. Returns the block height,
        when the data has heights. Blocks and times are bounded as in
        :meth:`book_at`; nothing is written for a block outside the range."""
        block = self._verified_height(block)
        return self._session.save_l4(str(path), coin, block, time_ns)

    def save_hftbacktest(self, path: str | PathLike[str], feed_latency_ns: int = 0) -> dict[str, int]:
        """Write the replay as an hftbacktest L3 (market-by-order) feed, a
        ``.npy`` file its ``L3AssetBuilder`` reads, and return the export
        report: ``records``, ``seeded_orders``, ``events``,
        ``insert_before_adds`` and ``orders_jumped``.

        hftbacktest's feed cannot say where an add goes in its queue: it
        appends every add. Adds placed in front of resting orders
        (``insertBefore``, priority fees, node data only) therefore sit
        behind the ``orders_jumped`` orders they went ahead of. Sizes and
        levels are exact. ``feed_latency_ns`` is added to the exchange
        time to get ``local_ts`` and must be nonnegative. The complete feed
        is staged and flushed before replacing an existing regular file.
        See ``docs/hftbacktest.md``.
        """
        return self._session.save_hftbacktest(str(path), feed_latency_ns)


class OwnOrders:
    """Result of :meth:`NodeReplay.own_orders`.

    ``summary`` has one row per ``k``: ``recall`` (of orders that really
    traded, the share whose twin traded), ``false_fills`` (of orders that
    did not, the share whose twin did), ``agreement``, the four counts,
    ``real_filled``, ``twin_filled``, ``size_error`` and
    ``first_fill_error_blocks``. ``orders`` has one row per order and
    ``k`` (oids and prices: keep it private). ``best_k``, ``tied_k``,
    ``excluded`` (reasons orders were not compared), ``lag_blocks`` and
    ``lag_heights`` (measured lag, with send times) are as in the Rust
    ``own::OwnReport``; ``text`` is the CLI's summary, which has no oid.

    With send times, read ``lag_basis`` and ``warnings`` before the lag:
    only ``"node write time"`` counts the blocks you lived through, the
    other bases read short and a warning says why. ``sent_rows`` is the
    size of your send log and ``sent_unmatched`` the rows that matched
    none of the orders (an order that never reached this coin's book in
    these blocks, such as a rejected one).
    """

    def __init__(self, raw: dict) -> None:
        self.summary = pl.DataFrame(raw["by_k"], infer_schema_length=None)
        rows = []
        for o in raw["orders"]:
            base = {k: v for k, v in o.items() if k != "twins"}
            for t in o["twins"]:
                rows.append({**base, **{f"twin_{k}" if k != "k" else "k": v for k, v in t.items()}})
        self.orders = pl.DataFrame(rows, infer_schema_length=None) if rows else pl.DataFrame()
        self.best_k: int | None = raw["best_k"]
        self.tied_k: list[int] = list(raw["tied_k"])
        self.given: int = raw["given"]
        self.compared: int = raw["compared"]
        self.excluded: dict[str, int] = dict(raw["excluded"])
        self.cancel_reason_unknown: int = raw["cancel_reason_unknown"]
        self.real_filled: float = raw["real_filled"]
        self.exact_filled: float = raw["exact_filled"]
        self.send_times: bool = raw["send_times"]
        self.lag_blocks = {int(k): v for k, v in raw["lag_blocks"].items()}
        self.lag_heights = {int(k): v for k, v in raw["lag_heights"].items()}
        self.lag_basis: str | None = raw["lag_basis"]
        self.sent_rows: int = raw["sent_rows"]
        self.sent_unmatched: int = raw["sent_unmatched"]
        self.warnings: list[str] = list(raw["warnings"])


def _sent_integer(value, column):
    """Preserve integer text and whole numbers without rounding clock or order IDs."""
    if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
        raise ValueError(f"{column} must be an integer")
    try:
        n = int(value)
    except (OverflowError, TypeError, ValueError) as exc:
        raise ValueError(f"{column} must be an integer") from exc
    if not isinstance(value, str) and value != n:
        raise ValueError(f"{column} must be an integer")
    return n


def _sent_rows(sent) -> list[tuple[int, int, int | None]]:
    """Send times as ``(oid, sent_ns, cancel_sent_ns)`` rows."""
    if sent is None:
        return []
    if isinstance(sent, (str, PathLike)):
        from ._hyperghost import read_sent_csv
        return read_sent_csv(Path(sent).read_text(encoding="utf-8"))
    if isinstance(sent, pl.DataFrame):
        c = sent["cancel_sent_ns"] if "cancel_sent_ns" in sent.columns else [None] * len(sent)
        return [(_sent_integer(o, "oid"), _sent_integer(n, "sent_ns"),
                 None if x is None else _sent_integer(x, "cancel_sent_ns"))
                for o, n, x in zip(sent["oid"], sent["sent_ns"], c)]
    out = []
    for oid, v in sent.items():
        if isinstance(v, (tuple, list)):
            out.append((_sent_integer(oid, "oid"), _sent_integer(v[0], "sent_ns"),
                        None if len(v) < 2 or v[1] is None else _sent_integer(v[1], "cancel_sent_ns")))
        else:
            out.append((_sent_integer(oid, "oid"), _sent_integer(v, "sent_ns"), None))
    return out


_LOG_COLUMNS = ("oid", "sent_ns", "ack_ns", "cancel_sent_ns", "cancel_ack_ns", "tif")


def _log_csv(sent) -> str:
    """An order log as the CSV text ``hyperghost order-latency --sent`` reads."""
    if isinstance(sent, (str, PathLike)):
        return Path(sent).read_text()
    rows = sent.iter_rows(named=True) if isinstance(sent, pl.DataFrame) else sent
    lines = [",".join(_LOG_COLUMNS)]
    for r in rows:
        if "oid" not in r or "sent_ns" not in r:
            raise ValueError("each order needs 'oid' and 'sent_ns'")
        lines.append(",".join("" if r.get(c) is None else str(r[c] if c == "tif" else _sent_integer(r[c], c))
                              for c in _LOG_COLUMNS))
    return "\n".join(lines) + "\n"


def order_latency(
    diffs: str | PathLike | list[str | PathLike],
    coin: str,
    sent,
    fills: str | PathLike | list[str | PathLike] | None = None,
    *,
    clock_offset_ms: float = 0.0,
    feed_delay_ms: float = 0.0,
    basis: str | None = None,
    per_order: bool = False,
) -> dict:
    """Measure your order latency in blocks, for ``simulate(latency=...)``.

    ``diffs`` are the node's raw book diff files over the time you traded
    (``--batch-by-block``, oldest first); no checkpoint is needed. ``sent``
    is your order log: a CSV path (header naming ``oid``, ``sent_ns`` and
    optionally ``ack_ns``, ``cancel_sent_ns``, ``cancel_ack_ns``, ``tif``), a polars
    DataFrame with those columns, or a list of dicts. Times are ns since
    the epoch on your clock. With ``fills`` (the node's fills over the same
    blocks) orders that only took and cancels are measured too.

    An order's lag is the number of blocks from the last one your node had
    written when you sent it to the one it landed in. ``result["place"]
    ["replay_blocks"]`` is the distribution in the simulator's unit and
    ``result["sim_latency"]`` its p50, p90 and p99: run a backtest at the
    median and again at p90, or draw from the measured delays with
    ``Delays.from_report``. ``result["by_action"]`` splits cancels
    (``cancel``), post-only orders (``alo``) and IOC and GTC orders
    (``taker``), by the log's ``tif`` or, without it, by whether the order
    took liquidity.

    The answer assumes your clock and the node's agree; ``clock_offset_ms``
    (yours minus the node's) corrects a known difference and
    ``feed_delay_ms`` adds the time from the node writing a line to your
    strategy reading it. Neither is measured: ``result["sensitivity"]``
    shows how far the lag moves if the clocks are off, and
    ``result["clock"]`` what the data rules out. ``basis="block_time"``
    counts from the chain's block stamps instead, which reads too short
    (it is what ``result["block_time_basis"]`` shows for comparison).
    ``per_order=True`` keeps one row per order, with oids: keep it private.
    See docs/order-latency.md for what this can't tell you.
    """
    import json

    raw = _order_latency_json(
        [str(p) for p in _paths(diffs)],
        coin,
        _log_csv(sent),
        None if fills is None else [str(p) for p in _paths(fills)],
        round(clock_offset_ms * 1e6),
        round(feed_delay_ms * 1e6),
        basis,
    )
    out = json.loads(raw)
    if not per_order:
        out.pop("orders", None)
    for series in (out["place"], out["cancel"]):
        for key in ("replay_blocks", "chain_blocks"):
            series[key] = {int(k): v for k, v in series[key].items()}
    return out


class OxfordReplay(_Replay):
    """One coin's window of a public L4 dataset, reconciled on load.

    Reads the Oxford dataset (``data.fetch_oxford``) and the July 2026
    dataset in its format (``data.fetch_july_2026``).

    The three files are the dataset's book diffs, order statuses and
    trades for the same time window. Loading fails with ``RuntimeError``
    if they do not reconcile (book invariants at every block, every event
    against its order status, every fill against its trade), so every
    frame this class returns comes from a verified replay.

    One of those invariants, the book's own bookkeeping, is read after
    every block at the price levels the block changed and across the whole
    book after the first block, every 64th and the last;
    ``report["whole_book_checks"]`` counts the latter. Set
    ``HYPERGHOST_FULL_BOOK_CHECK=1`` in the environment before loading to
    read the whole book after every block, which takes about half again as
    long and gives the same replay (``docs/correctness.md``).
    """

    _source = "oxford"
    _loader = "OxfordReplay"

    def __init__(
        self,
        diffs: str | PathLike[str],
        statuses: str | PathLike[str],
        trades: str | PathLike[str],
        coin: str = "BTC",
    ) -> None:
        self._coin = coin
        self._session = load_oxford(diffs, statuses, trades, coin)



def _home(path) -> str:
    """A path as a string, with a leading ``~`` expanded: the native loaders
    take paths literally."""
    return str(Path(path).expanduser())


class NodeReplay(_Replay):
    """One coin from your own Hyperliquid node, reconciled on load.

    Run the node with ``--write-raw-book-diffs --write-fills
    --batch-by-block`` (add ``--write-order-statuses`` for exact order
    types). ``diffs`` and ``fills`` are files from
    ``node_raw_book_diffs_by_block`` and ``node_fills_by_block``, plain,
    ``.gz`` or ``.zst``; give a list of hourly files, in order, to span
    hours. ``checkpoints`` are L4 books from ``hl-node
    compute-l4-snapshots`` (named by block height, or give ``heights``),
    the info server's ``l4Snapshots``, or a ``.parquet`` table with one row
    per resting order (``block_number``, ``coin``, ``side``, ``oid``,
    ``px``, ``sz``, queue order within a level), the layout of
    Hydromancer's ``l4_snapshots`` archive. The first one
    is where the replay starts: the book after its block. Every later one
    inside the files must match the replayed book exactly, queue order
    included, or loading fails with ``RuntimeError``.

    ``sz_decimals`` is the coin's ``szDecimals`` from the exchange's
    ``meta`` info request (BTC 5, ETH 4, SOL 2). Perps only. With
    ``to_block``, replay stops at that height. All supplied files are scanned
    for repeats within the window. Identical copies are used once and
    conflicting copies or gaps raise an error.
    """

    _source = "node"
    _loader = "NodeReplay"

    def __init__(
        self,
        diffs: str | PathLike[str] | list[str | PathLike[str]],
        fills: str | PathLike[str] | list[str | PathLike[str]],
        checkpoints: list[str | PathLike[str]],
        coin: str,
        sz_decimals: int,
        statuses: str | PathLike[str] | list[str | PathLike[str]] | None = None,
        heights: list[int] | None = None,
        to_block: int | None = None,
    ) -> None:
        self._diffs = [fsdecode(p) for p in _paths(diffs)]
        self._coin = coin
        cks = [Path(c) for c in checkpoints]
        if any(c.suffix == ".parquet" for c in cks):
            with tempfile.TemporaryDirectory() as tmp:
                hs = list(heights) if heights is not None else [None] * len(cks)
                if len(hs) != len(cks):
                    raise ValueError("give one height per checkpoint")
                for i, c in enumerate(cks):
                    if c.suffix == ".parquet":
                        cks[i], height = _parquet_checkpoint(c, coin, Path(tmp) / f"{i}.json")
                        if hs[i] is not None:
                            try:
                                supplied = index(hs[i])
                            except TypeError as exc:
                                raise ValueError(f"{c}: expected an integer height") from exc
                            if isinstance(hs[i], bool) or supplied != height:
                                raise ValueError(f"{c}: checkpoint height {height} disagrees with {hs[i]}")
                        hs[i] = height
                self._session = load_node(
                    self._diffs, _paths(fills), cks, coin, sz_decimals,
                    _paths(statuses), _heights(hs, cks), to_block,
                )
        else:
            self._session = load_node(
                self._diffs, _paths(fills), cks, coin, sz_decimals,
                _paths(statuses), heights, to_block,
            )
        self._statuses_given = self._session.statuses_given
        self._unknown_is_cancel = not self._statuses_given

    def cost_series(self, side: str, *, blocks: Iterable[int], **kwargs) -> list[dict]:
        """Walk the same cost request at verified heights in one replay pass.

        Blocks may repeat or arrive in any order. Results follow caller order.
        The whole call fails if a height lies outside [seed_height, verified_to]
        or a requested book cannot be priced. An empty sequence returns [].

        Each cost adds requested_block, seed_height, verified_to, seeded and
        event_age_blocks. The last coin event's block and time_ns are null
        while the seed alone supplies the book. Event age measures inactivity,
        and does not establish feed freshness.
        """
        import json

        heights = []
        for i, block in enumerate(blocks):
            try:
                height = index(block)
            except TypeError as exc:
                raise ValueError(f"blocks[{i}] must be an integer height") from exc
            if isinstance(block, bool) or not 0 <= height < 2**64:
                raise ValueError(f"blocks[{i}] must be an unsigned 64-bit height")
            heights.append(height)
        options = _cost_request(side, **kwargs)
        rows = json.loads(self._session.cost_series_json(options, heights))
        for row in rows:
            row["market"] = self._coin
        return rows

    def own_orders(
        self,
        users: list[str] | None = None,
        orders: str | PathLike[str] | list | dict | None = None,
        oids: list[int] | None = None,
        sent: str | PathLike[str] | dict | pl.DataFrame | None = None,
        max_k: int = 6,
    ) -> OwnOrders:
        """Replay your own orders and compare the simulator with your fills.

        Say whose orders with any of: ``users`` (your addresses, matched in
        the book diffs; kept out of every result), ``orders`` (a
        ``userFills`` or ``historicalOrders`` API export: a path to its
        JSON, or the parsed JSON) or ``oids``. Each order that rested is
        put through the simulator as a twin with the real order hidden,
        at latency ``k = 1..max_k`` blocks, and its fills are set beside
        the real ones (``docs/own-orders.md``).

        ``sent`` gives your send times (ns since the epoch, your clock): a
        CSV path with ``oid,sent_ns[,cancel_sent_ns]`` (read by name when a
        header is present), a dict
        ``{oid: sent_ns}`` or ``{oid: (sent_ns, cancel_sent_ns)}``, or a
        frame with those columns. With it, ``k`` is a latency fitted to
        your fills and your real lag is measured; without it, ``k = 1`` is
        the real timing and larger ``k`` delays the twin. A send time is
        placed after the last chain block your node had written by then
        (the diffs are read once more for that); check ``lag_basis`` and
        ``warnings`` on the result. An oid given twice raises
        ``ValueError``.
        """
        import json

        picked: set[int] = set(oids or [])
        if users:
            picked.update(self._session.own_oids_of_users(self._diffs, self._coin, list(users)))
        if orders is not None:
            text = (
                Path(orders).read_text()
                if isinstance(orders, (str, PathLike))
                else json.dumps(orders)
            )
            picked.update(oids_in_export(text, self._coin))
        if not picked:
            raise ValueError("no orders: give users, orders or oids that match this coin")
        rows = _sent_rows(sent)
        seen: set[int] = set()
        for row in rows:
            if row[0] in seen:
                raise ValueError(f"send times: oid {row[0]} is given twice")
            seen.add(row[0])
        raw = json.loads(
            self._session.own_orders(sorted(picked), rows, max_k, list(self._diffs), self._coin)
        )
        return OwnOrders(raw)

    @classmethod
    def from_node_dir(
        cls,
        data_dir: str | PathLike[str],
        checkpoints_dir: str | PathLike[str],
        coin: str,
        sz_decimals: int,
        from_block: int | None = None,
        to_block: int | None = None,
    ) -> NodeReplay:
        """Point at your node's data directory and pick blocks.

        ``data_dir`` holds ``node_raw_book_diffs_by_block/hourly/``,
        ``node_fills_by_block/hourly/`` and, if written,
        ``node_order_statuses_by_block/hourly/`` (the node's own layout,
        and the layout of archives of it). ``checkpoints_dir`` holds L4
        checkpoints named by block height. The replay starts from the
        last checkpoint before ``from_block`` and checks checkpoints through
        ``to_block``. Each load reads the hours near the window (those whose
        first blocks fall in it, and one hour on each side) and checks them
        for conflicting copies, including rewinds from the next hour; pass
        every hour to ``NodeReplay`` to check them all. Loading separate
        segments repeats the scan. With no ``to_block``, the data must reach
        the last checkpoint: pass ``to_block`` on a node still writing. If loose files accompany hourly streams or both layouts contain the same
        stream, pass the ordered files explicitly to NodeReplay.
        """
        f = node_dir_files(_home(data_dir), _home(checkpoints_dir), from_block, to_block)
        r = cls(f["diffs"], f["fills"], f["checkpoints"], coin, sz_decimals, f["statuses"],
                to_block=f["to_block"])
        r._loader = "NodeReplay.from_node_dir"
        return r

    @classmethod
    def from_archive(
        cls,
        archive: str | PathLike[str],
        coin: str,
        sz_decimals: int | None = None,
        from_block: int | None = None,
        to_block: int | None = None,
    ) -> NodeReplay:
        """Open an archive written by :func:`extract` (or ``hyperghost
        extract``) and replay one of its coins, from the checkpoint before
        ``from_block`` to ``to_block`` (default: all of it). ``sz_decimals``
        defaults to the one the archive recorded.
        """
        f = archive_files(_home(archive), from_block, to_block)
        if coin not in f["coins"]:
            raise ValueError(f"{coin} is not in this archive (it has {', '.join(f['coins'])})")
        if sz_decimals is None:
            if coin not in f["sz_decimals"]:
                raise ValueError(f"the archive does not record {coin}'s szDecimals: pass sz_decimals")
            sz_decimals = f["sz_decimals"][coin]
        r = cls(f["diffs"], f["fills"], f["checkpoints"], coin, sz_decimals, f["statuses"],
                heights=f["heights"], to_block=f["to_block"])
        r._loader = "NodeReplay.from_archive"
        return r

    @classmethod
    def segments_from_archive(
        cls,
        archive: str | PathLike[str],
        coin: str,
        sz_decimals: int | None = None,
    ) -> Iterator[NodeReplay]:
        """Like :meth:`from_archive`, one checkpoint interval at a time."""
        for lo, hi in archive_segments(_home(archive)):
            yield cls.from_archive(archive, coin, sz_decimals, lo, hi)

    @classmethod
    def segments_from_node_dir(
        cls,
        data_dir: str | PathLike[str],
        checkpoints_dir: str | PathLike[str],
        coin: str,
        sz_decimals: int,
        from_block: int | None = None,
        to_block: int | None = None,
    ) -> Iterator[NodeReplay]:
        """Like :meth:`from_node_dir`, one checkpoint interval at a time.

        Yields a verified replay per pair of consecutive checkpoints in the
        range (10,000 blocks on a node), so a day of data needs the memory
        of one interval. Each one starts from the checkpoint the previous
        one was checked against. A simulation does not carry over from one
        to the next.
        """
        for lo, hi in node_dir_segments(_home(data_dir), _home(checkpoints_dir), from_block, to_block):
            yield cls.from_node_dir(data_dir, checkpoints_dir, coin, sz_decimals, lo, hi)


def simulate_segments(
    windows: Iterable[NodeReplay | OxfordReplay],
    strategy: Strategy,
    latency: int | Delays | dict = 1,
    cancel_timing: str = "before_takers",
    maker_fee: float = 0.0,
    taker_fee: float = 0.0,
    impact: bool = False,
    alo_rate_bps: float = 0.0,
    alo_rates: AloRates | None = None,
    *,
    risk: bool = False,
    taker_rate_bps: float = 0.0,
    hype_px: float | None = None,
    flow: str = "shared",
    seed: int = 0,
) -> Simulation:
    """Run ``strategy`` across many verified windows with the memory of one.

    ``windows`` are consecutive node windows, usually
    :meth:`NodeReplay.segments_from_node_dir` or
    :meth:`NodeReplay.segments_from_archive`, which load one checkpoint
    interval at a time::

        sim = hyperghost.simulate_segments(
            hyperghost.NodeReplay.segments_from_archive("archive", "BTC"), MyQuoter(), latency=2)

    The book, the strategy object and every hypothetical order, queue
    position and pending action carry from one window to the next, so the
    result is the one :meth:`NodeReplay.simulate` gives over all the
    windows' events at once (the same fills, in the same blocks), while
    only one window's events are held. Each window was checked against
    its checkpoints when it loaded, and each must start from the book the
    one before ended with.

    Hours of the July 2026 dataset can be run the same way:
    :func:`hyperghost.data.july_2026_stretches` yields them already joined
    and checked. Use consecutive windows from one iteration of a single
    stretch. An :class:`OxfordReplay` you loaded yourself cannot be a
    window, since nothing shows that two of them meet.

    A gap is never crossed silently: if a window does not start at the
    checkpoint the one before ended at, or its seed is not the book the
    run carried, this raises and names the missing blocks. To go on past a
    gap, run each side as its own simulation. Options are those of
    :meth:`NodeReplay.simulate`. ``result.assumptions["segments"]`` lists
    every window.
    """
    return _segments(windows, [(strategy, latency)], cancel_timing=cancel_timing, maker_fee=maker_fee,
                     taker_fee=taker_fee, impact=impact, alo_rate_bps=alo_rate_bps, alo_rates=alo_rates,
                     risk=risk, taker_rate_bps=taker_rate_bps, hype_px=hype_px, flow=flow, seed=seed)[0]


def _segments(windows, runs, *, cancel_timing="before_takers", maker_fee=0.0, taker_fee=0.0, impact=False,
              alo_rate_bps=0.0, alo_rates=None, risk=False, taker_rate_bps=0.0, hype_px=None,
              flow="shared", seed=0) -> list[Simulation]:
    """:func:`simulate_segments` for several ``(strategy, latency)`` over one
    pass of ``windows``: each window is loaded once and run by all of them."""
    import copy

    if not isinstance(risk, bool):
        raise TypeError("risk must be a bool")
    maker_fee, taker_fee, hype_px = _fee_inputs(maker_fee, taker_fee, hype_px)
    rate = _rate_units("alo_rate_bps", alo_rate_bps)
    taker = _rate_units("taker_rate_bps", taker_rate_bps)
    seen = []
    last = []

    def each():
        previous = None
        for r in windows:
            node = isinstance(r, NodeReplay)
            if not node and not isinstance(r, OxfordReplay):
                raise TypeError(f"windows must be NodeReplay objects or joined hours, not {type(r).__name__}")
            if seen and r._coin != seen[0]["market"]:
                raise ValueError(f"every window must be one market: {seen[0]['market']} then {r._coin}")
            joined = getattr(r, "_joined_bounds", None)
            if joined is not None and previous is not None:
                if joined[0] != previous:
                    raise ValueError("window does not continue the same stretch of hours")
            previous = joined[1] if joined is not None else None
            h0, t0, h1, t1 = r._first_last()
            x = {"market": r._coin, "report": r.report}
            if node:
                lo, hi = r._session.node_bounds
                x["bounds"] = {"seed_height": int(lo), "verified_to": int(hi),
                               "checkpoints_compared": int(x["report"].get("checkpoints_checked", 0))}
            else:
                x["bounds"] = {"first_time_utc": _utc(t0), "last_time_utc": _utc(t1)}
            seen.append(x)
            # What the result says of the last window, without its events: two
            # windows are never in memory together.
            end = copy.copy(r)
            end._session = r._session.without_events()
            # The evidence in _assumptions, including the priority rate span,
            # must cover the entire run. Keep the outermost nonempty endpoints.
            if last:
                first_height, first_time, last_height, last_time = last[0]._first_last()
                if first_time is not None:
                    h0, t0 = first_height, first_time
                if t1 is None:
                    h1, t1 = last_height, last_time
                end._window = h0, t0, h1, t1
                if node and isinstance(last[0], NodeReplay):
                    end._statuses_given = end._statuses_given and last[0]._statuses_given
            last[:] = [end]
            yield r
            del r

    seed = _simulation_integer("seed", seed)
    split = [_simulation_delay(latency) for _, latency in runs]
    options = [_latency_options(blocks, delays, seed) for blocks, delays in split]
    raws = _simulate_segments(each(), [(s, blocks, delays and delays._native)
                                       for (s, _), (blocks, delays) in zip(runs, split)],
                              cancel_timing, maker_fee, taker_fee, impact, rate, alo_rates, risk, taker,
                              hype_px, flow, seed)
    out = []
    counts = {}
    for x in seen:
        for k, n in x["report"].items():
            # Heights and final book sizes describe just the last window.
            if k in ("verified_to", "resting_at_end"):
                counts[k] = int(n)
            else:
                counts[k] = counts.get(k, 0) + int(n)
    for (strategy, _), latency_options, raw in zip(runs, options, raws):
        a = last[0]._assumptions(strategy, latency_options, cancel_timing, maker_fee, taker_fee, impact, rate,
                                 alo_rates, risk, raw, taker, hype_px, flow)
        a["loader"] = "simulate_segments"
        v = a["verification"]
        if v["kind"] == "node_checkpoints":
            v["seed_height"] = seen[0]["bounds"]["seed_height"]
            v["checkpoints_compared"] = sum(x["bounds"]["checkpoints_compared"] for x in seen)
        elif len(seen) > 1:
            v["checked"] += (", and at every seam between two hours the older orders the next one touches "
                             "against the book carried into it")
        v["input_counts"] = dict(counts)
        a["segments"] = [dict(x["bounds"]) for x in seen]
        out.append(Simulation(raw, a))
    return out


def _utc(ns: int | None) -> str | None:
    """ISO 8601 UTC time of a nanosecond timestamp, to the nanosecond."""
    if ns is None:
        return None
    from datetime import datetime, timezone

    s, frac = divmod(int(ns), 1_000_000_000)
    return f"{datetime.fromtimestamp(s, timezone.utc):%Y-%m-%dT%H:%M:%S}.{frac:09d}Z"


def _any_input(p) -> bool:
    """Whether a path or list of paths names any input with content: None,
    an empty list, directories with no such files, and files that are empty
    once decompressed (plain, ``.gz``; ``.zst`` when the ``zstandard``
    module is installed, else taken as having content) name none. A path
    that cannot be read counts as input: loading reports the error."""
    for x in _paths(p) or []:
        q = Path(x)
        files = [f for f in q.rglob("*") if f.is_file()] if q.is_dir() else [q]
        if any(_has_content(f) for f in files):
            return True
    return False


def _has_content(f: Path) -> bool:
    """Whether a file holds at least one byte once decompressed."""
    try:
        if f.suffix == ".gz":
            import gzip

            with gzip.open(f, "rb") as g:
                return bool(g.read(1))
        if f.suffix == ".zst":
            try:
                import zstandard
            except ImportError:
                return True
            with open(f, "rb") as raw, zstandard.ZstdDecompressor().stream_reader(raw) as g:
                return bool(g.read(1))
        return f.stat().st_size > 0
    except Exception:
        return True


def _paths(p):
    """One path or a list of paths, as a list (None stays None)."""
    if p is None:
        return None
    if isinstance(p, (str, PathLike)):
        return [p]
    return list(p)


def _heights(hs, cks):
    """Heights for every checkpoint, read from names where not given."""
    if all(h is None for h in hs):
        return None
    out = []
    for h, c in zip(hs, cks):
        if h is None:
            digits = [t for t in "".join(ch if ch.isdigit() else " " for ch in c.name).split() if len(t) >= 6]
            if not digits:
                raise ValueError(f"{c}: give its block height in heights")
            h = int(digits[-1])
        out.append(h)
    return out


def _parquet_checkpoint(path: Path, coin: str, out: Path) -> tuple[Path, int]:
    """Write one coin of a flat L4 snapshot table as a node checkpoint.

    The table has one row per resting order (columns ``block_number``,
    ``coin``, ``side``, ``oid``, ``px``, ``sz``; others are ignored), rows
    of one level in queue order, as Hydromancer's ``l4_snapshots`` files
    are. Returns the file written and the block height.
    """
    import json

    rows, height = _parquet_rows(path)
    out.write_text(json.dumps([_parquet_book(rows, coin)]))
    return out, height


def _parquet_rows(path: Path) -> tuple[pl.DataFrame, int]:
    t = pl.read_parquet(path, columns=["block_number", "coin", "side", "oid", "px", "sz"])
    heights = t["block_number"].unique()
    if len(heights) != 1:
        raise ValueError(f"{path}: expected one block_number, found {len(heights)}")
    value = heights[0]
    try:
        height = int(value)
    except (TypeError, ValueError, OverflowError) as exc:
        raise ValueError(f"{path}: invalid block_number {value!r}") from exc
    if (isinstance(value, bool) or not 0 <= height < 2**64
            or (not isinstance(value, str) and value != height)):
        raise ValueError(f"{path}: invalid block_number {value!r}")
    return t, height


def _parquet_book(t: pl.DataFrame, coin: str) -> list:
    t = t.filter(pl.col("coin") == coin).with_row_index("_row")
    t = t.with_columns(pl.col("px").cast(pl.Float64).alias("_px"),
                       pl.col("side").cast(pl.String).str.to_uppercase())
    if not t["side"].is_in(["B", "BID", "BUY", "A", "ASK"]).fill_null(False).all():
        raise ValueError(f"{coin}: invalid side in Parquet checkpoint")
    books = []
    for side, best_first in (("B", True), ("A", False)):
        s = t.filter(pl.col("side").str.slice(0, 1) == side).sort(
            ["_px", "_row"], descending=[best_first, False]
        )
        books.append(
            [
                {"coin": coin, "side": side, "limitPx": px, "sz": sz, "oid": oid,
                 "isTrigger": False}
                for px, sz, oid in s.select("px", "sz", "oid").iter_rows()
            ]
        )
    return [coin, books]


def _parquet_checkpoint_many(path: Path, coins: list[str], out_dir: Path) -> Path:
    """Write ``coins`` of a flat L4 snapshot table (see
    :func:`_parquet_checkpoint`) as one node checkpoint in ``out_dir``,
    named by its height."""
    import json

    rows, height = _parquet_rows(path)
    parts = [_parquet_book(rows, coin) for coin in coins]
    dest = out_dir / f"{height}_l4_checkpoint.json"
    content = json.dumps(parts)
    if dest.exists():
        previous = dest.read_text()
        if previous != content:
            from decimal import Decimal, InvalidOperation

            def units(order):
                # Keep IDs, market order and FIFO exact. Only the decimal
                # spelling of price and size may differ between exports.
                if "limitPx" in order:
                    for key in ("limitPx", "sz"):
                        try:
                            order[key] = Decimal(str(order[key]))
                        except InvalidOperation as exc:
                            raise ValueError(f"{path}: invalid {key} at height {height}") from exc
                return order

            if json.loads(previous, object_hook=units) != json.loads(content, object_hook=units):
                raise ValueError(f"{path}: conflicting Parquet checkpoints at height {height}")
    else:
        dest.write_text(content)
    return dest
