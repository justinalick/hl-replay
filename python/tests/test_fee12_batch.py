"""Exact fees and weighted volume for a cut with mixed precision."""

from fractions import Fraction
from types import SimpleNamespace as NS

from hyperghost.rolling_fees import DAY, RollingFees


def test_mixed_decimal_scales_across_midnight():
    lookups = []
    digits = {"X": (4, 2), "Y": (3, 5), "Z": (0, 6)}

    def decimals(market):
        lookups.append(market)
        return digits[market]

    fees = RollingFees([(0, -3, 10), (41, -7, 5)], weights={"Y": 3, "Z": 2})
    x, y, z = (NS(market=m) for m in "XYZ")
    cut = NS(ts_ns=DAY - 1, updated=(), decimals=decimals, new_fills=[
        NS(key=x, price=2, lots=3, liquidity="maker"),
        NS(key=y, price=11, lots=5, liquidity="taker"),
        NS(key=z, price=3, lots=5, liquidity="maker"),
        NS(key=x, price=2, lots=2, liquidity="taker"),
    ])
    fees.on_block(cut)
    assert fees.volume == {0: Fraction(4165, 100)}
    assert fees.rows == [
        (DAY - 1, x, "maker", Fraction(-18, 10**6)),
        (DAY - 1, y, "taker", Fraction(550, 10**8)),
        (DAY - 1, z, "maker", Fraction(-45, 10**6)),
        (DAY - 1, x, "taker", Fraction(40, 10**6)),
    ]
    assert fees.trading == Fraction(-1750, 10**8)
    cut.ts_ns = DAY
    cut.new_fills = []
    fees.on_block(cut)
    assert fees.tier == (41, -7, 5)
    assert set(fees.volume) == {0}
    assert lookups == ["X", "Y", "Z"]
