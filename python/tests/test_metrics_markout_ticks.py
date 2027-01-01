from decimal import localcontext

import polars as pl
import pytest

from hyperghost import metrics


@pytest.mark.parametrize("side", ["bid", "ask"])
def test_maker_at_decimal_midpoint_has_no_directional_gain(side):
    # Values observed in the SOL recording.
    top = pl.DataFrame({"ts_ns": [1_000_000], "bid_px_0": [53.866], "ask_px_0": [53.868]})
    with localcontext() as ctx:
        ctx.prec = 3
        rows = metrics._markout_rows([(0, 1, side, 53.867, 1)], top, [1])
    assert rows["mid_after"].item() == 53.867
    assert rows["markout_bps"].item() == 0


@pytest.mark.parametrize("side, sign", [("bid", 1), ("ask", -1)])
def test_maker_keeps_half_tick_when_display_mid_rounds_to_fill(side, sign):
    px = 2**53
    top = pl.DataFrame({"ts_ns": [1_000_000], "bid_px_0": [px], "ask_px_0": [px + 1]})
    rows = metrics._markout_rows([(0, 1, side, px, 1)], top, [1])
    assert rows["mid_after"].item() == float(px)
    assert rows["markout_bps"].item() == sign * 5000 / px
