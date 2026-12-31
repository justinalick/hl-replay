from hyperghost.clock_guard import ClockGuard, Sync, receipt


def test_uncertainty_and_monotonic_latch():
    g = ClockGuard(max_age_ns=500000000, max_sync_age_ns=10**9, drift_ppb=0)
    frame = {"block": 1, "block_time_ns": 10**9}
    sync = Sync(0, 0, 20000000)
    assert g.observe(frame, 1490000000, 0, sync) == "age_bound"
    assert g.reason(1200000000, 1, sync) == "age_bound"
    assert g.observe(frame, 1450000000, 2, sync) is None
    assert g.reason(1300000000, 30000002, sync) == "age_bound"
    assert g.observe(frame, 1100000000, 0, None) == "clock_unknown"


def test_clock_comparison_and_sync_expiration():
    def at(t, m=1):
        return receipt(t, m, Sync(0, -3, 2), max_sync_age_ns=10, drift_ppb=1)

    assert at(100).earliest == 100
    assert at(100).order(at(106)) == "indeterminate"
    assert at(100).order(at(107)) == "before"
    assert at(109).order(at(100)) == "after"
    assert at(110, 11) is None


def test_new_frame_cannot_hide_a_monotonic_clock_reversal():
    g = ClockGuard(max_age_ns=100, max_sync_age_ns=1000, drift_ppb=0)
    sample = Sync(0, 0, 0)
    assert g.observe({"block": 1, "block_time_ns": 90}, 100, 10, sample) is None
    assert g.reason(105, 15, sample) is None
    frame = {"block": 2, "block_time_ns": 100}
    assert g.observe(frame, 106, 14, sample) == "clock_unknown"
    assert g.reason(107, 16, sample) == "clock_unknown"
    assert g.observe({"block": 3, "block_time_ns": 106}, 108, 18, sample) is None
