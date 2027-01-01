"""Do not repurpose a terminal tape or a partial private database."""

import sqlite3
from contextlib import closing

import pytest

from hg_live.journal import Journal

ACCOUNT = "0x" + "1" * 40


@pytest.mark.parametrize("used", [False, True])
def test_wrong_file_is_unchanged(tmp_path, used):
    path = tmp_path / "tape"
    path.touch(mode=0o600)
    with closing(sqlite3.connect(path)) as db, db:
        db.executescript("""
            CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO metadata VALUES('schema','1');
            CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT,
                coin TEXT, kind TEXT, recv INTEGER, exchange_ms INTEGER,
                payload TEXT, trade_key TEXT);
        """)
        if used:
            db.execute("INSERT INTO events(coin,kind) VALUES('SOL','book')")
    original = path.read_bytes()
    with pytest.raises(ValueError, match="journal"):
        Journal(path, ACCOUNT, "SOL").close()
    assert path.read_bytes() == original


def test_missing_event_table_is_not_recreated_as_an_empty_journal(tmp_path):
    path = tmp_path / "journal"
    with closing(Journal(path, ACCOUNT, "SOL")) as journal:
        journal.append("raw", {"sample": 1})
        journal.db.execute("DROP TABLE events")
    with pytest.raises(ValueError, match="journal"):
        Journal(path, ACCOUNT, "SOL").close()


def test_touched_file_can_still_be_initialized_and_reopened(tmp_path):
    path = tmp_path / "journal"
    path.touch(mode=0o600)
    with closing(Journal(path, ACCOUNT, "SOL")) as journal:
        journal.append("raw", {})
    with closing(Journal(path, ACCOUNT, "SOL")) as journal:
        assert journal.verify(journal.db)[0] == 1
