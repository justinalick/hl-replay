import pytest

from hg_live.throttle import Throttle


def test_ip_weight_cancel_and_reopen(tmp_path):
    path = tmp_path / "ip"
    x, y = ["0x" + str(i) * 40 for i in (1, 2)]
    t = Throttle(path, 3, 1, 3, 1)
    t.sync(x, 40, 0)
    t.sync(y, 100, 0)
    assert t.charge(x, "k", 100, "order", 40) == 2
    t.close()
    t = Throttle(path, 3, 1, 3, 1)
    with pytest.raises(PermissionError, match="capacity"):
        t.charge(y, "n", 100, "order", 1)
    with pytest.raises(PermissionError, match="address"):
        t.charge(x, "a", 100, "order", 1)
    assert t.charge(x, "b", 101, "cancel", 1) == 1
    with pytest.raises(PermissionError):
        t.charge(y, "c", 60101, "order", 1)
    with pytest.raises(ValueError):
        t.completed(y, "k")
    t.completed(x, "k")
    assert t.charge(y, "d", 60101, "order", 1) == 1
    t.close()


def test_no_release_on_timeout_or_backward_clock(tmp_path):
    t = Throttle(tmp_path / "ip", 3, 1, 2, 1)
    acct = "0x" + "a" * 40
    t.sync(acct, 100, 0)
    t.charge(acct, "timed-out", 100, "order", 1)
    with pytest.raises(PermissionError, match="clock"):
        t.charge(acct, "new", 99, "cancel", 1)
    with pytest.raises(PermissionError, match="capacity"):
        t.charge(acct, "new", 60100, "order", 1)
    t.charge(acct, "withdraw", 60100, "cancelByCloid", 1)
    t.close()
