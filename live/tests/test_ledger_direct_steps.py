"""Only ingested venue evidence may generate venue transitions."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery
from hg_live.strategy import Intent


@pytest.mark.parametrize(("kind", "value"), [("open", 2), ("fill", 1), ("canceled", 0), ("rejected", 0)])
def test_direct_venue_transition_cannot_diverge_from_replay(tmp_path, kind, value):
    j = Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")
    try:
        b = Ledger(j)
        key = "0x" + "a" * 32
        with j.tx() as db:
            b.reserve(db, Intent(key, 2, 10_000_000, 100, "maker"))
            b.step(db, key, "attempt")
        with pytest.raises(ValueError, match="evidence"), j.tx() as db:
            b.step(db, key, kind, value)
        assert b.ingest(dict(kind="status", oid=1, client=key, status="open", leaves=2))
        assert b.ingest(dict(kind="fill", oid=1, trade=1, qty=1, price=10_000_000,
                             fee=1, pnl=0, token="USDC"))
        owner = Recovery(b)
        assert owner.queries()[0]["oid"] == 1
        assert b.snapshot(j.db)["position"] == 1
    finally:
        j.close()
