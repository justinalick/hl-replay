"""A partial fetch must not replace a usable manifest with invalid file metadata."""

import pytest

from hyperghost import data
from test_node_archive_layout import NAME, archive, fetch


@pytest.mark.parametrize("field,bad", [
    ("bytes", None), ("bytes", True), ("bytes", -1), ("bytes", 2.5),
    ("sha256", None), ("sha256", "0" * 63), ("sha256", "z" * 64),
])
def test_unselected_member_metadata_checked_before_refresh(tmp_path, archive, field, bad):
    fetch(tmp_path, archive, (1, 1))
    published = tmp_path / "cache" / NAME / "manifest.json"
    before = published.read_bytes()
    if bad is None:
        del archive[4][field]
    else:
        archive[4][field] = bad
    with pytest.raises(data.FetchError, match="manifest.json"):
        fetch(tmp_path, archive, (1, 1))
    assert published.read_bytes() == before
