"""simulate_segments: one strategy across consecutive verified windows gives
the result of one simulate over all of them, and never crosses a gap.

The bundled SOL fixture is one checkpoint interval, so the test cuts it in
two with a checkpoint written from the replayed book at a middle block
(NodeReplay.save_l4): window 1 runs to that checkpoint, window 2 starts
from it, and both are verified on load."""

import polars as pl
import pytest

import hyperghost

MID = 1_260_155_000


class Quoter(hyperghost.Strategy):
    """Quote one tick inside the touch, re-quote every 400 blocks."""

    def __init__(self):
        self.n = 0
        self.ids = []

    def on_block(self, ctx):
        self.n += 1
        if self.n % 400 == 1:
            for oid in list(ctx.open):
                ctx.cancel(oid)
            if ctx.best_bid and ctx.best_ask:
                self.ids.append(ctx.submit("bid", round(ctx.best_bid, 3), 2, "alo"))
                self.ids.append(ctx.submit("ask", round(ctx.best_ask, 3), 2, "alo"))


@pytest.fixture(scope="module")
def windows(tmp_path_factory):
    fx = hyperghost.node_fixture_paths()
    whole = hyperghost.NodeReplay(**fx)
    mid = tmp_path_factory.mktemp("mid") / f"sol_{MID}_l4_checkpoint.json.gz"
    whole.save_l4(str(mid), "SOL", block=MID)
    c0, c1 = fx["checkpoints"]
    first = hyperghost.NodeReplay(fx["diffs"], fx["fills"], [c0, str(mid)], "SOL", 2, to_block=MID)
    second = hyperghost.NodeReplay(fx["diffs"], fx["fills"], [str(mid), c1], "SOL", 2)
    return whole, first, second


def test_two_windows_give_the_whole_run(windows):
    whole, first, second = windows
    assert first.report["verified_to"] == MID
    assert second.report["checkpoints_checked"] == 1
    a = whole.simulate(Quoter(), latency=2, maker_fee=-0.00002, risk=True)
    q = Quoter()
    b = hyperghost.simulate_segments([first, second], q, latency=2, maker_fee=-0.00002, risk=True)
    assert len(a.fills) > 0
    assert a.fills.equals(b.fills)
    assert a.orders.equals(b.orders)
    assert a.pnl == b.pnl
    assert a.blocks == b.blocks and a.risk == b.risk and a.anomalies == b.anomalies
    s = b.assumptions["segments"]
    assert [x["seed_height"] for x in s] == [1_260_150_000, MID]
    assert b.assumptions["verification"]["checkpoints_compared"] == 2
    assert b.assumptions["window"]["first_time_utc"] == a.assumptions["window"]["first_time_utc"]
    assert b.assumptions["window"]["last_time_utc"] == a.assumptions["window"]["last_time_utc"]


class Ladder(hyperghost.Strategy):
    """Five bids on neighboring ticks, requoted every 50 blocks."""

    def on_start(self, ctx):
        self.ids = []

    def on_block(self, ctx):
        if ctx.block % 50 == 0 and ctx.best_bid:
            for oid in self.ids:
                ctx.cancel(oid)
            self.ids = [ctx.submit("bid", round(ctx.best_bid - i * 0.001, 3), 50, "alo")
                        for i in range(5)]


def test_the_flow_option_reaches_every_window(windows):
    whole, first, second = windows
    total = {}
    for flow in ("shared", "per_order"):
        a = whole.simulate(Ladder(), latency=2, flow=flow)
        b = hyperghost.simulate_segments([first, second], Ladder(), latency=2, flow=flow)
        assert a.fills.equals(b.fills)
        assert b.assumptions["options"]["flow"] == flow
        total[flow] = a.fills["sz"].sum()
    # The ladder's factor in docs/limits.md.
    assert total["per_order"] / total["shared"] == pytest.approx(1.82, abs=0.005)


def test_a_gap_is_never_crossed(windows):
    whole, first, second = windows
    with pytest.raises(ValueError, match="ended at"):
        hyperghost.simulate_segments([first, first], Quoter(), latency=2)
    with pytest.raises(ValueError, match="at least one window"):
        hyperghost.simulate_segments([], Quoter())
    with pytest.raises(TypeError, match="NodeReplay"):
        hyperghost.simulate_segments([object()], Quoter())


def test_strategy_errors_surface(windows):
    _, first, second = windows
    t = second._first_last()[1]  # first event time of window 2

    class Boom(hyperghost.Strategy):
        def on_block(self, ctx):
            if ctx.ts_ns > t:
                raise RuntimeError("boom")

    with pytest.raises(RuntimeError, match="boom"):
        hyperghost.simulate_segments([first, second], Boom())


class Taker(hyperghost.Strategy):
    """Buy and sell a large IOC order every 40 blocks."""

    def on_block(self, ctx):
        if ctx.block % 40 == 0 and ctx.best_bid and ctx.best_ask:
            ctx.submit("bid", round(ctx.best_ask * 1.0002, 2), 200, "ioc")
            ctx.submit("ask", round(ctx.best_bid * 0.9998, 2), 200, "ioc")


def test_a_taker_rate_across_windows_gives_the_whole_run(windows):
    whole, first, second = windows
    opts = dict(latency=12, taker_rate_bps=8.0, hype_px=30.0, risk=True)
    a = whole.simulate(Taker(), **opts)
    b = hyperghost.simulate_segments([first, second], Taker(), **opts)
    assert len(a.fills) > 0
    assert a.fills.equals(b.fills) and a.orders.equals(b.orders) and a.pnl == b.pnl

    # The fee: 8 bp of what filled, in the P&L.
    notional = (a.fills["px"] * a.fills["sz"]).sum()
    assert a.taker_priority_fees == pytest.approx(notional * 8e-4)
    assert a.pnl["fees"] == pytest.approx(a.taker_priority_fees)
    p = a.assumptions["priority"]
    assert (p["own_taker_rate_bps"], p["own_taker_rate_units"], p["hype_px"]) == (8.0, 80_000, 30.0)
    assert "pay 8 bp" in a.caveats[-1]["text"]

    # 8 bp is about 360 ms: some orders land in an earlier block, none later.
    free = whole.simulate(Taker(), latency=12)
    assert free.taker_priority_fees == 0
    sooner = free.orders["live_block"] - a.orders["live_block"]
    assert sooner.min() >= 0 and sooner.max() > 0


def test_bad_taker_rates_raise(windows):
    whole, _, _ = windows
    for kw in (dict(taker_rate_bps=-1), dict(taker_rate_bps=10_001), dict(taker_rate_bps=float("nan")),
               dict(taker_rate_bps=1, hype_px=0)):
        with pytest.raises(ValueError):
            whole.simulate(Taker(), **kw)
    with pytest.raises(ValueError, match="before the fees"):
        hyperghost.OxfordReplay(*hyperghost.fixture_paths(), "BTC").simulate(Taker(), taker_rate_bps=1)


def test_a_feed_from_two_windows_is_the_feed_from_the_whole(windows):
    """Real windows that meet at a checkpoint pass from_replay's seam checks
    and give each block the same receipt time and quote as one window."""
    from hyperghost import outside

    whole, first, second = windows
    a, b = outside.Feed.from_replay(whole), outside.Feed.from_replay([first, second])
    assert a._by_recv.equals(b._by_recv) and a._venue.equals(b._venue)
    with pytest.raises(ValueError, match="consecutive"):
        outside.Feed.from_replay([second, first])
