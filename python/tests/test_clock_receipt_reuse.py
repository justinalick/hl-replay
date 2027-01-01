import pytest

from hyperghost import clock_guard


@pytest.mark.parametrize(
    "stamp, expected", [(91, None), (90, "age_bound"), (99, "possible_future")]
)
def test_project_once_per_frame_and_recheck_at_use(monkeypatch, stamp, expected):
    calls = []
    project = clock_guard.receipt

    def counted(wall_ns, mono_ns, *args, **kwargs):
        calls.append((wall_ns, mono_ns))
        return project(wall_ns, mono_ns, *args, **kwargs)

    monkeypatch.setattr(clock_guard, "receipt", counted)
    guard = clock_guard.ClockGuard(max_age_ns=12, max_sync_age_ns=100, drift_ppb=0)
    sample = clock_guard.Sync(0, 0, 2)
    frame = {"block": 1, "block_time_ns": stamp}
    assert guard.observe(frame, 100, 10, sample) == expected
    assert calls == [(100, 10)]
    if expected is None:
        # The original window ends at 102. A new check must see 103.
        assert guard.reason(101, 10, sample) == "age_bound"
        assert calls == [(100, 10), (101, 10)]
    # Even a refused frame must preserve the host clock across a stream reset.
    next_frame = {"block": 2, "block_time_ns": 98, "reset": True}
    assert guard.observe(next_frame, 100, 9, sample) == "clock_unknown"
    assert guard.observe(next_frame, 100, 10, sample) is None


def test_observe_still_honors_a_stricter_guard():
    class Inhibited(clock_guard.ClockGuard):
        def reason(self, *args):
            return super().reason(*args) or "inhibited"

    guard = Inhibited(max_age_ns=12, max_sync_age_ns=100, drift_ppb=0)
    frame = {"block": 1, "block_time_ns": 91}
    assert guard.observe(frame, 100, 10, clock_guard.Sync(0, 0, 2)) == "inhibited"


def test_observe_honors_an_instance_decision_check():
    guard = clock_guard.ClockGuard(max_age_ns=12, max_sync_age_ns=100, drift_ppb=0)
    guard.reason = lambda *args: "inhibited"
    frame = {"block": 1, "block_time_ns": 91}
    assert guard.observe(frame, 100, 10, clock_guard.Sync(0, 0, 2)) == "inhibited"


def test_observe_honors_a_replaced_class_decision_check(monkeypatch):
    monkeypatch.setattr(clock_guard.ClockGuard, "reason", lambda *args: "inhibited")
    guard = clock_guard.ClockGuard(max_age_ns=12, max_sync_age_ns=100, drift_ppb=0)
    frame = {"block": 1, "block_time_ns": 91}
    assert guard.observe(frame, 100, 10, clock_guard.Sync(0, 0, 2)) == "inhibited"
