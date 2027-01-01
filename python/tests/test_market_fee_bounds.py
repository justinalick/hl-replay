"""Rates returned by Markets must be usable by simulate."""

import math
import sys
from pathlib import Path

import pytest

import hyperghost


@pytest.fixture(scope="module")
def markets():
    return hyperghost.Markets(Path(__file__).resolve().parents[2] / "tests/fixtures/markets")


@pytest.mark.parametrize("invalid", [math.nan, math.inf, -math.inf])
def test_refuse_nonfinite_market_rates(markets, invalid):
    for pair in [(invalid, 0.0), (0.0, invalid)]:
        with pytest.raises(ValueError, match="finite"):
            markets.fees("BTC", *pair)


def test_refuse_nonfinite_fee_split_but_keep_finite_rebates(markets):
    maximum = sys.float_info.max
    assert markets.fees("BTC", -maximum, maximum)["taker"] == maximum
    assert markets.fees("xyz:TSLA", -0.0001, 0.0)["maker"] == -0.0001
    with pytest.raises(ValueError, match="finite"):
        markets.fees("xyz:TSLA", 0.0, maximum)
    with pytest.raises(KeyError):
        markets.fees("unknown", math.nan, 0.0)
