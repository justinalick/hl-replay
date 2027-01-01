"""Opening an incompatible file for recording must not initialize or relabel it."""

import sqlite3
from contextlib import closing

import pytest
from hl_market import store


@pytest.mark.parametrize("version", [None, "2"])
def test_recorder_refuses_existing_non_tapes_before_mutating(tmp_path, version):
    path = tmp_path / "db"
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("CREATE TABLE notes(id INTEGER)")
        db.execute("INSERT INTO notes VALUES(42)")
        if version:
            db.execute("CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT)")
            db.execute("INSERT INTO metadata VALUES('schema',?)", (version,))
    before = path.read_bytes()
    with pytest.raises(ValueError, match="unsupported tape"):
        store.open_db(path, True).close()
    assert path.read_bytes() == before


def test_empty_touched_file_and_existing_recording(tmp_path):
    path = tmp_path / "db"
    path.touch()
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("ETH", "gap", 10, None, {})])
    with closing(store.open_db(path, True)) as db:
        assert store.read(db)[0]["recv"] == 10


def test_failed_bootstrap_does_not_leave_a_partial_tape(tmp_path, monkeypatch):
    path = tmp_path / "db"
    with monkeypatch.context() as m:
        m.setattr(store, "SCHEMA", store.SCHEMA + "SELECT * FROM missing;")
        with pytest.raises(sqlite3.OperationalError, match="missing"):
            store.open_db(path, True)
    with closing(sqlite3.connect(path)) as db:
        assert not db.execute("SELECT 1 FROM sqlite_master").fetchone()
    with closing(store.open_db(path, True)) as db:
        assert not store.read(db)
