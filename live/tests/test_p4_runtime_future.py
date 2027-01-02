"""Later uncertainty cannot put an exchange event before its local receipt."""

from dataclasses import replace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.strategy import Frame


@pytest.mark.parametrize("excess", [0, 1])
@pytest.mark.parametrize("tighten", [False, True])
def test_next_quote_respects_earlier_wall_upper_bound(excess, tighten):
    stops = []
    health = Health(Instrument("SOL", 2, 2, 1), 100, 50, 1, 1, 30, stops.append)
    first = Frame("SOL", 1, 8, 990, 100, 1, 10, 12, 8)
    ref = Reference(10, 12, 100, 0)
    clock = Clocks(1000, 100, 5 if tighten else 1, 99)
    health.observe(first, clock, ref)
    if tighten:
        health.check(Clocks(1002, 102, 1, 99), ref)
    # At receipt 105, the wall clock could be at most 1006. The later
    # sample on its own would allow any exchange timestamp through 1010.
    health.check(Clocks(1004, 104, 5, 99), ref)
    later = Clocks(1010, 110, 5, 99)
    quote = replace(first, height=9, received_ns=105, exchange_ns=1006 + excess)
    if not excess:
        assert health.observe(quote, later, ref) == quote
        assert not stops
        return
    with pytest.raises(PermissionError, match="old book"):
        health.observe(quote, later, ref)
    assert health.frame is None and stops == ["old book"]
    fresh = replace(quote, epoch=2)
    assert health.observe(fresh, later, ref) == fresh
