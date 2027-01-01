"""A malformed scale must not replace a usable cached node manifest."""
import hashlib
import json

import pytest

from hyperghost import data


@pytest.mark.parametrize("bad", ["missing", None, True, 2.0, "2", -1, 7])
def test_fetch_checks_perp_scale_before_overwriting_cache(tmp_path, bad):
    day = "2026-12-16"
    source = tmp_path / f"sol-{day}"
    source.mkdir()
    cache = tmp_path / "cache"
    manifest = source / "manifest.json"
    cached = cache / source.name / manifest.name
    files = []

    def add(stream, name, **fields):
        raw = name.encode()
        (source / name).write_bytes(raw)
        files.append(dict(path=name, stream=stream, bytes=len(raw),
                          sha256=hashlib.sha256(raw).hexdigest(), **fields))

    add("diffs", "diffs.gz", **{"from": 1, "to": 10000})
    add("fills", "fills.gz", **{"from": 1, "to": 10000})
    add("checkpoint", "0.gz", height=0)
    add("checkpoint", "10000.gz", height=10000)
    m = dict(format="hyperghost-dataset", version=1, market="SOL", day=day,
             from_block=1, to_block=10000, sz_decimals=2, files=files)
    manifest.write_text(json.dumps(m))
    assert data.fetch_node("SOL", day, cache, base_url=tmp_path)["sz_decimals"] == 2
    original = cached.read_bytes()
    if bad == "missing":
        del m["sz_decimals"]
    else:
        m["sz_decimals"] = bad
    manifest.write_text(json.dumps(m))
    with pytest.raises(data.FetchError, match="sz_decimals"):
        data.fetch_node("SOL", day, cache, base_url=tmp_path, blocks=(1, 1))
    assert cached.read_bytes() == original
