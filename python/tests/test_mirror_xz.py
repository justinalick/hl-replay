"""Order archives can contain more than one xz stream in the same file."""

import hashlib
import importlib.util
import json
import lzma
from pathlib import Path

import pytest
from test_data import tar_bytes


@pytest.mark.parametrize("split", [None, 257, 513, 1024, 2048])
def test_xz_stream_boundaries(split, tmp_path):
    path = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
    spec = importlib.util.spec_from_file_location("mirror_oxford", path)
    script = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(script)
    day = "20251201"
    members = {f"{day}/btc_{h:02}.data.gz": f"hour {h}".encode() for h in range(24)}
    raw = tar_bytes([*members.items(), ("20251202/btc_00.data.gz", b"later")])
    parts = [raw] if split is None else [raw[:split], raw[split:]]
    data = (bytes(8) if split == 2048 else b"").join(lzma.compress(part, preset=0) for part in parts)
    (tmp_path / script.XZ["btc_orders"]).write_bytes(data)
    script.mirror_xz("btc_orders", [day], tmp_path, None, len(data))
    manifest = json.loads((tmp_path / "btc_orders.manifest.json").read_text())
    expected = {name: {"bytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
                for name, payload in members.items()}
    assert manifest["members"] == expected
    for name, payload in members.items():
        assert (tmp_path / "orders" / name).read_bytes() == payload
    assert not (tmp_path / "orders" / "20251202").exists()
