import hl_replay as h
import pytest
from hl_replay.policies import compare


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_policy(btc):
    rows = compare(btc, side="buy", size=0.002, limit=90500, start=30, deadline=60)[
        "rows"
    ]
    assert rows[0]["filled"] == 0.002 and rows[3]["filled"] == 0
    assert rows[3]["shortfall"] == pytest.approx(0.029)
    assert all(x["residual"] >= 0 and (x["vwap"] or 0) <= 90500 for x in rows)


def test_paired(btc):
    from hl_replay.policies import paired

    study = paired(btc, [(30, 60), (31, 61)], side="buy", size=0.002, limit=90500)
    assert all(x["p95_bps"] >= x["median_bps"] for x in study["summary"])
