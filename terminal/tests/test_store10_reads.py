"""Large reads should not retain a second copy of every raw payload."""

import sqlite3
from contextlib import closing

from hl_market import store


def test_filtered_page_decodes_as_rows_arrive():
    class StreamingCursor(sqlite3.Cursor):
        def fetchall(self):
            raise AssertionError("buffered raw rows")

    class Tape(sqlite3.Connection):
        def execute(self, *args):
            return self.cursor(factory=StreamingCursor).execute(*args)

    with closing(sqlite3.connect(":memory:", factory=Tape)) as db:
        db.executescript(store.SCHEMA)
        store.append(db, [
            ("BTC" if i % 2 else "ETH", "book", i, i, {"bids": [], "asks": []})
            for i in range(20)
        ])
        first = store.read(db, after=1, until=15, coin="BTC", limit=3)
        assert [e["seq"] for e in first] == [2, 4, 6]
        assert [e["seq"] for e in store.read(db, after=6, until=9)] == [7, 8, 9]
        assert store.read(db, after=20) == []
