import pytest
from hyperghost.selection import _score


@pytest.mark.parametrize("clock,offset", [("after", 129), ("asof", 1)])
def test_epoch_mark_on_exact_boundary(clock, offset):
    t = 1_780_000_000_000_000_000 + offset
    trade = [[1, t, 100, 1, 0]]
    trace = {
        "marks": [[t, 200], [t + 1_000_000, 202], [t + 2_000_000, 180]],
        "divisor": 1,
        "orders": [dict(oid=1, excluded=False, actual=1, predicted=1, sign=1)],
        "actual": trade,
        "predicted": trade,
    }
    for horizon in (1, 1.0):
        result = _score(trace, horizon, "fifo", clock, "predicted", 0)
        assert result["actual"]["gross"] == 1
    with pytest.raises(ValueError):
        _score(trace, 0.0000001, "fifo", clock, "predicted", 0)


def test_review_preserves_submillisecond_target_at_epoch():
    import hyperghost
    import polars as pl

    t = 1_780_000_000_001_000_000

    class Tape:
        _coin = "BTC"

        def top_of_book(self):
            return pl.DataFrame({
                "ts_ns": [t - 1, t, t + 123, t + 500],
                "bid_px_0": [99, 99, 100, 80],
                "ask_px_0": [101, 101, 102, 82],
            })

    fill = dict(coin="BTC", tid=1, oid=2, time=t // 1_000_000, side="B",
                px="100", sz="1", fee="0", feeToken="USDC")
    report = hyperghost.review([fill], replay=Tape(), horizon_ms=0.000123, tolerance_ms=0)
    assert report["groups"][0]["marks"][0]["future_mid"] == 101


@pytest.mark.parametrize("sign", [-1, 1])
def test_selection_preserves_half_tick_at_large_price(sign):
    price = 2**52
    trade = [[1, 1, price, 2, 0]]
    trace = {
        "marks": [[0, 2 * price + 1], [1, 2 * price + 2], [1000001, 2 * price + 3]],
        "divisor": 1.0,
        "orders": [dict(oid=1, excluded=False, actual=2, predicted=2, sign=sign)],
        "actual": trade,
        "predicted": trade,
    }
    row = _score(trace, 1, "fifo", "after", "predicted", 0)["actual"]
    assert row["gross"] == 3 * sign
    assert row["entry"] == row["within"] == row["drift"] == sign
