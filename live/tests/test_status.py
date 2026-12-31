import json
import sqlite3
import sys

import pytest

from hg_live.__main__ import main
from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.status import reader, status
from hg_live.strategy import Intent

ACCOUNT = "0x" + "a" * 40


@pytest.fixture
def desk(tmp_path):
    path = tmp_path / "test ?#.db"
    j = Journal(path, ACCOUNT, "SOL")
    book = Ledger(j, 4)
    with j.tx() as db:
        for i, qty in enumerate([10, -7], 1):
            a = Intent("0x" + str(i) * 32, qty, 1000000, 100, "private-strategy")
            book.reserve(db, a)
            book.step(db, a.client, "attempt")
            if qty < 0:
                book.step(db, a.client, "cancel")
    yield path, book
    j.close()


def test_cli_incident_view_does_not_stop_or_leak(desk, monkeypatch, capsys):
    path, b = desk
    j = b.j
    j.stop("sensitive text")
    before = list(j.db.iterdump())
    for command in ("verify", "status"):
        monkeypatch.setattr(
            sys,
            "argv",
            ["hg_live", command, str(path), "--account", ACCOUNT, "--market", "SOL"],
        )
        main()
        output = capsys.readouterr().out
        assert all(
            s not in output for s in ("private-strategy", "sensitive text", "0x")
        )
    report = json.loads(output)
    assert report["working_by_state"] == dict(unknown=1, cancel_pending=1)
    assert report["local_range_lots"] == [-3, 14]
    assert report["stopped"] and not report["exchange_writes"]
    assert before == list(j.db.iterdump())


def test_read_only_wal_snapshot(desk):
    path, b = desk
    with reader(path, ACCOUNT, "SOL") as db:
        with pytest.raises(sqlite3.OperationalError):
            db.execute("DELETE FROM orders")
        b.j.stop("independent stop")
        assert status(db)["epoch"] == 0
    with reader(path, ACCOUNT, "SOL") as db:
        assert status(db)["epoch"] == 1
    with pytest.raises(ValueError, match="scope"), reader(path, ACCOUNT, "BTC"):
        pass
    other = path.with_name("missing")
    with pytest.raises(FileNotFoundError), reader(other, ACCOUNT, "SOL"):
        pass
    assert not other.exists()


@pytest.mark.parametrize("key", ["disputes", "unbound_fills", "unprojected_events"])
def test_incomplete_evidence_suppresses_range(desk, key):
    path, b = desk
    if key == "disputes":
        assert not b.ingest(dict(kind="unknown"))
    elif key == "unbound_fills":
        assert b.ingest(
            dict(
                kind="fill",
                oid=3,
                trade=1,
                price=1000000,
                qty=1,
                token="USDC",
                pnl=0,
                fee=1,
            )
        )
    else:
        b.j.append("private", dict(kind="balance", position=8))
    with reader(path, ACCOUNT, "SOL") as db:
        report = status(db)
    assert report[key] == 1
    assert report["local_position_lots"] is report["local_range_lots"] is None


def test_corrupt_projection_and_event_chain(desk):
    path, b = desk
    b.j.db.execute("UPDATE orders SET leaves=0")
    with (
        pytest.raises(ValueError, match="projection"),
        reader(path, ACCOUNT, "SOL") as db,
    ):
        status(db)
    b.j.db.execute("UPDATE events SET body='{}' WHERE seq=1")
    with pytest.raises(ValueError, match="chain"), reader(path, ACCOUNT, "SOL") as db:
        status(db)
