"""Opt-in freshness checks for one dedicated Live.poll_block reader."""

import time


def _natural(value):
    return type(value) is int and value >= 0


class FrameGuard:
    """Track one poll stream, including idle polls. Use on a single thread.

    Call observe on every poll, then reason immediately before consuming
    the latest frame. None means within the configured limits. No book is
    retained here. On a poll exception discard the reader and guard together.
    """

    def __init__(self, *, max_age_ns: int, max_silence_ns: int, max_unverified: int):
        if not all(map(_natural, (max_age_ns, max_silence_ns, max_unverified))):
            raise ValueError("limits must be nonnegative integers")
        self._age = max_age_ns
        self._silence = max_silence_ns
        self._distance = max_unverified
        self._height = None
        self._upper = None
        self._checked = None
        self._confirmed = None
        self._blocked = "no_frame"
        self._gap = False

    def observe(self, poll: dict) -> None:
        """A sequence error requires a serving reset or a new reader."""
        previous = self._blocked
        self._blocked = "invalid_poll"
        if not isinstance(poll, dict) or type(poll.get("reset")) is not bool:
            self._gap = True
            return
        health = poll.get("health")
        if not isinstance(health, dict) or health.get("serving") is not True:
            self._blocked = "not_serving"
            self._gap = True
            return
        if poll["reset"]:
            self._height = None
            self._gap = False
            previous = "no_frame"
        if self._gap:
            self._blocked = "needs_reset"
            return
        if "block" in poll and poll["block"] is None:
            self._blocked = previous
            return
        height = poll.get("block")
        stamp = poll.get("block_time_ns")
        distance = health.get("blocks_since_verified")
        if not all(map(_natural, (height, stamp, distance))):
            self._gap = True
            return
        if self._height is not None and height != self._height + 1:
            self._blocked = "sequence"
            self._gap = True
            return
        self._height = height
        self._received = time.monotonic_ns()
        self._stamp = stamp
        wall = time.time_ns()
        # A new receipt restarts silence, but the host clock is shared
        # across frames. Preserve elapsed time across a wall rollback,
        # for one age limit: a clock step that was a correction must not
        # block every later frame.
        if self._upper is not None and self._received < self._checked:
            self._blocked = "clock"
            return
        if self._upper is None or self._received - self._confirmed > self._age:
            self._upper, self._checked = wall, self._received
        self._project(wall, self._received)
        if distance > self._distance:
            self._blocked = "unverified"
        elif wall < stamp:
            self._blocked = "future"
        else:
            self._blocked = None
            self.reason()

    def _project(self, wall, now):
        """Latest possible wall time: this reading, or an earlier one plus elapsed time."""
        carried = self._upper + now - self._checked
        if wall >= carried:
            self._confirmed = now
        self._upper = max(wall, carried)
        self._checked = now

    def reason(self):
        """Recheck even during silence. An expired frame stays expired."""
        if self._upper is None:
            return self._blocked
        now = time.monotonic_ns()
        wall = time.time_ns()
        if now < self._checked:
            if self._blocked is None:
                self._blocked = "clock"
            return self._blocked
        # Even a timer tick during silence can see a later wall clock
        # than the next receipt. Keep that evidence across a rollback.
        self._project(wall, now)
        if self._blocked is None:
            if wall < self._stamp:
                self._blocked = "clock"
            elif now - self._received > self._silence:
                self._blocked = "silent"
            elif self._upper - self._stamp > self._age:
                self._blocked = "stale"
        return self._blocked
