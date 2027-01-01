"""Validate both the range-walked index and the local xz header stream."""

import importlib.util
import lzma
from pathlib import Path

import pytest
from test_data import tar_bytes


@pytest.fixture
def mirror():
    path = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
    spec = importlib.util.spec_from_file_location("mirror_oxford", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_corrupt_header_not_cached(mirror, tmp_path, monkeypatch):
    archive = tar_bytes([("20251201/0.gz", b"trade")]).replace(b"0.gz", b"1.gz", 1)
    monkeypatch.setattr(mirror, "get_range", lambda name, start, end: archive[start:end + 1])
    with pytest.raises(SystemExit, match="checksum"):
        mirror.tar_index("trades", tmp_path)
    assert not (tmp_path / "trades.index.json").exists()


def test_corrupt_order_hour_not_extracted(mirror, tmp_path):
    members = [(f"20251201/btc_{h:02}.data.gz", str(h).encode()) for h in range(24)]
    # A single changed digit still leaves 24 distinct members.
    archive = lzma.compress(tar_bytes(members).replace(b"btc_00.", b"btc_40.", 1), preset=0)
    (tmp_path / mirror.XZ["btc_orders"]).write_bytes(archive)
    with pytest.raises(SystemExit, match="checksum"):
        mirror.mirror_xz("btc_orders", ["20251201"], tmp_path, None, len(archive))
    assert not (tmp_path / "orders" / "20251201" / "btc_40.data.gz").exists()


def test_ustar_paths_and_end_marker(mirror, tmp_path, monkeypatch):
    name = "20251201/0.gz"
    other = "x" * 99 + "/" + name
    archive = tar_bytes([(other, b"x"), (name, b"ok")])
    monkeypatch.setattr(mirror, "get_range", lambda name, start, end: archive[start:end + 1])
    assert mirror.tar_index("trades", tmp_path) == [[other, 512, 1], [name, 1536, 2]]
