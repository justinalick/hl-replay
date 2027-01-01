"""A misspelled --only should fail before starting any mirror work."""

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"


@pytest.mark.parametrize("only", ["trade", "trades,btc_order", "", "trades,", "trades,book_diffs"])
def test_only(only, tmp_path, monkeypatch, capsys):
    spec = importlib.util.spec_from_file_location("mirror_oxford", SCRIPT)
    script = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(script)
    started = []
    monkeypatch.setattr(script, "sizes", lambda: dict.fromkeys(script.XZ.values(), 0))
    monkeypatch.setattr(script, "tar_index", lambda *_: [])
    monkeypatch.setattr(script, "mirror_tar", lambda key, *_: started.append(key))
    monkeypatch.setattr(script, "mirror_xz", lambda key, *_: started.append(key))
    monkeypatch.setattr(sys, "argv", [str(SCRIPT), "--out", str(tmp_path), "--plan", "--only", only])
    if only == "trades,book_diffs":
        script.main()
        assert started == ["trades", "book_diffs"]
    else:
        with pytest.raises(SystemExit) as exc:
            script.main()
        assert exc.value.code == 2
        assert "--only" in capsys.readouterr().err
        assert started == []
