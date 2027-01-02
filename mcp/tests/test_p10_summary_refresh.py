"""Preparing the summary is also part of loading a window."""

import shutil

import hyperghost
import pytest

from hyperghost_mcp.core import Refused, Store, SUFFIXES, Window


def test_replacement_during_summary(tmp_path, monkeypatch):
    for path, suffix in zip(hyperghost.fixture_paths(), SUFFIXES.values(), strict=True):
        shutil.copyfile(path, tmp_path / ("btc_local" + suffix))
    store = Store()
    stem = str(tmp_path / "btc_local")
    old = store.load(stem)["window"]
    trades = tmp_path / ("btc_local" + SUFFIXES["trades"])
    shutil.copyfile(hyperghost.fixture_paths()[2], trades)
    top = Window.top

    def change(self, depth):
        frame = top(self, depth)
        trades.write_bytes(b"interrupted replacement")
        return frame

    with monkeypatch.context() as patch:
        patch.setattr(Window, "top", change)
        with pytest.raises(Refused, match="changed"):
            store.load(stem)
    assert store.book(old)["window"] == old
    shutil.copyfile(hyperghost.fixture_paths()[2], trades)
    assert store.load(stem)["window"] != old
    with pytest.raises(Refused, match="expired"):
        store.book(old)
