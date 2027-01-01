"""An interrupted Oxford mirror write must leave the previous file intact."""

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


@pytest.mark.parametrize("kind", ["index", "manifest"])
def test_interrupted_metadata_write(mirror, kind, tmp_path, monkeypatch):
    write = Path.write_text
    if kind == "index":
        path = tmp_path / "archive.index.json"
        monkeypatch.setattr(mirror, "get_range", lambda *_: bytes(512))
    else:
        path = tmp_path / "book_diffs.manifest.json"
        path.write_text("previous")

    def interrupt(dest, text):
        write(dest, text[:1])
        raise OSError("short write")

    monkeypatch.setattr(Path, "write_text", interrupt)
    with pytest.raises(OSError, match="short write"):
        if kind == "index":
            mirror.tar_index("archive", tmp_path)
        else:
            members = {f"20251201/ex{hour}.gz": {} for hour in range(24)}
            mirror.finish("book_diffs", "archive", ["20251201"], members, tmp_path)
    if kind == "index":
        assert not path.exists()
    else:
        assert path.read_text() == "previous"


def test_interrupted_order_member(mirror, tmp_path):
    member = "20251201/btc_00.data.gz"
    path = tmp_path / "orders" / member
    path.parent.mkdir(parents=True)
    path.write_bytes(b"previous")
    # A valid xz stream ends halfway through a tar member.
    data = lzma.compress(tar_bytes([(member, b"abcd")])[:514], preset=0)
    archive = tmp_path / mirror.XZ["btc_orders"]
    archive.write_bytes(data)
    with pytest.raises(SystemExit, match="inside a member"):
        mirror.mirror_xz("btc_orders", ["20251201"], tmp_path, None, len(data))
    assert path.read_bytes() == b"previous"
    assert not (tmp_path / "btc_orders.manifest.json").exists()
