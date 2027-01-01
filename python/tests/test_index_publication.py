"""Index publication must leave a usable bundled index if a write fails."""

import io
import json
import runpy
import shutil
import sys
import urllib.request
from pathlib import Path

import pytest


@pytest.mark.parametrize("interrupt", [True, False])
def test_publish(tmp_path, monkeypatch, interrupt):
    repo = Path(__file__).resolve().parents[2]
    script = tmp_path / "scripts" / "index_july_2026.py"
    script.parent.mkdir()
    shutil.copy(repo / "scripts" / script.name, script)
    package = tmp_path / "python" / "hyperghost"
    package.mkdir(parents=True)
    shutil.copy(repo / "python" / "hyperghost" / "_july2026.py", package)
    index = package / "july2026_index.json"
    index.write_text('{"previous":true}')
    work = tmp_path / "work"
    work.mkdir()
    monkeypatch.setattr(sys, "path", sys.path.copy())
    commands = runpy.run_path(str(script))
    for archive in commands["ARCHIVES"]:
        (work / f"{archive}.tsv").write_text("./20260701/0.jsonl.xz\t0\t4\nend\t1024\t0\n")
    (work / "starts.tsv").write_text("2026070100\t0.0\n")
    monkeypatch.setattr(urllib.request, "urlopen", lambda *_a, **_kw: io.BytesIO(b'{"truncated":[]}'))
    monkeypatch.setattr(sys, "argv", [str(script), str(work), "--write"])
    if interrupt:
        write = Path.write_text

        def fail(path, value, **kwargs):
            write(path, value[:5], **kwargs)
            raise OSError("disk full")

        monkeypatch.setattr(Path, "write_text", fail)
        with pytest.raises(OSError, match="disk full"):
            runpy.run_path(str(script), run_name="__main__")
        assert json.loads(index.read_bytes()) == {"previous": True}
    else:
        runpy.run_path(str(script), run_name="__main__")
        assert json.loads(index.read_bytes())["record"] == commands["RECORD"]
    assert {p.name for p in package.iterdir()} <= {index.name, "_july2026.py", "__pycache__"}
