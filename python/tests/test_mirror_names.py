"""The Oxford mirror requires one canonical member per selected hour."""

import importlib.util
import json
import lzma
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from test_data import tar_bytes

DAY = "20251201"


@pytest.fixture
def mirror():
    path = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
    spec = importlib.util.spec_from_file_location("mirror_oxford", path)
    script = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(script)
    return script


@pytest.mark.parametrize("key", ["book_diffs", "trades", "btc_orders"])
@pytest.mark.parametrize("problem", ["hour", "nested", "duplicate"])
def test_invalid_member(mirror, tmp_path, monkeypatch, key, problem):
    pattern = {"book_diffs": "ex{}.gz", "trades": "{}.gz", "btc_orders": "btc_{:02}.data.gz"}[key]
    names = [f"{DAY}/{pattern.format(h)}" for h in range(24)]
    if problem == "hour":
        names[0] = f"{DAY}/{pattern.format(24)}"
    elif problem == "nested":
        names[0] = f"{DAY}/extra/{pattern.format(0)}"
    else:
        names.append(names[0])
    raw = tar_bytes([(name, b"new") for name in names])
    root = tmp_path / ("orders" if key in mirror.XZ else key)
    previous = root / names[0]
    if problem != "duplicate":
        previous.parent.mkdir(parents=True)
        previous.write_bytes(b"previous")
    monkeypatch.setattr(mirror, "get_range", lambda name, start, end: raw[start:end + 1])
    with ThreadPoolExecutor(2) as pool, pytest.raises(SystemExit):
        if key in mirror.XZ:
            data = lzma.compress(raw, preset=0)
            (tmp_path / mirror.XZ[key]).write_bytes(data)
            mirror.mirror_xz(key, [DAY], tmp_path, pool, len(data))
        else:
            mirror.mirror_tar(key, [DAY], tmp_path, pool)
    if problem != "duplicate":
        assert previous.read_bytes() == b"previous"
    assert not (tmp_path / f"{key}.manifest.json").exists()


@pytest.mark.parametrize("day", ["2025121", "2025120X", "２０２５１２０１"])
def test_invalid_day(mirror, tmp_path, day):
    with pytest.raises(SystemExit, match="YYYYMMDD"):
        mirror.complete("trades", [day], tmp_path)


def test_rejected_orders_and_cache(mirror, tmp_path):
    members = [(f"{DAY}/btc_{h:02}.data.gz", b"x") for h in range(24)]
    rejected = f"{DAY}/btc_00_rejected.data.gz"
    raw = tar_bytes([*members, (rejected, b"r")])
    data = lzma.compress(raw, preset=0)
    (tmp_path / mirror.XZ["btc_orders"]).write_bytes(data)
    mirror.mirror_xz("btc_orders", [DAY], tmp_path, None, len(data))
    assert not (tmp_path / "orders" / rejected).exists()
    assert mirror.complete("btc_orders", [DAY], tmp_path)
    path = tmp_path / "btc_orders.manifest.json"
    result = json.loads(path.read_text())
    result["members"][rejected] = {"bytes": 1}
    path.write_text(json.dumps(result))
    assert not mirror.complete("btc_orders", [DAY], tmp_path)
