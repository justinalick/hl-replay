"""Independent reference veto. Never modifies the primary book."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Quote:
    bid: int
    ask: int
    received: int
    error: int = 0

    def __post_init__(self):
        if (
            any(
                type(v) is not int
                for v in (self.bid, self.ask, self.received, self.error)
            )
            or not 0 < self.bid < self.ask
            or min(self.received, self.error) < 0
        ):
            raise ValueError("invalid BBO")


@dataclass(frozen=True)
class Verdict:
    reason: str | None
    warning_ns: int | None
    lead_ns: int | None
    excess_ticks: int | None


class FeedVeto:
    """One instance per market. Check on every feed event and timer."""

    def __init__(
        self,
        *,
        ttl_ns,
        max_skew_ns,
        hold_ns,
        tolerance_ticks,
        drift_ticks_per_sec,
        basis_ticks=0,
    ):
        if (
            any(
                type(v) is not int or v < 0
                for v in (
                    ttl_ns,
                    max_skew_ns,
                    hold_ns,
                    tolerance_ticks,
                    drift_ticks_per_sec,
                )
            )
            or not ttl_ns
            or type(basis_ticks) is not int
        ):
            raise ValueError("invalid veto settings")
        self.ttl = ttl_ns
        self.skew = max_skew_ns
        self.hold = hold_ns
        self.tolerance = tolerance_ticks
        self.drift = drift_ticks_per_sec
        self.basis = basis_ticks
        self._since = None
        self._sign = None
        self._last = 0
        self._expiry = 0

    def check(self, now, primary, reference, *, deadline_ns):
        if type(now) is not int or type(deadline_ns) is not int or now < self._last:
            raise ValueError("invalid monotonic times")
        self._last = now
        if now >= self._expiry:
            self._since = None
        for name, q in (("primary", primary), ("reference", reference)):
            if q is None or q.received > now or now - q.received + q.error >= self.ttl:
                self._since = None
                return Verdict(name + "_unavailable", None, None, None)
        self._expiry = min(
            q.received + self.ttl - q.error for q in (primary, reference)
        )
        skew = (
            abs(reference.received - primary.received) + reference.error + primary.error
        )
        if skew > self.skew:
            self._since = None
            return Verdict("unaligned", None, None, None)
        band = self.tolerance + (skew * self.drift + 999999999) // 1000000000
        up = reference.bid - self.basis - primary.ask
        down = primary.bid - reference.ask + self.basis
        excess = max(up, down) - band
        sign = up > down
        if excess <= 0:
            self._since = None
        elif self._since is None or sign != self._sign:
            self._since = now
            self._sign = sign
        reason = None
        if now >= deadline_ns:
            reason = "deadline"
        elif self._since is not None and now - self._since >= self.hold:
            reason = "divergent"
        return Verdict(
            reason,
            self._since,
            deadline_ns - now if reason == "divergent" else None,
            excess,
        )
