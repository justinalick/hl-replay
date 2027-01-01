"""Fixed-width price and size inputs must give the same pressure as Python numbers."""
import polars as pl
import pytest

from hyperghost.order_flow import Flow, from_replay


@pytest.mark.parametrize("dtype", ["uint16", "int16", "float16", "float32"])
def test_flow_widens_inputs_before_arithmetic(dtype):
    np = pytest.importorskip("numpy")
    scalar = getattr(np, dtype)
    flow = Flow(1)
    first = flow.update(0, [(scalar(100), scalar(1000))], [(scalar(101), scalar(1200))])
    assert first["microprice"] == 100 + 1000 / 2200
    second = flow.update(
        1_000_000_000, [(scalar(99), scalar(1000))], [(scalar(100), scalar(1200))],
        adds=(scalar(20000), scalar(20000)), cancels=(scalar(10), scalar(2)),
    )
    assert second["ofi"] == (-2200,)
    assert second["cancel_pressure"] == -8
    assert second["replenishment_per_s"] == 40000


def test_wide_integer_rank_and_price_steps():
    np = pytest.importorskip("numpy")
    flow = Flow(2)
    price = 2**63

    def row(t):
        bids = [(np.uint64(price - i - t), np.uint64(100)) for i in (0, 1)]
        asks = [(np.uint64(price + i), np.uint64(200)) for i in (1, 2)]
        return flow.update(t, bids, asks)

    row(0)
    assert row(1)["ofi"] == (-100, -100)


def test_stream_widens_each_add_before_summing():
    np = pytest.importorskip("numpy")

    class Tape:
        def event_chunks(self):
            yield pl.DataFrame({
                "ts_ns": [0, 10**9, 10**9], "height": [0, 1, 1], "kind": ["add"] * 3,
                "side": ["bid"] * 3, "remove_reason": [None] * 3,
                "size_after": pl.Series([np.int16(20000)] * 3, dtype=pl.Object),
            })

        def blocks(self, depth):
            yield pl.DataFrame({
                "ts_ns": [0, 10**9], "bid_px_0": [100] * 2, "bid_sz_0": [20000, 60000],
                "ask_px_0": [101] * 2, "ask_sz_0": [1000] * 2,
            })

    assert list(from_replay(Tape(), 1))[1]["replenishment_per_s"] == 40000
