"""A taker execution conflicts with a post-only reservation."""

from contextlib import closing

import pytest

from hg_live.feed import normalize
from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.strategy import Intent


@pytest.mark.parametrize("crossed", [True, False])
@pytest.mark.parametrize("fill_first", [True, False])
def test_post_only_fill_evidence(tmp_path, crossed, fill_first):
    market = Instrument("SOL", 2, 2, 1)
    with closing(Journal(tmp_path / "j", "0x" + "a" * 40, market.symbol)) as j:
        book = Ledger(j)
        order = Intent("0x" + "b" * 32, 100, 1_000_000, 100, "maker")
        wire = market.order(order)
        assert wire["t"]["limit"]["tif"] == "Alo"
        with j.tx() as db:
            book.reserve(db, order)
            book.step(db, order.client, "attempt")

        row = dict(
            coin=market.symbol, side="B", oid=1, tid=2, sz=wire["s"], px=wire["p"],
            crossed=crossed, fee="0.01", feeToken="USDC", closedPnl="0", time=5,
        )
        message = dict(channel="userFills", data=dict(user=j.account, fills=[row]))
        (fill,) = normalize(message, j.account, market)
        status = dict(
            kind="status", client=order.client, oid=1, original=order.lots,
            limit=order.price, status="filled" if fill_first else "open",
            leaves=0 if fill_first else order.lots,
        )
        first, second = (fill, status) if fill_first else (status, fill)
        assert book.ingest(first)
        before = book.snapshot(j.db)
        assert book.ingest(second) is not crossed
        if crossed:
            assert book.snapshot(j.db) == before
            assert j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
        view = dict(
            position=100, cash=-1_000_000, working=[], account=j.account,
            market=market.symbol, complete=True, cut=6, executions=execution_summary([fill]),
        )
        assert book.reconcile(6, 10, view, view.copy()) is not crossed
