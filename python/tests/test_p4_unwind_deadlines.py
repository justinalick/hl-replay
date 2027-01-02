"""Economic and confirmed inventory have distinct clocks across venues."""

from decimal import Decimal, localcontext

import pytest

from hyperghost.depth_hedge import Depth, Venue
from hyperghost.unwind import Snapshot, stress


@pytest.mark.parametrize("sign", [-1, 1])
def test_deadlines_match_separate_paths_with_overtaking_replies(sign):
    venues = {"A": Venue(1, -100, 0, 9, 100), "B": Venue(1, 250, 2, 1, 100)}
    tape = [
        Snapshot("A", 8, 10, Depth({99: 2}, {101: 2}), Depth({}, {})),
        Snapshot("B", 9, 10, Depth({98: 3}, {102: 3}), Depth({}, {})),
        Snapshot("A", 14, 15, Depth({99: 3}, {101: 3}, False), Depth({}, {})),
    ]
    times = [9, 0, 2, 1, 3, 4, 2, 5, 14, 20]
    args = dict(start_ns=10, limit=98 if sign > 0 else 102, benchmark=100, retries=[5])
    with localcontext() as ctx:
        ctx.prec = 2
        rows = stress(sign * 6, venues, tape, deadlines=times, **args)
        for t, row in zip(times, rows):
            assert [row] == stress(sign * 6, venues, tape, deadlines=[t], **args)
    assert rows[1].residual == sign * 4 and rows[1].confirmed == sign * 6
    assert rows[2].unit_ns == 8 and rows[2].residual == sign
    assert rows[4].confirmed == sign * 3
    assert not rows[4].limited_depth and rows[5].limited_depth
    assert rows[7].flat_ns == 5 and rows[7].unit_ns == 11
    assert rows[0].confirmed == sign and rows[8].confirmed == 0
    assert rows[-1].fees == (Decimal("0.0438") if sign > 0 else Decimal("0.0462"))
