import hl_replay as h
import pytest
from hl_replay import review

FILL = {
    "coin": "X",
    "side": "B",
    "parent": "alpha",
    "tid": 1,
    "oid": 2,
    "px": "101",
    "sz": "6",
    "fee": "0.60",
    "feeToken": "USDC",
}
INTENT = {
    "coin": "X",
    "side": "buy",
    "parent": "alpha",
    "target": "10",
    "decision_px": "100",
    "deadline_px": "103",
    "quote": "USDC",
}


def test_review():
    report = review([FILL, FILL], intent=[INTENT])
    assert report["duplicate_rows"] == [2]
    c = report["groups"][0]["costs"]
    assert (c["execution"], c["opportunity"], c["shortfall"], c["shortfall_bps"]) == (
        "6",
        "12",
        "18.6",
        "186",
    )
    assert c["largest_cost"] == "opportunity" and "alpha" not in str(report)
    assert review([FILL])["groups"][0]["costs"] is None
    assert (
        review([dict(FILL, feeToken="HYPE")], intent=[INTENT])["groups"][0]["costs"][
            "shortfall"
        ]
        is None
    )
    partial = review([FILL], intent=[dict(INTENT, deadline_px=None)])["groups"][0][
        "costs"
    ]
    assert partial["execution_with_fees"] == "6.6" and partial["shortfall"] is None
    assert (
        review([dict(FILL, side="A", fee="-0.1")], intent=[dict(INTENT, side="sell")])[
            "groups"
        ][0]["costs"]["shortfall"]
        == "-18.1"
    )
    with pytest.raises(ValueError):
        review([FILL, dict(FILL, sz="1")])
    with pytest.raises(ValueError):
        review([FILL], intent=[dict(INTENT, target="5")])


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_book_review(btc):
    t = btc.top_of_book()["ts_ns"][30] // 1000000
    fill = {
        "coin": "BTC",
        "time": t,
        "side": "B",
        "px": "90250",
        "sz": "0.1",
        "fee": "0",
        "feeToken": "USDC",
        "tid": 1,
        "oid": 2,
    }
    report = h.review([fill], replay=btc)
    m = report["groups"][0]["marks"][0]
    assert m["pre_mid"] and m["future_mid"] and m["markout_bps"] is not None
    assert (
        h.review([dict(fill, time=0)], replay=btc)["groups"][0]["marks"][0]["pre_mid"]
        is None
    )
