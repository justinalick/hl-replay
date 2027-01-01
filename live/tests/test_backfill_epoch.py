"""A delayed history response must not alter a later owner's projection."""

import pytest

from hg_live.backfill import recover_fills
from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.watchdog import Watchdog


@pytest.mark.parametrize("restart", ["query", "after_first_fill", None])
def test_replaced_history_writer(tmp_path, restart, monkeypatch):
    first = Journal(tmp_path / "account", "0x" + "a" * 40, "SOL")
    second = Journal(first.database, first.account, first.market)
    book, other = Ledger(first), Ledger(second)
    anchor = dict(
        side="A", coin="SOL", sz="1", px="100", oid=9, tid=1, time=1,
        fee="0", feeToken="USDC", crossed=False, closedPnl="0",
    )

    def query(request):
        if restart == "query":
            owner = Recovery(other)
            snapshot = dict(
                account=second.account, market="SOL", complete=True, cut=3,
                executions=execution_summary([]), **other.snapshot(second.db),
            )
            assert other.reconcile(3, 10, snapshot, snapshot)
            Watchdog(second).scheduled(1000, 7000, 0, True)
            owner.arm_shadow(11, 1000, 100, 500)
        return [anchor, dict(anchor, time=2, tid=2)]

    ingest = book.ingest

    def interleave(event, **kwargs):
        result = ingest(event, **kwargs)
        if restart == "after_first_fill" and event["trade"] == 1:
            Recovery(other)
        return result

    monkeypatch.setattr(book, "ingest", interleave)
    try:
        args = (book, Instrument("SOL", 2, 2, 1), query, anchor, 3)
        if restart:
            with pytest.raises(PermissionError, match="superseded"):
                recover_fills(*args)
        else:
            assert recover_fills(*args) == 2
        state = first.db.execute(
            "SELECT stopped,verified_ns,position FROM control,totals"
        ).fetchone()
        assert tuple(state) == {
            "query": (0, 10, 0), "after_first_fill": (1, 0, -100), None: (1, 0, -200),
        }[restart]
        first.verify(first.db)
    finally:
        first.close()
        second.close()
