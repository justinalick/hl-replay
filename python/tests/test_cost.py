import pytest
import hl_replay as h
from hl_replay import cost

BOOK = {
    "market": "X",
    "sz_decimals": 0,
    "bids": [["99", "2"], ["98", "3"]],
    "asks": [["101", "2"], ["102", "3"]],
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


def test_real_walk_is_read_only():
    r = h.OxfordReplay(*h.fixture_paths())
    t = 1764547207612373282
    before = r.book_at(time_ns=t)
    result = r.cost("buy", time_ns=t, size="0.002")
    assert result["vwap"] == 90295 and result["market"] == "BTC"
    assert before.equals(r.book_at(time_ns=t))
