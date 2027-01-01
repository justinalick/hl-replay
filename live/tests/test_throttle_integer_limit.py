"""Cancellation overhead cannot turn a durable integer counter into a REAL."""

from contextlib import closing

import pytest

from hg_live.throttle import Throttle


def test_cancel_near_sqlite_limit_stays_exact_across_reopen(tmp_path):
    path = tmp_path / "ip"
    account = "0x" + "a" * 40
    limit = 2**63 - 1
    with closing(Throttle(path)) as throttle:
        throttle.sync(account, limit, limit - 1)
        assert throttle.charge(account, "ok", 1, "cancel", 1) == 1
    with closing(Throttle(path)) as again:
        with pytest.raises(PermissionError, match="address budget"):
            again.charge(account, "overflow", 2, "cancel", 1)
        assert again.db.execute("SELECT used,typeof(used) FROM quota").fetchone() == (limit, "integer")
        assert again.db.execute("SELECT id FROM requests").fetchall() == [("ok",)]
