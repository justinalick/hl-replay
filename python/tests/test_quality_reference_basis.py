from decimal import localcontext
from fractions import Fraction

import polars as pl
import pytest

from hyperghost.research import quality


class Market:
    _coin = "SOL"

    def __init__(self, mid):
        self.mid = mid

    def top_of_book(self):
        return pl.DataFrame({"ts_ns": [1, 2], "bid_px_0": [1, 1], "ask_px_0": [2, 2]})

    def cost(self, *args, **kwargs):
        return {"mid": self.mid}


@pytest.mark.parametrize("mid, px, multiplier, expected", [
    ("53.8725", 0.0538725, 1000, 0),
    ("3674.35", 36743.5, 0.1, 0),
    ("10000000000000001", 10**16, 1, 1e-12),
    ("9999999999999999", 10**16, 1, -1e-12),
    ("1.5", Fraction(1, 3), Fraction(9, 2), 0),
])
def test_basis_uses_displayed_units_before_division(mid, px, multiplier, expected):
    with localcontext() as ctx:
        ctx.prec = 3
        result = quality(Market(mid), budget=1, samples=1, multiplier=multiplier,
                         reference=[{"ts_ns": 1, "px": px}])
    observation = result["observations"][0]
    assert observation["reference_state"] == "valid"
    assert observation["basis_bps"] == expected


def test_numeric_enum_prices_are_still_accepted():
    from enum import Enum

    class Price(float, Enum):
        PAR = 100.0

    obs = quality(Market("100"), budget=1, samples=1,
                  reference=[{"ts_ns": 1, "px": Price.PAR}])["observations"][0]
    assert obs["basis_bps"] == 0


def test_display_format_cannot_replace_the_numeric_value():
    class Rounded(float):
        def __str__(self):
            return "0"

    obs = quality(Market("100"), budget=1, samples=1,
                  reference=[{"ts_ns": 1, "px": Rounded(100)}])["observations"][0]
    assert obs["basis_bps"] == 0
