"""hyperghost.metrics: each metric on a hand-built tape whose answer is
worked out in the comments, then on the bundled fixtures."""

import polars as pl
import pytest

import hyperghost
from hyperghost import metrics as m

MS = 1_000_000


def tape(rows):
    """rows: (ts_ms, kind, oid, side, px, before, after, reason)."""
    cols = ["ts_ns", "kind", "oid", "side", "px", "size_before", "size_after", "remove_reason"]
    d = pl.DataFrame([dict(zip(cols, r)) for r in rows], schema={
        "ts_ns": pl.Int64, "kind": pl.String, "oid": pl.Int64, "side": pl.String, "px": pl.Float64,
        "size_before": pl.Float64, "size_after": pl.Float64, "remove_reason": pl.String})
    return d.with_columns(pl.col("ts_ns") * MS, pl.int_range(pl.len()).alias("seq"))


EMPTY = pl.DataFrame(schema={"side": pl.String, "px": pl.Float64, "sz": pl.Float64, "oid": pl.Int64})
SEED = pl.DataFrame({"side": ["bid"], "px": [10.0], "sz": [5.0], "oid": [100]})

# Block 0 (t=0): order 1 joins the bid at 10 behind seed order 100 (5 ahead).
# Block 1 (t=1000): order 2 joins at 10 behind 100 and 1 (5 + 2 = 7 ahead).
# Block 2 (t=2000): a taker hits 100 for 5 (removed), then 1 for 1 of its 2.
# Block 3 (t=3000): order 2 is cancelled; order 3 rests on the ask at 11.
# Block 4 (t=9000): order 1 trades its last 1 (removed).
TAPE = tape([
    (0, "add", 1, "bid", 10.0, None, 2.0, None),
    (1000, "add", 2, "bid", 10.0, None, 3.0, None),
    (2000, "fill", 100, "bid", 10.0, 5.0, 0.0, None),
    (2000, "remove", 100, "bid", 10.0, None, None, "fill"),
    (2000, "fill", 1, "bid", 10.0, 2.0, 1.0, None),
    (3000, "remove", 2, "bid", 10.0, None, None, "cancel"),
    (3000, "add", 3, "ask", 11.0, None, 4.0, None),
    (9000, "fill", 1, "bid", 10.0, 1.0, 0.0, None),
    (9000, "remove", 1, "bid", 10.0, None, None, "fill"),
])


def test_lifetimes_by_hand():
    d = m._lifetimes(TAPE)
    assert d["oid"].to_list() == [1, 2, 3]  # seed order 100 is left out
    assert d["lifetime_ms"].to_list() == [9000.0, 2000.0, None]
    assert d["end"].to_list() == ["fill", "cancel", "open"]
    assert d["filled"].to_list() == [2.0, 0.0, 0.0]


def test_cancel_to_fill_by_hand():
    d = m._ctf(TAPE).row(0, named=True)  # bid
    # one cancel (order 2); traded orders 100 and 1; three fill events
    assert (d["adds"], d["cancels"], d["traded"], d["fills"]) == (2, 1, 2, 3)
    assert d["cancel_to_fill"] == 0.5
    assert m._ctf(TAPE).row(1, named=True)["cancel_to_fill"] is None  # no ask traded


def test_depth_survival_by_hand():
    d = m._survival(TAPE, SEED, 2, 1, 1).filter(pl.col("side") == "bid")
    # after block 0 the best bid holds 100 (5) and 1 (2): depth 7. Two blocks
    # later (after block 2) 100 is gone and 1 holds 1: surviving 1.
    # after block 1: 100, 1, 2 = 10; after block 3: 1 holds 1, 2 is gone: 1.
    # after block 2: 1 (1) and 2 (3) = 4; after block 4 both are gone: 0.
    assert d["depth"].to_list() == [7.0, 10.0, 4.0]
    assert d["surviving"].to_list() == [1.0, 1.0, 0.0]
    assert d["share"].to_list() == pytest.approx([1 / 7, 0.1, 0.0])


def test_queue_fill_curve_by_hand():
    d = m._curve(TAPE, SEED, 5000 * MS, 3)
    # order 3 joined the empty ask (0 ahead) at 3000 ms and never traded.
    # order 1 joined with 5 ahead and traded 2000 ms later: filled.
    # order 2 joined with 7 ahead and never traded.
    assert d.select("ahead_min", "orders", "filled").rows() == [(0.0, 1, 0), (5.0, 1, 1), (7.0, 1, 0)]
    # with a 7000 ms horizon order 3 (3000 + 7000 > 9000, the end) is left out
    assert m._curve(TAPE, SEED, 7000 * MS, 3)["orders"].sum() == 2


def test_markouts_by_hand():
    tob = pl.DataFrame({"ts_ns": [0, 2000 * MS, 9000 * MS], "bid_px_0": [10.0, 9.0, 9.5],
                        "ask_px_0": [12.0, 11.0, 10.5]})
    d = m._markouts(TAPE, tob, [1000.0, 10000.0])
    first = d.filter((pl.col("oid") == 100) & (pl.col("horizon_ms") == 1000.0)).row(0, named=True)
    # bid 100 traded at 10 at t=2000; the mid at 3000 is still 10 (block at 2000):
    # +1 * (10 - 10) / 10 = 0 bp. At 10,000 ms the horizon passes the end: null.
    assert first["mid_after"] == 10.0 and first["markout_bps"] == 0.0
    assert d.filter((pl.col("oid") == 100) & (pl.col("horizon_ms") == 10000.0))["markout_bps"][0] is None
    last = d.filter((pl.col("oid") == 1) & (pl.col("ts_ns") == 2000 * MS) & (pl.col("horizon_ms") == 1000.0))
    assert last["sz"][0] == 1.0


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD"])
def test_on_the_fixtures(market):
    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths(market))
    lt = m.order_lifetimes(r)
    assert lt.height > 0 and (lt.filter(pl.col("end") != "open")["lifetime_ms"] >= 0).all()
    ctf = m.cancel_to_fill(r)
    assert ctf.height == 2
    ds = m.depth_survival(r, blocks=20, every=500)
    assert ((ds["share"] >= 0) & (ds["share"] <= 1)).all()
    q = m.queue_fill_curve(r, horizon_ms=5000, bins=5)
    assert q["orders"].sum() > 0
    mk = m.markouts(r, horizons_ms=[1000])
    assert mk.height == r.events().filter(pl.col("kind") == "fill").height
    assert "user" not in set(lt.columns + ctf.columns + ds.columns + q.columns + mk.columns)


def test_the_rebuilt_book_is_the_replay_book():
    """The metrics' own book, rebuilt from the seed and the events, equals
    the replay's book at the end, queue order included."""
    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    ev, seed = m._frames(r)
    b = m._Book(seed)
    assert ev["insert_before"].is_not_null().any(), "the fixture has priority adds"
    for kind, oid, side, px, after, ib in ev.select("kind", "oid", "side", "px", "size_after",
                                                    "insert_before").iter_rows():
        b.apply(kind, oid, side, px, after, ib)
    end = r.book_at(time_ns=int(ev["ts_ns"].max()))
    mine = [(s, p, o, b.levels[s][p][o]) for s in ("bid", "ask")
            for p in sorted(b.levels[s], reverse=(s == "bid")) for o in b.levels[s][p]]
    assert mine == list(end.select("side", "px", "oid", "sz").iter_rows())


def test_markouts_do_not_bridge_one_sided_book():
    top = pl.DataFrame({"ts_ns": [0, MS, 2 * MS], "bid_px_0": [9, 9, 11],
                        "ask_px_0": [11, None, 13]})
    rows = m._markout_rows([(0, 1, "bid", 10, 1)], top, [1, 1.5, 2])
    assert rows["mid_after"].to_list() == [None, None, 12]
    assert rows["markout_bps"].to_list() == [None, None, 2000]


def test_decimal_horizon_includes_the_last_nanosecond():
    # 0.000249 * 1e6 in binary floating point is just under 249.
    t = 1_780_000_000_000_000_001
    events = tape([
        (0, "add", 1, "bid", 100, None, 2, None),
        (0, "fill", 1, "bid", 100, 2, 1, None),
        (0, "add", 2, "ask", 102, None, 1, None),
    ]).with_columns(ts_ns=pl.Series([t, t + 249, t + 498]))

    class Tape:
        def events(self):
            return events

        def book_at(self, *, time_ns):
            return EMPTY

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [t + 249, t + 498], "bid_px_0": [100, 100], "ask_px_0": [104, 102]})

    result = m.markouts(Tape(), horizons_ms=[0.000248, 0.000249, 0.000250])
    assert result["mid_after"].to_list() == [102, 101, None]
    assert m.queue_fill_curve(Tape(), horizon_ms=0.000249)["filled"].to_list() == [1]
    assert m.queue_fill_curve(Tape(), horizon_ms=0.0002489)["filled"].to_list() == [0]


def test_lifetimes_split_reused_ids_and_exclude_seed_fills():
    events = tape([
        (1, "fill", 7, "bid", 10, 5, 0, None),
        (1, "remove", 7, "bid", 10, None, None, "fill"),
        (2, "add", 7, "bid", 10, None, 2, None),
        (3, "fill", 7, "bid", 10, 2, 1, None),
        (3, "remove", 7, "bid", 10, None, None, "cancel"),
        (3, "add", 7, "ask", 11, None, 4, None),
    ])
    assert m._lifetimes(events).rows() == [
        (7, "bid", 10, 2, 2 * MS, 3 * MS, 1, "cancel", 1),
        (7, "ask", 11, 4, 3 * MS, None, None, "open", 0),
    ]
