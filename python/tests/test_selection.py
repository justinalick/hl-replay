import hl_replay as h
import pytest
from hl_replay.selection import _score, audit


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_selection_sign_and_censoring():
    for first, expected in [(1, 2), (0, -6)]:
        trace = {
            "divisor": 100,
            "marks": [[0, 20000], [1000000, 20004], [2000000, 19988]],
            "orders": [
                {
                    "oid": i,
                    "sign": 1,
                    "actual": 1,
                    "predicted": int(i == first),
                    "excluded": None,
                }
                for i in (0, 1)
            ],
            "actual": [[1, 0, 10000, 1, 1], [0, 1000000, 10000, 1, 2]],
            "predicted": [[first, (1 - first) * 1000000, 10000, 1, 1]],
        }
        row = _score(trace, 1, "fifo", "after", "predicted", 0)
        assert row["actual"]["gross_bps"] == pytest.approx(-2)
        assert row["captured"]["gross_bps"] == pytest.approx(expected)
        assert row["missed"]["lots"] == 1
        assert (
            _score(trace, 3, "fifo", "after", "predicted", 0)["actual"]["gross_bps"]
            is None
        )


def test_holdout(btc):
    row = audit(btc, count=500, horizons=[1000])["horizons_ms"]["1000"]
    assert row["actual"]["lots"] == row["captured"]["lots"] + row["missed"]["lots"] > 0
    assert (
        row["predicted"]["lots"] == row["sim_matched"]["lots"] + row["excess"]["lots"]
    )


def test_strata(btc):
    result = audit(btc, count=500, horizons=[1000], breakdown_ms=1000)
    assert sum(x["sampled"] for x in result["strata"].values()) == 500
    assert (
        sum(x["score"]["actual"]["lots"] for x in result["strata"].values())
        == result["horizons_ms"]["1000"]["actual"]["lots"]
    )


def test_corruption_before_load(tmp_path):
    from hl_replay.selection import score_hour

    (tmp_path / "btc_20251202_06_book_diffs.jsonl.gz").write_bytes(b"wrong")
    with pytest.raises(ValueError, match="digest mismatch"):
        score_hour(tmp_path, "BTC_20251202_06")
