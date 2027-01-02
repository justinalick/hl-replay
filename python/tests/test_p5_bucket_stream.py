"""A bucket uses all fills in its block and only one future fill for lookahead."""

from types import SimpleNamespace

from hyperghost import backtest


def test_bucket_path_streams_positions(monkeypatch):
    marked = []

    def positions(sim):
        yield 0, 1.0, 1.0
        yield 0, 2.0, 3.0
        yield 2, -3.0, 0.0
        assert set(marked) == {0, 1}
        yield 3, -1.0, -1.0

    class Marks:
        def __getitem__(self, i):
            marked.append(i)
            return [11.0, 12.0, None, 14.0][i]

    sim = SimpleNamespace(
        fills={"px": [10.0, 11.0, 13.0, 15.0]},
        pnl={"net": 7.5},
    )
    monkeypatch.setattr(backtest, "_fill_positions", positions)
    monkeypatch.setattr(backtest, "_fees_by_block", lambda sim: {1: 0.5})
    result = backtest._buckets([1, 11, 21, 31], Marks(), sim, [{"ts_ns": 20, "pnl": -1.0}], 10)
    assert result == {0: 1.0, 1: 2.5, 2: 2.0, 3: 1.0}


def test_misordered_fill_cannot_silently_skip_remaining_balances(monkeypatch):
    import pytest

    sim = SimpleNamespace(fills={"px": [10.0, 11.0, 11.0]}, pnl={"net": 0.0})
    positions = [(1, 1.0, 1.0), (0, 1.0, 2.0), (2, -1.0, 1.0)]
    monkeypatch.setattr(backtest, "_fill_positions", lambda sim: iter(positions))
    monkeypatch.setattr(backtest, "_fees_by_block", lambda sim: {})
    with pytest.raises(ValueError, match="fill block"):
        backtest._buckets([1, 11, 21], [10.0] * 3, sim, [], 10)
