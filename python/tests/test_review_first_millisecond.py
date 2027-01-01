import hyperghost as h
import polars as pl
import pytest


def test_opening_btc_fill_keeps_its_forward_mark():
    replay = h.OxfordReplay(*h.fixture_paths())
    # First bundled BTC trade, recorded at millisecond precision as in userFills.
    fill = dict(coin="BTC", side="B", time=1764547199867, px="90326.0",
                sz="0.00022", fee="0", feeToken="USDC", tid=1, oid=2)
    top = replay.top_of_book()
    start = fill["time"] * 1_000_000
    assert start < top["ts_ns"][0] < start + 1_000_000
    target = start + 1_000_000_000
    quote = top.filter(pl.col("ts_ns") >= target).row(0, named=True)
    assert quote["ts_ns"] - target <= 500_000_000
    mid = (quote["bid_px_0"] + quote["ask_px_0"]) / 2

    mark = h.review([fill], replay=replay)["groups"][0]["marks"][0]
    assert mark["pre_mid"] is None and mark["effective_spread_bps"] is None
    assert mark["future_mid"] == mid
    assert mark["markout_bps"] == pytest.approx(10_000 * (mid - 90326) / 90326)


@pytest.mark.parametrize("offset", [0, 999_999])
def test_opening_millisecond_excludes_earlier_fills_and_stale_marks(offset):
    class Tape:
        _coin = "BTC"

        def top_of_book(self):
            return pl.DataFrame({
                "ts_ns": [1_000_000 + offset, 3_000_000, 3_000_000, 7_000_000],
                "bid_px_0": [99, 101, 109, 119],
                "ask_px_0": [101, 103, 111, 121],
            })

    fill = dict(coin="BTC", side="B", px="100", sz="1", fee="0", feeToken="USDC", oid=2)
    fills = [dict(fill, tid=i, time=t) for i, t in enumerate([2, 0, 1], 1)]
    marks = h.review(fills, replay=Tape(), horizon_ms=2, tolerance_ms=1)["groups"][0]["marks"]
    assert [(m["pre_mid"], m["future_mid"]) for m in marks] == [
        (100, None),  # First quote after the target is stale.
        (None, None),  # The fill predates the replay, even though its target is covered.
        (None, 102),  # First quote at the target wins the tie.
    ]
