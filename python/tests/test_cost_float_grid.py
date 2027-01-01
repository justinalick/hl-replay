from decimal import localcontext
from math import inf, nextafter

import pytest

import hyperghost as hg
from hyperghost.research import quality


def test_bitcoin_lot_in_float_notation_keeps_the_exact_grid():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    expected = replay.cost("buy", time_ns=start, size="0.00001")
    with localcontext() as ctx:
        ctx.prec = 1
        assert replay.cost("buy", time_ns=start, size=0.00001) == expected
        for size in (nextafter(0.00001, inf), 0.000001, "1e-5"):
            with pytest.raises(ValueError, match="invalid base size"):
                replay.cost("buy", time_ns=start, size=size)


def test_float_quote_budget_matches_decimal_across_native_cost_paths():
    replay = hg.NodeReplay(**hg.node_fixture_paths("SOL"))
    heights = list(replay._session.node_bounds)
    assert replay.cost_series("buy", blocks=heights, quote_budget=0.000001) == replay.cost_series(
        "buy", blocks=heights, quote_budget="0.000001"
    )
    for samples in (1, 2):
        rows = quality(replay, budget=0.000001, samples=samples)["observations"]
        assert [row["cost"]["remaining_budget"] for row in rows] == ["0.000001"] * samples
    with pytest.raises(ValueError, match="invalid quote budget"):
        replay.cost_series("buy", blocks=heights, quote_budget=0.0000001)


def test_float_price_limit_matches_decimal_for_subcent_tick():
    book = dict(market="X", sz_decimals=0, bids=[["0.000008", "2"]], asks=[["0.000009", "2"]])
    assert hg.cost("buy", size=1, limit=0.000009, book=book) == hg.cost(
        "buy", size=1, limit="0.000009", book=book
    )
