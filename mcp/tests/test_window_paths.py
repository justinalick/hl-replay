from pathlib import Path

import pytest

from hyperghost_mcp.core import SUFFIXES, Refused, Store

FIXTURE = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "oxford"


@pytest.fixture
def linked_window(tmp_path):
    stem = tmp_path / "btc_local"
    paths = {k: stem.with_name(stem.name + suffix) for k, suffix in SUFFIXES.items()}
    for key, path in paths.items():
        try:
            path.symlink_to(FIXTURE / ("btc_20251201_00" + SUFFIXES[key]))
        except OSError as exc:
            pytest.skip(f"Cannot create file symlinks on this system: {exc}")
    return stem, paths


def test_full_path_uses_same_siblings_as_stem(linked_window):
    stem, paths = linked_window
    store = Store()
    expected = store.load(str(stem))
    for path in paths.values():
        assert store.load(str(path)) == expected


def test_linked_diffs_cannot_hide_invalid_sibling_trades(linked_window):
    _, paths = linked_window
    paths["trades"].unlink()
    paths["trades"].write_bytes(b"not a gzip stream")
    with pytest.raises(Refused, match="did not reconcile"):
        Store().load(str(paths["diffs"]))
