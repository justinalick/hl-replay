"""Maker markouts retain order, float sizes and horizon censoring."""

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD", "BTC"])
def test_native_fills_match_every_maker_row(market, monkeypatch):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    horizons = [1000.0, 0.1, 1000.0, 1e10]
    expected = metrics._markouts(replay.events(), replay.top_of_book(), horizons)
    monkeypatch.setattr(replay, "events", lambda: pytest.fail("exported all events"))
    actual = metrics.markouts(replay, horizons_ms=horizons)
    assert_frame_equal(actual, expected, check_exact=True)
    assert actual.height > 0 and actual["mid_after"].null_count() > 0


def test_no_makers_keeps_schema_and_needs_no_top_of_book(monkeypatch):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    schema = metrics.markouts(replay).schema
    replay._session = replay._session.without_events()
    monkeypatch.setattr(replay, "top_of_book", lambda: pytest.fail("walked a book without fills"))
    empty = metrics.markouts(replay)
    assert empty.is_empty() and empty.schema == schema
    for invalid in [[], [0], [-1]]:
        with pytest.raises(ValueError, match="horizons_ms"):
            metrics.markouts(replay, horizons_ms=invalid)


def test_markouts_preserve_decimal_cutoffs_around_last_quote():
    from decimal import Decimal

    import polars as pl

    class Tape:
        def events(self):
            return pl.DataFrame({
                "ts_ns": [0], "oid": [1], "kind": ["fill"], "side": ["bid"],
                "px": [100], "size_before": [2], "size_after": [1],
            })

        def top_of_book(self):
            return pl.DataFrame({
                "ts_ns": [0, 1_000_000], "bid_px_0": [99, 101], "ask_px_0": [101, 103],
            })

    horizons = [Decimal("0.99999999999999999"), 1, 1.0000001]
    result = metrics.markouts(Tape(), horizons_ms=horizons)
    assert result["mid_after"].to_list() == [100, 102, None]
