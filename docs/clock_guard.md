# Use clock uncertainty in live decisions

    from hyperghost.clock_guard import Sync, ClockGuard
    sample = Sync(0, 0, 20_000_000)
    clock = ClockGuard(max_age_ns=500_000_000, max_sync_age_ns=1_000_000_000, drift_ppb=50)
    poll = {"block": 42, "block_time_ns": 1_000_000_000}
    assert clock.observe(poll, 1_490_000_000, 0, sample) == "age_bound"

Pass every Live.poll_block result to both FrameGuard and ClockGuard.
Require both reason checks to return None immediately before use, including
during idle polls. Supply adjacent wall and monotonic samples in ns.
Normalize PTP or NTP telemetry as Sync(measured_mono_ns, host_minus_utc_ns,
error_ns), including sampling skew and source uncertainty. Supply None on
loss of sync or a clock step until resynchronized. Never mix host monotonic
domains. Expiry latches to the next frame. Use receipt(...).order(other)
for cross-host comparisons only with two valid windows. Overlaps and
touching endpoints have no identifiable ordering.
