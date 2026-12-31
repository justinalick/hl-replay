import pytest
from hyperghost.clock_guard import ClockGuard, Sync


def test_next_frame_cannot_hide_a_monotonic_clock_reversal():
    g = ClockGuard(max_age_ns=100, max_sync_age_ns=1000, drift_ppb=0)
    sync = Sync(0, 0, 0)
    assert g.observe({"block": 1, "block_time_ns": 90}, 100, 50, sync) is None
    assert g.reason(101, 51, sync) is None
    result = g.observe({"block": 2, "block_time_ns": 100}, 102, 49, sync)
    assert result == "clock_unknown"


@pytest.mark.parametrize("blocked", ["idle", "reset", "lost_sync"])
def test_blocked_checks_advance_the_monotonic_floor(blocked):
    g = ClockGuard(max_age_ns=100, max_sync_age_ns=1000, drift_ppb=0)
    sync = Sync(0, 0, 0)
    if blocked == "idle":
        assert g.reason(101, 51, sync) == "no_frame"
    elif blocked == "reset":
        assert g.observe({"reset": True}, 101, 51, sync) == "no_frame"
    else:
        assert g.observe({"block": 1, "block_time_ns": 90}, 101, 51, None) == "clock_unknown"
    frame = {"block": 2, "block_time_ns": 100}
    assert g.observe(frame, 102, 50, sync) == "clock_unknown"
    assert g.observe(frame, 103, 52, sync) is None
