"""A fractional height cannot identify a checkpoint interval."""

import pytest

from test_node_archive_layout import archive, fetch


@pytest.mark.parametrize("blocks", [(1.5, 2), (False, 1), (True, 2), (1, 10000.5), (1, 2.0)])
def test_invalid_height_refused_before_cache_write(tmp_path, archive, blocks):
    with pytest.raises(ValueError, match="block"):
        fetch(tmp_path, archive, blocks)
    assert not (tmp_path / "cache").exists()


def test_integer_like_height_still_selects_a_single_interval(tmp_path, archive):
    class Height:
        def __index__(self):
            return 10001

    assert len(fetch(tmp_path, archive, (Height(), Height()))["diffs"]) == 1
