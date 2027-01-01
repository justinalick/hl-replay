"""Different recorded prices need not have distinct binary floats."""

import pytest
from hl_market.quality import Market, book


@pytest.mark.parametrize("side", ["bids", "asks"])
@pytest.mark.parametrize("same", [True, False])
def test_overlap_preserves_exact_price_identity(side, same):
    market = Market("liquidity", (1,), 0, 0, 10)
    for n in (0, 1):
        data = dict(bids=[["99.99", 1], ["99", 2]], asks=[["100.01", 1], ["101", 2]])
        data[side][0][0] = (
            "100.0000000000000010" if same or not n else "100.000000000000002"
        )
        market.step(dict(seq=n+1, recv=n, kind="book", data=data), "recv")
    report = next(market.results())
    assert report[side + "_overlap"] == int(same)
    assert report[side + "_unobserved_share"] == 0


def test_valid_narrow_spread_is_not_a_crossed_book():
    data = dict(bids=[["100", 1]], asks=[["100.000000000000001", 1]])
    assert book(data)["spread_bps"] > 0
    assert book(dict(bids=data["asks"], asks=data["bids"])) is None


def test_narrow_spread_midpoint_stays_between_quotes():
    market = Market("toxicity", (1,), 0, 0, 10)
    bid, ask = str(10**28 + 1), str(10**28 + 3)
    trade = dict(side="A", px=bid, sz="1")
    close = dict(bids=[[bid, 1]], asks=[[ask, 1]])
    market.step(dict(seq=1, recv=0, kind="trade", data=trade), "recv")
    market.step(dict(seq=2, recv=1, kind="book", data=close), "recv")
    assert next(market.results())["positive_fraction"] == 1
