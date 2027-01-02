"""A malformed archive slice must not silently select a whole interval."""

import pytest
from test_kit import _two_interval_archive

from hyperghost import backtest


@pytest.mark.parametrize("blocks", [[170, 160], [101, 102, 103], [100.5, 101], [True, 101], [101], "101"])
def test_bad_slice_before_loading(tmp_path, blocks):
    path = _two_interval_archive(tmp_path / "data", {0, 1})
    cfg = {"strategy": "join_touch", "params": {"size": 0.3}, "latencies": [1],
           "windows": [{"archive": str(path), "blocks": blocks}]}
    with pytest.raises(ValueError, match="blocks"):
        backtest.break_even(cfg, workers=1)
