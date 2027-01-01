"""A block horizon counts recorded closes even when they lack a usable time."""

import pytest

from hl_market.quality import Market


def tick(market, seq, t, kind="book", px=100):
    data = (
        {"bids": [[px - 1, 1]], "asks": [[px + 1, 1]]}
        if kind == "book"
        else {"side": "A", "sz": 1, "px": px}
    )
    market.step(dict(seq=seq, kind=kind, exchange_ms=t, data=data), "exchange_ms")


@pytest.mark.parametrize("timestamp", [None, 8, 10])
@pytest.mark.parametrize("metric", ["liquidity", "toxicity"])
def test_recorded_closes_do_not_slide_past_unavailable_endpoints(metric, timestamp):
    market = Market(metric, (1, 2), 100, 0, 200, mark_policy="block")
    tick(market, 1, 10, "trade")
    tick(market, 2, 10)  # trade's own native close
    tick(market, 3, timestamp, px=101)
    tick(market, 4, 20, px=102)
    first, second = market.results()
    if timestamp == 10:
        assert first["expired"] == 0
        assert first["matured"] == (1 if metric == "toxicity" else 2)
    else:
        assert first["expired"] == 1
        assert first["matured"] == 0
    assert second["matured"] == 1
    if metric == "toxicity":
        assert second["weighted_net_bps"] == 200


def test_missing_close_invalidates_previous_block_proxy():
    market = Market("toxicity", (1,), 100, 0, 200, mark_policy="block")
    tick(market, 1, 10)
    tick(market, 2, None)
    tick(market, 3, 20, "trade")
    tick(market, 4, 20)
    tick(market, 5, 30)
    result, = market.results()
    assert result["matured"] == 1
    assert result["paired_prints"] == 0
