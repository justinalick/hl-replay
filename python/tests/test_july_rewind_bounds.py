"""A reset between July stretches cannot hide an overlapping holdout."""

import json
from datetime import timedelta

import pytest
from test_july_2026_hours import T0, pieces, window, write  # noqa: F401

from hyperghost import _july2026, backtest, kit


@pytest.mark.parametrize("repeat", [0, 1])
def test_window_bounds_include_both_sides_of_a_reset(tmp_path, pieces, repeat):  # noqa: F811
    dest = write(tmp_path, pieces, 2)
    folder, names = _july2026._names("BTC", T0 + timedelta(hours=1), 3600)
    path = tmp_path / folder / names["manifest"]
    manifest = json.loads(path.read_text())
    manifest.update(first_block=100, last_block=500)
    path.write_text(json.dumps(manifest))

    full, repeated = window(dest), window(dest, repeat, 1)
    with pytest.raises(ValueError, match="repeats blocks"):
        backtest.break_even({"strategy": "join_touch", "params": {"size": 0.01}, "latencies": [1],
                             "windows": [full, repeated]}, workers=1)
    with pytest.raises(ValueError, match="overlap"):
        kit.sweep({"strategy": "join_touch", "grid": {"size": [0.01]}, "train": [full], "test": [repeated]},
                  workers=1)
    assert kit._bounds(full) == ("BTC", 100, kit._bounds(window(dest, 0, 1))[2])
