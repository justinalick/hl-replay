"""The baseline must use the block cadence declared in a sweep."""

import pytest
from hyperghost import kit


def _strategies(value):
    return [
        (kit.JoinTouch, dict(size=1, requote=value), "requote"),
        (kit.InventorySkew, dict(size=1, requote=value), "requote"),
        (kit.PassiveThenCross, dict(side="buy", size=1, limit=100, patience=value), "patience"),
    ]


@pytest.mark.parametrize("bad", [True, 1.9, 0, -1, float("inf")])
def test_reject_invalid_block_counts(bad):
    for strategy, params, field in _strategies(bad):
        with pytest.raises(ValueError, match=field):
            strategy(**params)


@pytest.mark.parametrize("value", [2, 2.0, "2"])
def test_whole_block_counts_remain_valid(value):
    for strategy, params, field in _strategies(value):
        assert getattr(strategy(**params), field) == 2


def test_integer_adapter_is_read_once():
    class Count:
        calls = 0

        def __index__(self):
            self.calls += 1
            return self.calls

    for strategy, params, field in _strategies(None):
        params[field] = Count()
        assert getattr(strategy(**params), field) == 1
        assert params[field].calls == 1
