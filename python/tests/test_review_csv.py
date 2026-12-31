import polars as pl
import pytest
import hyperghost as h


class Tape:
    _coin = "BTC"

    def top_of_book(self):
        return pl.DataFrame({
            "ts_ns": [0, 1_001_000_000],
            "bid_px_0": [99, 101],
            "ask_px_0": [101, 103],
        })


def test_trimmed_csv_and_optional_time_use_native_record_numbers(tmp_path):
    path = tmp_path / "fills.csv"
    row = "BTC, B, 100, 1, 0, USDC, 1, 2, 1\n"
    path.write_text(
        "coin ,side ,px ,sz ,fee ,feeToken ,tid ,oid ,time \n"
        + row + row + "BTC,B,100,1,0,USDC,3,4,\n"
    )
    plain = h.review(path)
    marked = h.review(path, replay=Tape())
    assert plain["duplicate_rows"] == marked["duplicate_rows"] == [2]
    first, last = marked["groups"][0]["marks"]
    assert (first["pre_mid"], first["future_mid"]) == (100, 102)
    assert last["row"] == 3 and last["future_mid"] is None
    assert "records" not in marked and "marks" not in plain["groups"][0]


@pytest.mark.parametrize("time", [1.75, True, -1, "0_1"])
def test_review_does_not_coerce_exchange_time(time):
    fill = dict(coin="BTC", side="B", tid=1, oid=2, px="100", sz="1",
                fee="0", feeToken="USDC", time=time)
    # int(1.75) made a quote at 1001 ms qualify for the 1001.75 ms horizon.
    with pytest.raises(ValueError, match="time"):
        h.review([fill], replay=Tape(), horizon_ms=1000, tolerance_ms=0)
