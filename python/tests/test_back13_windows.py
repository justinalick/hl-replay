"""Use the checked block span for both the simulation and its report."""

import json
import shutil

import pytest

import hyperghost
from hyperghost import backtest, kit


def archive(path, first, last):
    source = hyperghost.node_fixture_paths()
    files = []
    for stream in ("diffs", "fills"):
        name = f"{stream}.jsonl.gz"
        shutil.copyfile(source[stream], path / name)
        files.append({"stream": stream, "path": name, "from": first, "to": last})
    for name, src in zip(("1260150000.json.gz", "1260160000.json.gz"), source["checkpoints"]):
        shutil.copyfile(src, path / name)
        files.append({"stream": "checkpoint", "path": name})
    (path / "manifest.json").write_text(json.dumps({"market": "SOL", "sz_decimals": 2, "files": files}))
    return {"archive": str(path)}


def test_a_later_manifest_cannot_replay_training_as_a_holdout(tmp_path):
    cfg = {"strategy": "join_touch", "grid": {"size": [0.3]}}
    later = archive(tmp_path, 1260160001, 1260170000)
    with pytest.raises(ValueError, match="archive bounds"):
        backtest.walk_forward({**cfg, "steps": [{"fixture": "SOL"}, later]}, workers=1)
    correct = archive(tmp_path, 1260150001, 1260160000)
    result = backtest.walk_forward({**cfg, "steps": [correct, {"fixture": "xyz:GOLD"}]}, workers=1)
    assert result["windows"][0]["to_block"] == 1260160000
    assert result["runs"][0]["fills"] > 0


def test_latency_study_checks_the_verified_end(tmp_path):
    window = archive(tmp_path, 1260150001, 1260160001)
    with pytest.raises(ValueError, match="archive bounds"):
        backtest.break_even({"strategy": "join_touch", "params": {"size": 0.3},
                            "latencies": [2], "windows": [window]}, workers=1)


@pytest.mark.parametrize("budget, loads", [(0, 2), (128 * 1024 * 1024, 1)])
def test_serial_reuse_is_bounded_and_reporting_does_not_reopen_inputs(monkeypatch, budget, loads):
    original = kit._load
    seen = []

    def load(w):
        seen.append(w)
        return original(w)

    monkeypatch.setattr(kit, "_load", load)
    monkeypatch.setattr(kit, "_PREFLIGHT_BYTES", budget)
    spec = {"paths": hyperghost.node_fixture_paths()}
    got = backtest.break_even({"strategy": "join_touch", "params": {"size": 0.3},
                               "latencies": [1, 2], "windows": [spec]}, workers=1)
    assert seen == [spec] * loads
    assert got["windows"][0]["seed_block"] == 1260150000
    assert got["rows"][1]["net"] == pytest.approx(0.42168)


def test_reloaded_window_must_match_preflight(monkeypatch):
    original = kit._load
    other = original({"fixture": "xyz:GOLD"})
    loads = iter([original({"fixture": "SOL"}), other, other])
    monkeypatch.setattr(kit, "_load", lambda w: next(loads))
    monkeypatch.setattr(kit, "_PREFLIGHT_BYTES", 0)
    with pytest.raises(ValueError, match="bounds"):
        backtest.break_even({"strategy": "join_touch", "params": {"size": 0.3},
                            "latencies": [2], "windows": [{"fixture": "SOL"}]}, workers=1)
