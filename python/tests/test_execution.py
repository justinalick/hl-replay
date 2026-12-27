import csv
import io

import pytest
from hyperghost import benchmark, cost, review

BOOK = {
    "market": "X",
    "sz_decimals": 0,
    "bids": [["99", "2"], ["98", "3"]],
    "asks": [["101", "2"], ["102", "3"]],
}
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


def test_cost():
    r = cost("buy", book=BOOK, size=4, fee_bps=3)
    assert float(r["quote"]) == 406 and r["vwap"] == 101.5
    assert r["cost_mid_bps"] == pytest.approx(150) and r["fee_quote"] == pytest.approx(
        0.1218
    )
    assert float(cost("buy", book=BOOK, size=4, limit=101)["remaining_size"]) == 2
    assert float(cost("buy", book=BOOK, quote_budget=250)["remaining_budget"]) == 48
    assert cost("sell", book=BOOK, size=4)["cost_mid_bps"] == pytest.approx(150)
    assert cost("buy", book=dict(BOOK, bids=[]), size=4)["mid"] is None
    assert cost("buy", book=dict(BOOK, asks=[]), size=4)["vwap"] is None
    for args in [{"size": "0.5"}, {"size": 0}, {"size": 2, "quote_budget": 1}]:
        with pytest.raises(ValueError):
            cost("buy", book=BOOK, **args)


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


def test_pack(tmp_path):
    hours = list(csv.DictReader(io.StringIO(benchmark())))
    files = list(csv.DictReader(io.StringIO(benchmark("inputs"))))
    assert len(hours) == 120 and len(files) == 360
    name = files[0]["extract"]
    (tmp_path / name).write_bytes(b"corrupt")
    inventory = benchmark("verify", directory=tmp_path)
    assert inventory["mismatches"] == [name] and len(inventory["missing"]) == 359
