"""Time-service error bounds for live decisions and cross-host comparisons."""

from __future__ import annotations

from dataclasses import dataclass


def _ns(x):
    if type(x) is not int or x < 0:
        raise ValueError("expected nonnegative integer nanoseconds")
    return x


@dataclass(frozen=True)
class Sync:
    """Normalized host time-service sample. Offset is host wall time minus UTC."""

    measured_mono_ns: int
    offset_ns: int
    error_ns: int

    def __post_init__(self):
        _ns(self.measured_mono_ns)
        _ns(self.error_ns)
        if type(self.offset_ns) is not int:
            raise ValueError("expected signed offset")


@dataclass(frozen=True)
class Window:
    wall_ns: int
    mono_ns: int
    earliest: int
    latest: int

    def order(self, other):
        if self.latest < other.earliest:
            return "before"
        if other.latest < self.earliest:
            return "after"
        return "indeterminate"


def receipt(wall_ns, mono_ns, sample, *, max_sync_age_ns, drift_ppb):
    """Project clock dispersion conservatively since synchronization."""
    _ns(wall_ns)
    _ns(mono_ns)
    _ns(max_sync_age_ns)
    _ns(drift_ppb)
    if sample is None:
        return None
    elapsed = mono_ns - sample.measured_mono_ns
    if not 0 <= elapsed <= max_sync_age_ns:
        return None
    error = sample.error_ns + (elapsed * drift_ppb + 999999999) // 1000000000
    center = wall_ns - sample.offset_ns
    return Window(wall_ns, mono_ns, center - error, center + error)


class ClockGuard:
    """Compose with FrameGuard. Observe each new block, recheck at every use."""

    def __init__(self, *, max_age_ns, max_sync_age_ns, drift_ppb):
        self.limit = _ns(max_age_ns)
        self.sync = _ns(max_sync_age_ns)
        self.drift = _ns(drift_ppb)
        self.blocked = "no_frame"
        self.window = None
        self.last = 0
        self._high = 0

    def observe(self, poll, wall_ns, mono_ns, sample):
        if poll.get("reset"):
            self.blocked = "no_frame"
        if poll.get("block") is not None:
            self.blocked = "clock_unknown"
            self.stamp = _ns(poll["block_time_ns"])
            self.window = receipt(
                wall_ns,
                mono_ns,
                sample,
                max_sync_age_ns=self.sync,
                drift_ppb=self.drift,
            )
            # A new frame must not erase the previous monotonic check.
            # A stream reset does not reset the host clock.
            if mono_ns < self._high:
                self.window = None
            if self.window:
                self.blocked = None
                self.last = mono_ns
                self.upper = self.window.latest
                # A customized reason() may add decision checks.
                if getattr(self.reason, "__func__", None) is _DEFAULT_REASON:
                    self._high = mono_ns
                    return self._check(self.window)
        return self.reason(wall_ns, mono_ns, sample)

    def reason(self, wall_ns, mono_ns, sample):
        # Keep the last observed host time even while waiting for sync
        # or a new frame. Do not move the age projection anchor here.
        self._high = max(self._high, _ns(mono_ns))
        if self.blocked:
            return self.blocked
        now = receipt(
            wall_ns, mono_ns, sample, max_sync_age_ns=self.sync, drift_ppb=self.drift
        )
        if now is None or mono_ns < self.last:
            self.blocked = "clock_unknown"
            return self.blocked
        return self._check(now)

    def _check(self, now):
        if now.earliest < self.stamp:
            self.blocked = "possible_future"
        else:
            self.upper = max(now.latest, self.upper + now.mono_ns - self.last)
            self.last = now.mono_ns
            if self.upper - self.stamp >= self.limit:
                self.blocked = "age_bound"
        return self.blocked


_DEFAULT_REASON = ClockGuard.reason
