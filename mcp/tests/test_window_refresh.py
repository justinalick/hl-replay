import shutil
from pathlib import Path

import hyperghost
import pytest

from hyperghost_mcp.core import SUFFIXES, Refused, Store


def copy_window(stem):
    for source, suffix in zip(hyperghost.fixture_paths(), SUFFIXES.values(), strict=True):
        shutil.copyfile(source, str(stem) + suffix)


def test_reconcile_again_after_a_stream_changes(tmp_path):
    stem = tmp_path / "btc_refresh"
    copy_window(stem)
    store = Store()
    old = store.load(str(stem))["window"]
    before = store.book(old)
    trades = Path(str(stem) + SUFFIXES["trades"])
    trades.write_bytes(b"broken")
    with pytest.raises(Refused, match="reconcile"):
        store.load(str(stem))
    assert store.book(old) == before
    restored = tmp_path / "restored"
    shutil.copyfile(hyperghost.fixture_paths()[2], restored)
    restored.replace(trades)
    new = store.load(str(trades))["window"]
    assert old != new
    assert store.load(str(stem))["window"] == new
    assert store.book(new)["blocks"] == before["blocks"]
    with pytest.raises(Refused, match="expired"):
        store.get(old)
    shutil.copyfile(hyperghost.fixture_paths()[2], restored)
    restored.replace(trades)
    latest = store.load(str(stem))["window"]
    assert latest not in {old, new}
    assert list(store._windows) == [latest]
    with pytest.raises(Refused, match="expired"):
        store.get(new)


def test_changed_during_replay_is_not_published(tmp_path, monkeypatch):
    stem = tmp_path / "btc_refresh"
    copy_window(stem)
    store = Store()
    replay = hyperghost.OxfordReplay

    def replace_after_read(diffs, *args, **kwargs):
        result = replay(diffs, *args, **kwargs)
        diffs.write_bytes(b"changed")
        return result

    monkeypatch.setattr(hyperghost, "OxfordReplay", replace_after_read)
    with pytest.raises(Refused, match="changed"):
        store.load(str(stem))
    with pytest.raises(Refused, match="load_window first"):
        store.get(stem.name)
