import pytest

import hyperghost as hg


def live(tmp_path, decimals=2, **options):
    for name in ("node_raw_book_diffs_by_block", "node_fills_by_block"):
        (tmp_path / name / "hourly").mkdir(parents=True, exist_ok=True)
    return hg.Live(tmp_path, tmp_path, {"SOL": decimals}, watch=False, **options)


@pytest.mark.parametrize("value", [float("inf"), float("-inf"), float("nan"), 1e30])
@pytest.mark.parametrize("name", ["snapshot_every_s", "stall_s", "timeout_s"])
def test_invalid_duration_is_a_python_error(tmp_path, name, value):
    if name == "timeout_s":
        reader = live(tmp_path)
        with pytest.raises(ValueError, match=name):
            reader.wait(value)
        assert reader.wait(0) is False
    else:
        with pytest.raises(ValueError, match=name):
            live(tmp_path, **{name: value})


def test_finite_negative_values_still_use_their_floors(tmp_path):
    assert live(tmp_path, snapshot_every_s=-2, stall_s=-2).wait(-2) is False
