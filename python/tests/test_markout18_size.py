"""A displayed maker fill must stay on the market's size grid."""

from decimal import Inexact, localcontext
from fractions import Fraction

import polars as pl
import pytest

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "BTC", "xyz:GOLD"])
def test_maker_sizes_match_exact_displayed_changes(market):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events = replay.events().filter(pl.col("kind") == "fill")
    expected = [
        float(Fraction(str(before)) - Fraction(str(after)))
        for before, after in events.select("size_before", "size_after").iter_rows()
    ]
    native = metrics.markouts(replay, horizons_ms=[1])
    assert len(expected) > 0
    assert native["sz"].to_list() == expected


def test_event_adapter_preserves_a_single_lot_without_context_rounding():
    class Tape:
        def events(self):
            return pl.DataFrame({
                "ts_ns": [1], "oid": [1], "kind": ["fill"], "side": ["ask"],
                "px": [100], "size_before": [135.07], "size_after": [135.06],
            })

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [1], "bid_px_0": [99], "ask_px_0": [101]})

    with localcontext() as context:
        context.prec = 2
        context.traps[Inexact] = True
        result = metrics.markouts(Tape(), horizons_ms=[1])
    assert result["sz"].to_list() == [0.01]


def test_adapter_preserves_float32_lots_and_nonfinite_values():
    from math import isnan

    class FloatTape:
        def events(self):
            return pl.DataFrame({
                "seq": range(6), "ts_ns": range(6), "oid": [1, 1, 2, 2, 3, 3],
                "kind": ["add", "fill"] * 3, "side": ["ask"] * 6, "px": [100] * 6,
                "size_before": [None, 135.06, None, float("inf"), None, float("nan")],
                "size_after": [135.06, 135.05, float("inf"), float("inf"), 1.0, 0.0],
                "remove_reason": [None] * 6,
            }, schema_overrides={"size_before": pl.Float32, "size_after": pl.Float32})

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [1], "bid_px_0": [99], "ask_px_0": [101]})

    values = metrics.markouts(FloatTape(), horizons_ms=[1])["sz"].to_list()
    assert values[0] == 0.01
    assert isnan(values[1]) and isnan(values[2])
