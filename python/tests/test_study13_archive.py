"""Archive descriptions cannot make a training recording appear held out."""

import json
from pathlib import Path
from types import SimpleNamespace

import pytest

import hyperghost
from hyperghost import data, kit


def test_renamed_gold_recording_cannot_pass_as_later_test(tmp_path):
    paths = hyperghost.node_fixture_paths("xyz:GOLD")
    files = []
    for kind in ("diffs", "fills", "statuses", "checkpoints"):
        for source in paths[kind] if kind == "checkpoints" else [paths[kind]]:
            name = Path(source).name
            (tmp_path / name).symlink_to(source)
            files.append({"stream": "checkpoint" if kind == "checkpoints" else kind, "path": name,
                          "from": 1260590001, "to": 1260600000})
    manifest = {"market": paths["coin"], "sz_decimals": paths["sz_decimals"], "files": files}
    (tmp_path / "manifest.json").write_text(json.dumps(manifest))
    config = {"strategy": "join_touch", "grid": {"size": [1]},
              "train": [{"fixture": "xyz:GOLD"}], "test": [{"archive": str(tmp_path)}]}
    with pytest.raises(ValueError, match="bounds"):
        kit.sweep(config, workers=1)
    # The same recording with accurate bounds is fine after SOL.
    for entry in files:
        entry.update({"from": 1260580001, "to": 1260590000})
    (tmp_path / "manifest.json").write_text(json.dumps(manifest))
    result = kit.sweep({**config, "train": [{"fixture": "SOL"}]}, workers=1)
    assert result["windows"][1]["seed_block"] == 1260580000
    assert result["test"][0]["blocks"] > 0


def test_stream_rejects_gaps_and_bounds_mismatches_before_yield(monkeypatch):
    def window(lo, hi, coin="X"):
        return SimpleNamespace(_coin=coin, _session=SimpleNamespace(node_bounds=(lo, hi)))

    first = window(1, 3)
    for second in (window(3, 5), window(3, 4), window(3, 6), window(4, 5), window(3, 5, "Y")):
        monkeypatch.setattr(data, "node_segments", lambda paths: iter([first, second]))
        rows = kit._checked_segments({"diffs": ["a", "b"]}, ("X", 1, 5))
        assert next(rows) is first
        if second._session.node_bounds == (3, 5) and second._coin == "X":
            assert list(rows) == [second]
        else:
            with pytest.raises(ValueError, match="bounds"):
                next(rows)


def test_verified_segment_can_be_freed_before_loading_the_next(monkeypatch):
    import gc
    import weakref

    class Segment:
        _coin = "X"

        def __init__(self, start):
            self._session = SimpleNamespace(node_bounds=(start, start + 1))

    def source(paths):
        first = Segment(1)
        old = weakref.ref(first)
        yield first
        del first
        gc.collect()
        assert old() is None
        yield Segment(2)

    monkeypatch.setattr(data, "node_segments", source)
    stream = kit._checked_segments({"diffs": ["a", "b"]}, ("X", 1, 3))
    assert next(stream)._session.node_bounds == (1, 2)
    assert next(stream)._session.node_bounds == (2, 3)
