"""simulate_segments: one strategy across consecutive verified windows gives
the result of one simulate over all of them, and never crosses a gap.

The bundled SOL fixture is one checkpoint interval, so the test cuts it in
two with a checkpoint written from the replayed book at a middle block
(NodeReplay.save_l4): window 1 runs to that checkpoint, window 2 starts
from it, and both are verified on load."""

import polars as pl
import pytest

import hl_replay

MID = 1_260_155_000


class Quoter(hl_replay.Strategy):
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
    fx = hl_replay.node_fixture_paths()
    whole = hl_replay.NodeReplay(**fx)
    mid = tmp_path_factory.mktemp("mid") / f"sol_{MID}_l4_checkpoint.json.gz"
    whole.save_l4(str(mid), "SOL", block=MID)
    c0, c1 = fx["checkpoints"]
    first = hl_replay.NodeReplay(fx["diffs"], fx["fills"], [c0, str(mid)], "SOL", 2, to_block=MID)
    second = hl_replay.NodeReplay(fx["diffs"], fx["fills"], [str(mid), c1], "SOL", 2)
    return whole, first, second


def test_two_windows_give_the_whole_run(windows):
    whole, first, second = windows
    assert first.report["verified_to"] == MID
    assert second.report["checkpoints_checked"] == 1
    a = whole.simulate(Quoter(), latency=2, maker_fee=-0.00002, risk=True)
    q = Quoter()
    b = hl_replay.simulate_segments([first, second], q, latency=2, maker_fee=-0.00002, risk=True)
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


def test_a_gap_is_never_crossed(windows):
    whole, first, second = windows
    with pytest.raises(ValueError, match="ended at"):
        hl_replay.simulate_segments([first, first], Quoter(), latency=2)
    with pytest.raises(ValueError, match="at least one window"):
        hl_replay.simulate_segments([], Quoter())
    with pytest.raises(TypeError, match="NodeReplay"):
        hl_replay.simulate_segments([object()], Quoter())


def test_strategy_errors_surface(windows):
    _, first, second = windows
    t = second._first_last()[1]  # first event time of window 2

    class Boom(hl_replay.Strategy):
        def on_block(self, ctx):
            if ctx.ts_ns > t:
                raise RuntimeError("boom")

    with pytest.raises(RuntimeError, match="boom"):
        hl_replay.simulate_segments([first, second], Boom())
