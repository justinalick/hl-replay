"""An epoch is an integer identifier even when it is zero or one."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.risk import Budget, Limits, reserve
from hg_live.strategy import Intent


@pytest.mark.parametrize("alias", [True, 1.0])
def test_alias_cannot_authorize_reservation(tmp_path, alias):
    j = Journal(tmp_path / "account", "0x" + "1" * 40, "SOL")
    try:
        b = Ledger(j)
        j.db.execute("UPDATE control SET stopped=0,epoch=1")
        j.db.execute("UPDATE totals SET verified_ns=1")
        limits = Limits(10, 10, 30000000, 1000, 100, 200, 2, 100, 1000)
        budget = Budget(1000000, 5000000, 1000, 0, 0, 30000000, 1, 0)
        intent = Intent("0x" + "b" * 32, 10, 1000000, 100, "mm")
        with pytest.raises(ValueError):
            reserve(b, limits, budget, [intent], 2, alias)
        assert b.snapshot(j.db)["working"] == []
        assert reserve(b, limits, budget, [intent], 2, 1)[:2] == (0, 10)
    finally:
        j.close()
