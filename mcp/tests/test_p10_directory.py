"""Rotating a current-window directory is a refresh of the caller's stem."""

import shutil

import hyperghost
import pytest

from hyperghost_mcp.core import Refused, Store, SUFFIXES


def test_rotate_parent(tmp_path, monkeypatch):
    store = Store()
    for name in ("prior", "latest"):
        root = tmp_path / name
        root.mkdir()
        for path, suffix in zip(hyperghost.fixture_paths(), SUFFIXES.values(), strict=True):
            shutil.copyfile(path, root / ("btc_local" + suffix))
    current = tmp_path / "current"
    try:
        current.symlink_to(tmp_path / "prior", target_is_directory=True)
    except OSError as exc:
        pytest.skip(f"no symlink support: {exc}")
    monkeypatch.setenv("HYPERGHOST_DATA", str(current))
    old = store.load("btc_local")["window"]
    other = store.load(str(tmp_path / "latest" / "btc_local"))["window"]
    current.unlink()
    with pytest.raises(Refused, match="missing"):
        store.load("btc_local")
    assert store.get(old).id == old
    current.symlink_to(tmp_path / "latest", target_is_directory=True)
    fresh = store.load("btc_local" + SUFFIXES["statuses"])["window"]
    assert fresh != old
    assert store.get(other).id == other
    assert store.load("btc_local")["window"] == fresh
    with pytest.raises(Refused, match="expired"):
        store.book(old)
