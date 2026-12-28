import sqlite3
from contextlib import closing

import pytest
from hl_market.__main__ import main


def run(monkeypatch, capsys, *argv):
    monkeypatch.setattr("sys.argv", ["hl-market", *argv])
    with pytest.raises(SystemExit) as end:
        main()
    return end.value.code, capsys.readouterr().err


@pytest.mark.parametrize("command", ["status", "export", "scan"])
def test_missing_tape_is_a_usage_error(tmp_path, monkeypatch, capsys, command):
    tape = tmp_path / "missing.db"
    extra = [str(tmp_path / "out.jsonl")] if command == "export" else []
    code, err = run(monkeypatch, capsys, command, str(tape), *extra)
    assert code == 2
    assert "hl-market: error: unable to open database file" in err
    assert not tape.exists()


def test_file_that_is_not_a_tape_is_a_usage_error(tmp_path, monkeypatch, capsys):
    text = tmp_path / "notes.db"
    text.write_bytes(b"not a database " * 100)
    code, err = run(monkeypatch, capsys, "status", str(text))
    assert code == 2
    assert "hl-market: error: file is not a database" in err

    other = tmp_path / "other.db"
    with closing(sqlite3.connect(other)) as db:
        db.execute("CREATE TABLE t(x)")
        db.commit()
    code, err = run(monkeypatch, capsys, "status", str(other))
    assert code == 2
    assert "hl-market: error: no such table: metadata" in err
