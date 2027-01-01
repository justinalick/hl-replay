"""Retention between pages must not splice two views of the same tape."""

from contextlib import closing

import pytest
from hl_market import observatory, store


@pytest.mark.parametrize("follow", [True, False])
def test_retention_cannot_remove_an_unread_page(tmp_path, monkeypatch, follow):
    path = tmp_path / "tape"
    trade = ("X", "trade", 1, 1, dict(px=100, sz=1, tid=1, side="B"))
    quote = ("X", "book", 2, 2, dict(bids=[[99, 1]], asks=[[101, 1]]))
    with closing(store.open_db(path, True)) as writer, closing(store.open_db(path)) as db:
        store.append(writer, [trade, quote])
        read = store.read

        def pages(conn, after, end, coin):
            rows = read(conn, after, end, coin, limit=1)
            if not after:
                store.prune(writer, 3)
            return rows

        monkeypatch.setattr(store, "read", pages)
        monitor = observatory.monitor(db, "toxicity", horizons=(1,), follow=follow)
        assert next(monitor)[0]["matured"] == 1
        assert not db.in_transaction
        assert observatory.snapshot(db) == 0
        monitor.close()


def test_monitor_respects_existing_transaction(tmp_path):
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        db.execute("BEGIN")
        db.execute("INSERT INTO events(coin,kind,recv,payload) VALUES('X','gap',1,'{}')")
        assert next(observatory.monitor(db, "liquidity"))[0]["through_seq"] == 1
        assert db.in_transaction
        db.rollback()
        assert observatory.snapshot(db) == 0
