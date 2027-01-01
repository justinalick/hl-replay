"""Recover exactly the page stored in the journal, even if a client reuses rows."""

import json

import pytest

from hg_live.backfill import recover_fills
from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery


@pytest.mark.parametrize("boundary", [False, True])
def test_backfill_projects_the_stored_page(tmp_path, boundary):
    journal = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    book = Ledger(journal)
    market = Instrument("SOL", 2, 2, 1)
    first = dict(
        side="B", coin="SOL", sz="1", px="100", oid=9, tid=1, time=1,
        fee="0", feeToken="USDC", crossed=False, closedPnl="0",
    )
    last = dict(first, tid=2, time=2)
    pages = iter([[first, last], [last.copy()]])

    def query(request):
        request.pop("startTime")
        return next(pages)

    def reused(sql):
        if "INSERT INTO events" in sql and "'backfill'" in sql:
            last["sz"] = "9"

    journal.db.set_trace_callback(reused)
    try:
        n = recover_fills(book, market, query, first, 3, page_size=2 if boundary else 3)
        journal.db.set_trace_callback(None)
        assert last["sz"] == "9"
        assert n == 2
        saved = journal.db.execute(
            "SELECT body FROM events WHERE kind='backfill' ORDER BY seq LIMIT 1"
        ).fetchone()[0]
        assert json.loads(saved)["rows"][1]["sz"] == "1"
        assert json.loads(saved)["request"]["startTime"] == 1
        assert book.snapshot(journal.db)["position"] == 200
        Recovery(book)
    finally:
        journal.close()
