"""Scoring identical integer volume must not depend on print fragmentation."""
import pytest

from hyperghost.selection import _score


@pytest.mark.parametrize("allocation", ["fifo", "proportional"])
@pytest.mark.parametrize("clock", ["after", "asof"])
def test_flat_maker_and_fragmented_twin(allocation, clock):
    # Two bids gain 0.1 and 0.2. An ask offsets the full 0.3.
    # The twin prints the same bid quantity all at once.
    trace = dict(
        divisor=10.0, marks=[[0, 202], [1, 202], [1_000_001, 202]],
        orders=[dict(oid=i, excluded=False, actual=3, predicted=3, sign=sign)
                for i, sign in [(1, 1), (2, -1)]],
        actual=[[1, 1, 100, 1, 0], [1, 1, 100, 2, 1], [2, 1, 100, 3, 2]],
        predicted=[[1, 1, 100, 3, 0], [2, 1, 100, 3, 1]],
    )
    result = _score(trace, 1, allocation, clock, "predicted", -1)
    assert result["actual"]["gross"] == result["actual"]["entry"] == 0
    assert result["actual"]["gross_bps"] == 0
    assert result["actual"] == result["predicted"]
    assert result["gross_error"]["timing"] == 0


@pytest.mark.parametrize("sign", [-1, 1])
def test_timing_difference_before_rounding(sign):
    # Both totals round to the same number of dollars. The last lot
    # executed one tick higher in the simulated clock.
    lots = 2**54
    trace = dict(
        divisor=1.0, marks=[[1, 200], [2, 200], [1_000_001, 202], [1_000_002, 204]],
        orders=[dict(oid=1, excluded=False, actual=lots, predicted=lots, sign=sign)],
        actual=[[1, 1, 100, lots, 0]],
        predicted=[[1, 1, 100, lots - 1, 0], [1, 2, 100, 1, 1]],
    )
    score = _score(trace, 1, "fifo", "after", "predicted", 0)
    assert score["gross_error"]["timing"] == sign
    short = _score(trace, 2, "fifo", "after", "predicted", 0)
    assert "gross_error" not in short
    assert short["actual"]["gross"] is None


@pytest.mark.parametrize("sign", [-1, 1])
def test_flat_proportional_share_does_not_round_away_a_timing_gain(sign):
    lots = 2**54
    trace = dict(
        divisor=1.0, marks=[[1, 200], [2, 200], [1_000_001, 202], [1_000_002, 204]],
        orders=[dict(oid=1, excluded=False, actual=lots, predicted=lots, sign=sign),
                dict(oid=2, excluded=False, actual=2, predicted=1, sign=sign)],
        actual=[[1, 1, 100, lots, 0], [2, 1, 101, 1, 1], [2, 1, 101, 1, 2]],
        predicted=[[1, 1, 100, lots - 4, 0], [1, 1, 100, 3, 1],
                   [2, 1, 101, 1, 2], [1, 2, 100, 1, 3]],
    )
    result = _score(trace, 1, "proportional", "after", "predicted", 0)
    assert result["gross_error"]["timing"] == sign


def test_thirds_are_scaled_before_rounding_a_wide_mark():
    trace = dict(
        divisor=1, marks=[[1, 200], [1_000_001, 2**55 + 1]],
        orders=[dict(oid=1, excluded=False, actual=3, predicted=1, sign=1)],
        actual=[[1, 1, 100, 1, 0], [1, 1, 101, 2, 1]],
        predicted=[[1, 1, 101, 1, 0]],
    )
    result = _score(trace, 1, "proportional", "after", "predicted", 0)
    assert result["gross_error"]["timing"] == pytest.approx(-1 / 3)


def test_negative_partial_lot_does_not_round_through_minus_one():
    lots = 2**55
    trace = dict(
        divisor=1, marks=[[1, 200], [1_000_001, 200]],
        orders=[dict(oid=1, excluded=False, actual=lots, predicted=1, sign=1)],
        actual=[[1, 1, 101, 1, 0], [1, 1, 100, lots - 1, 1]],
        predicted=[[1, 1, 100, 1, 0]],
    )
    result = _score(trace, 1, "proportional", "after", "predicted", 0)
    assert result["gross_error"]["timing"] == 1 / lots
