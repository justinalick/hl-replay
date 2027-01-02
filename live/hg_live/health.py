"""All timing in ns. A failed check requires explicit reseeding."""

from dataclasses import dataclass

from .strategy import Frame, integer


@dataclass(frozen=True)
class Clocks:
    wall: int
    mono: int
    uncertainty: int
    synced: int


@dataclass(frozen=True)
class Reference:
    bid: int
    ask: int
    received: int
    upstream_age: int


class Health:
    def __init__(self, instrument, age, silence, max_blocks, tolerance, sync_age, stop):
        self.instrument = instrument
        self.age = integer(age, 1)
        self.silence = integer(silence, 1)
        self.max_blocks = integer(max_blocks)
        self.tolerance = integer(tolerance)
        self.sync_age = integer(sync_age, 1)
        self.stop = stop
        self.frame = self.clock = None
        self.epoch = -1
        self._expiry = self._max_offset = None

    def fail(self, reason):
        self.frame = None
        self.stop(reason)
        raise PermissionError(reason)

    def observe(self, frame, clock, ref):
        if type(frame) is not Frame:
            self.fail("invalid frame")
        prev = self.frame
        if (frame.market, frame.revision) != (
            self.instrument.symbol,
            self.instrument.revision,
        ):
            self.fail("instrument")
        if prev is None:
            if frame.epoch <= self.epoch or not 0 <= frame.height - frame.verified <= 1:
                self.fail("checkpoint")
        elif (
            frame.epoch != prev.epoch
            or frame.height != prev.height + 1
            or frame.exchange_ns < prev.exchange_ns
            or frame.received_ns < prev.received_ns
            or frame.verified < prev.verified
        ):
            self.fail("gap")
        if prev is None:
            self._expiry = self._max_offset = None
        else:
            # A new height resets silence. Its age can only improve
            # by the actual advance of the exchange timestamp.
            self._expiry += frame.exchange_ns - prev.exchange_ns
        self.epoch, self.frame = frame.epoch, frame
        return self.check(clock, ref)

    def check(self, clock, ref):
        try:
            return self._validate(clock, ref)
        except PermissionError as exc:
            self.fail(str(exc))

    def _validate(self, clock, ref):
        # Dispatch already holds the writer transaction. Its caller must
        # invalidate the frame and stop after rollback, without nesting a stop.
        f, c = self.frame, self.clock
        if f is None or type(clock) is not Clocks or type(ref) is not Reference:
            raise PermissionError("unavailable")
        try:
            # Validate the original scalars. astuple recursively copies malformed
            # payloads and can raise before the caller gets to stop the feed.
            integer(clock.wall)
            integer(clock.mono)
            integer(clock.uncertainty)
            integer(clock.synced)
            integer(ref.bid)
            integer(ref.ask)
            integer(ref.received)
            integer(ref.upstream_age)
        except ValueError:
            raise PermissionError("invalid clock or reference")
        if c and (
            clock.mono < c.mono
            or clock.wall < c.wall
            or abs((clock.wall - c.wall) - (clock.mono - c.mono))
            > clock.uncertainty + c.uncertainty
        ):
            raise PermissionError("clock step")
        self.clock = clock
        if not 0 <= clock.mono - clock.synced < self.sync_age:
            raise PermissionError("clock sync")
        # Even at the earliest possible wall time, this exchange stamp
        # must expire by this monotonic deadline. Later clock corrections
        # cannot undo elapsed time within this generation.
        youngest = clock.wall - clock.uncertainty - f.exchange_ns
        deadline = clock.mono + self.age - youngest
        if self._expiry is None or deadline < self._expiry:
            self._expiry = deadline
        # A delayed check must not let wall time catch up to a frame
        # whose exchange timestamp was impossible at local receipt.
        # Keep the tightest upper bound on wall minus monotonic time
        # across heights, even if later samples become less precise.
        upper = clock.wall + clock.uncertainty - clock.mono
        if self._max_offset is None or upper < self._max_offset:
            self._max_offset = upper
        elapsed = clock.mono - f.received_ns
        if (
            not 0 <= elapsed < self.silence
            or clock.mono >= self._expiry
            or clock.wall + clock.uncertainty - f.exchange_ns >= self.age
            or f.exchange_ns > f.received_ns + self._max_offset
            or f.height - f.verified > self.max_blocks
        ):
            raise PermissionError("old book")
        if (
            not 0 < ref.bid < ref.ask
            or ref.received > clock.mono
            or clock.mono - ref.received + ref.upstream_age >= self.age
            or max(abs(f.bid - ref.bid), abs(f.ask - ref.ask)) > self.tolerance
        ):
            raise PermissionError("reference")
        return f
