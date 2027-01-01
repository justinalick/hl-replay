"""Invalid deliveries must close the current market-data generation."""

from dataclasses import asdict, replace
from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.strategy import Frame


@pytest.mark.parametrize("fault", ["missing", "incomplete", "mutable"])
def test_invalid_delivery_fences_old_quotes(fault):
    stops = []
    health = Health(Instrument("SOL", 2, 2, 1), 20, 10, 1, 1, 30, stops.append)
    first = Frame("SOL", 1, 8, 90, 100, 1, 10, 12, 8)
    clock, ref = Clocks(100, 100, 1, 99), Reference(10, 12, 100, 0)
    assert health.observe(first, clock, ref) == first
    next_frame = replace(first, height=9)
    invalid = {
        "missing": None,
        "incomplete": SimpleNamespace(market="SOL", revision=1),
        "mutable": SimpleNamespace(**asdict(next_frame)),
    }[fault]
    with pytest.raises(PermissionError, match="frame"):
        health.observe(invalid, clock, ref)
    assert stops and health.frame is None
    with pytest.raises(PermissionError):
        health.check(clock, ref)
    with pytest.raises(PermissionError, match="checkpoint"):
        health.observe(next_frame, clock, ref)
    reseed = replace(next_frame, epoch=2)
    assert health.observe(reseed, clock, ref) == reseed
