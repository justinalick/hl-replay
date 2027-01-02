"""Reader limits cannot accidentally become zero or one."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("field", ["max_unverified", "stall_s", "snapshot_every_s"])
def test_reader_limits_require_numbers(tmp_path, field):
    ck = tmp_path / "ck"
    ck.mkdir()
    for name in ("raw_book_diffs", "fills"):
        (tmp_path / f"node_{name}_by_block" / "hourly").mkdir(parents=True)
    for flag in (True, False):
        with pytest.raises(TypeError, match=field):
            hg.Live(tmp_path, ck, {"SOL": 2}, watch=False, **{field: flag})
    hg.Live(tmp_path, ck, {"SOL": 2}, watch=False, **{field: 1})
