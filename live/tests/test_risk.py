from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.risk import Budget, Limits, reserve
from hg_live.strategy import Intent


def test_atomic_concurrent_and_adverse(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")
    book = Ledger(j)
    j.db.execute("UPDATE control SET stopped=0")
    j.db.execute("UPDATE totals SET verified_ns=10")
    limits = Limits(10, 10, 30000000, 1000, 100, 200, 2, 100, 1000)
    budget = Budget(1000000, 5000000, 1000, 0, 0, 30000000, 10, 0)
    x, y = [Intent("0x" + str(i) * 32, 10, 1050000, 100, "s" + str(i)) for i in (1, 2)]
    with pytest.raises(PermissionError, match="collateral"):
        reserve(
            book,
            limits,
            replace(budget, free_micro=1900000),
            [x, replace(y, lots=-10, price=950000)],
            20,
            0,
        )
    with pytest.raises(PermissionError, match="stale"):
        reserve(book, limits, budget, [x], 120, 0)

    def go(a):
        try:
            reserve(book, limits, budget, [a], 20, 0)
            return True
        except PermissionError:
            return False

    with ThreadPoolExecutor(2) as pool:
        assert sum(pool.map(go, [x, y])) == 1
    assert len(book.snapshot(j.db)["working"]) == 1
    j.close()
