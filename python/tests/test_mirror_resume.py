"""Rerun the Oxford mirror CLI against synthetic in-memory range responses."""

import hashlib
import importlib.util
import json
import lzma
import sys
from pathlib import Path

import pytest
from test_data import tar_bytes

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
FIRST, SECOND = "20251201", "20251202"


@pytest.fixture(params=["book_diffs", "trades", "btc_orders"])
def mirror(request, monkeypatch, tmp_path):
    spec = importlib.util.spec_from_file_location("mirror_oxford", SCRIPT)
    script = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(script)
    key = request.param
    pattern = {"book_diffs": "ex{}.gz", "trades": "{}.gz", "btc_orders": "btc_{:02}.data.gz"}[key]
    members = {f"{day}/{pattern.format(hour)}": f"{day} {hour}".encode()
               for day in [FIRST, SECOND] for hour in range(24)}
    body = tar_bytes(members.items())
    if key in script.XZ:
        body = lzma.compress(body, preset=0)
    calls = []

    def read(name, start, end):
        calls.append((start, end))
        return body[start:end + 1]

    monkeypatch.setattr(script, "get_range", read)
    monkeypatch.setattr(script, "sizes", lambda: {name: len(body) for name in script.XZ.values()})
    root = tmp_path / ("orders" if key in script.XZ else key)
    manifest = tmp_path / f"{key}.manifest.json"

    def run(day):
        monkeypatch.setattr(sys, "argv", [str(SCRIPT), "--out", str(tmp_path), "--only", key, "--days", day])
        script.main()
        result = json.loads(manifest.read_text())
        assert result["days"] == [day]
        expected = {m: data for m, data in members.items() if m.startswith(day + "/")}
        assert result["members"] == {
            m: {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()} for m, data in expected.items()
        }
        for m, data in expected.items():
            assert (root / m).read_bytes() == data

    run(FIRST)
    calls.clear()
    return run, calls, root / next(iter(members)), manifest, script


def test_change_dates(mirror):
    run, calls, *_ = mirror
    run(SECOND)
    assert calls


@pytest.mark.parametrize("damage", ["missing", "short", "partial_manifest", "unpublished"])
def test_resume_after_interruption(mirror, damage):
    run, calls, member, manifest, script = mirror
    if damage == "missing":
        member.unlink()
    else:
        member.write_bytes(b"x")
        if damage == "partial_manifest":
            manifest.write_text('{"days":')
        elif damage == "unpublished":
            manifest.unlink()
            if member.parent.parent.name == "orders":
                (manifest.parent / script.XZ["btc_orders"]).write_bytes(b"stale")
    run(FIRST)
    if member.parent.parent.name != "orders":
        assert len(calls) == 1  # only repair one member of the cached tar index


def test_complete_mirror_skips_network(mirror, monkeypatch):
    run, calls, _, manifest, script = mirror
    # Losing the optional header cache should not trigger a full tar walk.
    for index in manifest.parent.glob("*.index.json"):
        index.unlink()
    monkeypatch.setattr(script, "sizes", lambda: pytest.fail("unneeded metadata request"))
    run(FIRST)
    assert not calls
