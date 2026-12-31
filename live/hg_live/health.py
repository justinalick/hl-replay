"""All timing in ns. A failed check requires explicit reseeding."""

from dataclasses import astuple, dataclass

from .strategy import integer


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

    def fail(self, reason):
        self.frame = None
        self.stop(reason)
        raise PermissionError(reason)

    def observe(self, frame, clock, ref):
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
        self.epoch, self.frame = frame.epoch, frame
        return self.check(clock, ref)

    def check(self, clock, ref):
        f, c = self.frame, self.clock
        if f is None or type(clock) is not Clocks or type(ref) is not Reference:
            self.fail("unavailable")
        try:
            for value in (*astuple(clock), *astuple(ref)):
                integer(value)
        except ValueError:
            self.fail("invalid clock or reference")
        if c and (
            clock.mono < c.mono
            or clock.wall < c.wall
            or abs((clock.wall - c.wall) - (clock.mono - c.mono))
            > clock.uncertainty + c.uncertainty
        ):
            self.fail("clock step")
        self.clock = clock
        if not 0 <= clock.mono - clock.synced < self.sync_age:
            self.fail("clock sync")
        if (
            not 0 <= clock.mono - f.received_ns < self.silence
            or clock.wall + clock.uncertainty - f.exchange_ns >= self.age
            or f.exchange_ns > clock.wall + clock.uncertainty
            or f.height - f.verified > self.max_blocks
        ):
            self.fail("old book")
        if (
            not 0 < ref.bid < ref.ask
            or ref.received > clock.mono
            or clock.mono - ref.received + ref.upstream_age >= self.age
            or max(abs(f.bid - ref.bid), abs(f.ask - ref.ask)) > self.tolerance
        ):
            self.fail("reference")
        return f
