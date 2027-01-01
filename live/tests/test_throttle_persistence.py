from contextlib import closing

import pytest

from hg_live.throttle import Throttle


@pytest.mark.parametrize("path", ["", ":memory:"])
def test_volatile_databases_cannot_forget_unknown_requests(path, tmp_path):
    with pytest.raises(ValueError, match="persistent"):
        Throttle(path).close()
    account = "0x" + "1" * 40
    with closing(Throttle(tmp_path / "ip", slots=2, cancel_slots=1)) as t:
        t.sync(account, 10, 0)
        t.charge(account, "pending", 1, "order", 1)
    with closing(Throttle(tmp_path / "ip", slots=2, cancel_slots=1)) as t:
        with pytest.raises(PermissionError, match="capacity"):
            t.charge(account, "another", 61000, "order", 1)
