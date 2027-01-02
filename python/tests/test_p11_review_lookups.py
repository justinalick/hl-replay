import hyperghost as hg
import polars as pl


def test_sparse_and_clustered_review_marks_share_only_valid_quotes(monkeypatch):
    class Tape:
        _coin = "BTC"

        def top_of_book(self):
            return frame

    frame = pl.DataFrame({
        "ts_ns": [0, 4_000_000, 4_000_000],
        "bid_px_0": [99, 101, 109],
        "ask_px_0": [101, 103, 111],
    })
    fill = dict(coin="BTC", side="B", px="100", sz="1", fee="0", feeToken="USDC", oid=1)
    fills = [dict(fill, tid=i, time=t) for i, t in enumerate([1, 2, 1], 1)]

    def review():
        return hg.review(fills, replay=Tape(), horizon_ms=2, tolerance_ms=1)

    expected = review()
    assert [(m["pre_mid"], m["future_mid"]) for m in expected["groups"][0]["marks"]] == [
        (100, 102), (None, 102), (100, 102)
    ]
    frame = pl.concat(
        [frame, pl.DataFrame({
            "ts_ns": list(range(5_000_000, 5_008_192)),
            "bid_px_0": [109] * 8192,
            "ask_px_0": [111] * 8192,
        })]
    )
    original = pl.Series.to_list

    def check(series, *args, **kwargs):
        assert series.name != "ts_ns"
        return original(series, *args, **kwargs)

    monkeypatch.setattr(pl.Series, "to_list", check)
    assert review() == expected
