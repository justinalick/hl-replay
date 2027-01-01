"""Skip a stale interval without dropping a return at its far boundary."""
import pytest
from hyperghost.discovery import Quote, Tape, lead_lag


class Count(Tape):
    calls = 0

    def change(self, *args):
        self.calls += 1
        return super().change(*args)


@pytest.mark.parametrize("lag", [-3, 0, 3])
def test_gap_skip_keeps_the_grid_phase(lag):
    def tape(offset):
        return Count(Quote(t + offset, p, p, 1, 1) for t, p in
                     [(10, 100), (20, 110), (10009, 105), (10020, 90), (10030, 120)])

    a, b = tape(0), tape(lag)
    n, r = lead_lag(a, b, [lag], step=10, max_age=1)[lag]
    assert n == 3
    assert r == pytest.approx(1.0)
    assert a.calls + b.calls < 20
