"""A report cannot identify files using a manifest read after the run."""
import hashlib
import json
from pathlib import Path

import pytest

from hyperghost import backtest, kit
from test_back13_windows import archive


@pytest.mark.parametrize("sweep", [True, False])
def test_archive_provenance_precedes_the_simulation(tmp_path, monkeypatch, sweep):
    spec = archive(tmp_path, 1260150001, 1260160000)
    manifest = Path(spec["archive"]) / "manifest.json"
    expected = kit._resolved(spec, "train")
    original = kit._map

    def change_after_read(*args, **kwargs):
        rows = original(*args, **kwargs)
        data = json.loads(manifest.read_text())
        # Add a real digest to the initially unhashed fixture. A bogus
        # digest now fails verification instead of naming a new revision.
        entry = data["files"][0]
        entry["sha256"] = hashlib.sha256((manifest.parent / entry["path"]).read_bytes()).hexdigest()
        manifest.write_text(json.dumps(data))
        return rows

    monkeypatch.setattr(kit, "_map", change_after_read)
    other = {"fixture": "xyz:GOLD"}
    cfg = {"strategy": "join_touch", "grid": {"size": [0.3]}}
    if sweep:
        result = kit.sweep(dict(cfg, train=[spec], test=[other]), workers=1)
    else:
        result = backtest.walk_forward(dict(cfg, steps=[spec, other]), workers=1)
    assert kit._resolved(spec, "train")["files_sha256"] != expected["files_sha256"]
    assert result["windows"][0]["files_sha256"] == expected["files_sha256"]
