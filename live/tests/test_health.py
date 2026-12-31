from dataclasses import replace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.strategy import Frame


@pytest.mark.parametrize(
    "fault", ["silence", "reference", "clock", "gap", "error", "market"]
)
def test_fresh_at_decision_but_stale_at_dispatch(fault):
    stops = []
    h = Health(Instrument("SOL", 2, 2, 1), 20, 10, 1, 1, 30, stops.append)
    f = Frame("SOL", 1, 8, 90, 100, 1, 10, 12, 8)
    c, r = Clocks(100, 100, 1, 99), Reference(10, 12, 100, 0)
    assert h.observe(f, c, r) == f
    with pytest.raises(PermissionError):
        if fault == "gap":
            h.observe(replace(f, height=10), c, r)
        elif fault == "market":
            h.observe(replace(f, height=9, revision=2), c, r)
        elif fault == "clock":
            h.check(replace(c, wall=90), r)
        elif fault == "error":
            h.check(replace(c, uncertainty=10), r)
        elif fault == "reference":
            h.check(c, replace(r, ask=15))
        else:
            h.check(Clocks(110, 110, 1, 99), r)
    assert stops and h.frame is None
    with pytest.raises(PermissionError):
        h.observe(f, c, r)


def test_waiting_to_observe_cannot_legitimize_a_future_frame():
    stopped = []
    h = Health(Instrument("SOL", 2, 2, 1), 100, 50, 1, 1, 30, stopped.append)
    # At monotonic 100 the wall clock was at most 1,001. The frame's
    # timestamp is already in the past when the reader gets around to it.
    c = Clocks(wall=1020, mono=120, uncertainty=1, synced=119)
    ref = Reference(10, 12, 120, 0)
    frame = Frame("SOL", 1, 8, 1002, 100, 1, 10, 12, 8)
    with pytest.raises(PermissionError):
        h.observe(frame, c, ref)
    assert stopped and h.frame is None
    next_frame = replace(frame, epoch=2, exchange_ns=1001)
    assert h.observe(next_frame, c, ref) == next_frame
