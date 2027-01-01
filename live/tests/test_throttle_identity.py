from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from threading import Barrier

import pytest

from hg_live.throttle import Throttle


def test_unknown_completion_cannot_release_another_writers_slot(tmp_path):
    account = "0x" + "a" * 40
    path = tmp_path / "ip"
    with (
        closing(Throttle(path, slots=2, cancel_slots=1)) as owner,
        closing(Throttle(path, slots=2, cancel_slots=1)) as peer,
    ):
        owner.sync(account, 2, 0)
        owner.charge(account, "1", 100, "order", 1)

        # SQLite would coerce both of these to the pending TEXT id "1".
        for key in (True, 1):
            with pytest.raises(ValueError):
                peer.completed(account, key)
        with pytest.raises(PermissionError, match="capacity"):
            peer.charge(account, "2", 60100, "order", 1)

        peer.completed(account, "1")
        owner.charge(account, "2", 60100, "order", 1)
        with pytest.raises(ValueError, match="unknown completion"):
            peer.completed(account, "1")
        owner.completed(account, "2")
        with pytest.raises(PermissionError, match="address"):
            peer.charge(account, "3", 60101, "order", 1)


@pytest.mark.parametrize("key", [1, True, 1.5, float("nan"), b"id", ""])
def test_invalid_id_does_not_consume_quota(tmp_path, key):
    account = "0x" + "a" * 40
    with closing(Throttle(tmp_path / "ip")) as throttle:
        throttle.sync(account, 1, 0)
        with pytest.raises(ValueError, match="request id"):
            throttle.charge(account, key, 100, "order", 1)
        assert throttle.charge(account, "valid", 100, "order", 1) == 1


def test_concurrent_request_id_is_charged_once_and_never_reused(tmp_path):
    path = tmp_path / "ip"
    account = "0x" + "a" * 40
    start = Barrier(2)

    def charge(throttle):
        start.wait(timeout=5)
        try:
            throttle.charge(account, "same", 100, "order", 1)
        except ValueError as exc:
            assert "duplicate request id" in str(exc)
            return False
        return True

    with (
        closing(Throttle(path)) as owner,
        closing(Throttle(path)) as peer,
        ThreadPoolExecutor(max_workers=2) as pool,
    ):
        owner.sync(account, 2, 0)
        assert sorted(pool.map(charge, [owner, peer])) == [False, True]
        peer.completed(account, "same")
        with pytest.raises(ValueError, match="duplicate request id"):
            owner.charge(account, "same", 101, "order", 1)
        assert peer.charge(account, "next", 101, "order", 1) == 1
