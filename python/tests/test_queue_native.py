"""Compare native observations with the FIFO frame implementation."""

from fractions import Fraction

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD", "BTC"])
def test_queue_fill_matches_priority_and_tied_ranks(market, monkeypatch):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events, seed = metrics._frames(replay)
    if market == "SOL":
        assert events["insert_before"].is_not_null().any()
    monkeypatch.setattr(replay, "events", lambda: pytest.fail("exported all events"))
    for ms, bins in [(5000, 10), (0.0000001, 17)]:
        expected = metrics._curve(events, seed, Fraction(str(ms)) * 1_000_000, bins)
        actual = metrics.queue_fill_curve(replay, horizon_ms=ms, bins=bins)
        assert_frame_equal(actual, expected, check_exact=True)
    truncated = metrics.queue_fill_curve(replay, horizon_ms=10**12)
    assert truncated.is_empty() and truncated.schema == expected.schema


def test_queue_fill_empty_session_and_public_arguments():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    replay._session = replay._session.without_events()
    with pytest.raises(ValueError, match="no events"):
        metrics.queue_fill_curve(replay)
    for args in [{"horizon_ms": 0}, {"bins": 0}]:
        with pytest.raises(ValueError, match="horizon_ms"):
            metrics.queue_fill_curve(replay, **args)


@pytest.mark.parametrize("native", [True, False])
def test_only_the_replacement_trades(tmp_path, native):
    import json

    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def block(i, events):
        return dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0",
                    local_time="x", events=events)

    def diff(change):
        return dict(user="u", coin="X", side="B", oid=7, px="10", raw_book_diff=change)

    add = diff({"new": {"sz": "1"}})
    remove = diff("remove")
    trade = diff({"update": {"origSz": "1", "newSz": "0"}})
    fill = dict(coin="X", side="B", px="10", sz="1", oid=7, tid=1, crossed=False)
    diffs = [block(1, [add]), block(2, [remove]), block(3, [add]),
             block(4, [trade, remove]), block(5, [add]), block(6, [remove])]
    fills = [block(i, [["u", fill]] if i == 4 else []) for i in range(1, 7)]
    snapshots = [write(name, [[["X", [[], []]]]]) for name in ("start", "end")]
    replay = hg.NodeReplay(write("d", diffs), write("f", fills), snapshots,
                           "X", 2, heights=[0, 6])

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    # The first two adds both have a complete three-second horizon.
    result = metrics.queue_fill_curve(replay if native else Wrapper(), horizon_ms=3000)
    assert result.select("orders", "filled").rows() == [(2, 1)]

    # At three seconds plus a tenth of a nanosecond, the replacement
    # no longer has a full observation window. Only the first add remains.
    result = metrics.queue_fill_curve(replay if native else Wrapper(), horizon_ms=3000.0000001)
    assert result.select("orders", "filled").rows() == [(1, 0)]


@pytest.mark.parametrize("native", [True, False])
def test_decimal_queue_ties_do_not_depend_on_order_partition(tmp_path, native):
    import json

    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def block(i, events):
        return dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0",
                    local_time="x", events=events)

    def orders(add):
        # At 10, order 3 joins behind 0.1 + 0.2. At 9, order 5 joins behind 0.3.
        sizes = ["0.1", "0.2", "1", "0.3", "1"]
        return [dict(user="u", coin="X", side="B", oid=i, px="10" if i <= 3 else "9",
                     raw_book_diff={"new": {"sz": sz}} if add else "remove")
                for i, sz in enumerate(sizes, 1)]

    snapshots = [write(name, [[["X", [[], []]]]]) for name in ("start", "end")]
    replay = hg.NodeReplay(write("d", [block(1, orders(True)), block(2, orders(False))]),
                           write("f", [block(1, []), block(2, [])]), snapshots, "X", 2,
                           heights=[0, 2])

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    result = metrics.queue_fill_curve(replay if native else Wrapper(), horizon_ms=500, bins=5)
    assert result.select("ahead_min", "orders").rows() == [(0.0, 2), (0.1, 1), (0.3, 2)]


def test_frame_tail_depth_tracks_priority_resize_and_level_reuse():
    import polars as pl

    book = metrics._QueueBook(pl.DataFrame(
        {"side": ["bid"], "px": [10.0], "sz": [0.1], "oid": [1]}))
    book.apply("add", 2, "bid", 10.0, 0.2)
    assert book.ahead(2) == 0.1
    book.apply("add", 3, "bid", 10.0, 0.3, 2)
    assert book.ahead(3) == 0.1
    assert book.ahead(2) == 0.4
    book.apply("resize", 1, "bid", 10.0, 0.4)
    book.apply("fill", 3, "bid", 10.0, 0.1)
    book.apply("remove", 2, "bid", 10.0, None)
    book.apply("add", 4, "bid", 10.0, 0.2)
    assert book.ahead(4) == 0.5
    for oid in (3, 4, 1):
        book.apply("remove", oid, "bid", 10.0, None)
    assert not book.totals
    book.apply("add", 1, "bid", 10.0, 0.2)
    assert book.ahead(1) == 0.0


def test_frame_repeated_add_replaces_the_existing_size_in_cached_depth():
    import polars as pl

    book = metrics._QueueBook(pl.DataFrame(
        {"side": ["bid"], "px": [10.0], "sz": [0.1], "oid": [1]}))
    book.apply("add", 2, "bid", 10.0, 0.2)
    assert book.ahead(2) == 0.1
    book.apply("add", 2, "bid", 10.0, 0.5)
    book.apply("add", 3, "bid", 10.0, 0.3)
    assert book.ahead(3) == 0.6
