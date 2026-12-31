from dataclasses import fields, replace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.strategy import Frame


@pytest.mark.parametrize(
    "record,field",
    [(cls, f.name) for cls in (Clocks, Reference) for f in fields(cls)],
)
def test_invalid_field_stops_without_copying_the_payload(record, field):
    stops = []
    health = Health(Instrument("SOL", 2, 2, 1), 20, 10, 1, 1, 30, stops.append)
    frame = Frame("SOL", 1, 8, 90, 100, 1, 10, 12, 8)
    clock = Clocks(100, 100, 1, 99)
    ref = Reference(10, 12, 100, 0)
    health.observe(frame, clock, ref)

    # A generator cannot be deep-copied. It must still trip the stop.
    bad = (i for i in ())
    if record is Clocks:
        clock = replace(clock, **{field: bad})
    else:
        ref = replace(ref, **{field: bad})
    with pytest.raises(PermissionError, match="invalid clock or reference"):
        health.check(clock, ref)
    assert health.frame is None
    assert stops == ["invalid clock or reference"]
