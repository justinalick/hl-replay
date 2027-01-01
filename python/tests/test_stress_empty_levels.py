from types import SimpleNamespace

import pytest

from hyperghost.portfolio_margin import Margin
from hyperghost.portfolio_stress import Shock, stress


@pytest.mark.parametrize("retained", [0, 4999])
def test_no_exit_does_not_require_a_price_for_lost_depth(retained):
    margin = Margin({"p": 100}, {"X": "p"}, {"X": [(0, 2)]}, {"X": 2})
    desk = SimpleNamespace(positions={"X": 3}, ts_ns=1, stopped=False, open={},
                           depth=lambda m, n: ([(1, 2)], [(3, 1)]))
    result = stress(desk, margin, Shock(moves={"X": -5000}, depth={"X": retained}))
    assert result["marks"]["X"] == 1
    assert result["exits"]["X"] == {"cost": 0, "remaining": 3, "exited": 0}
    # A retained lot still cannot exit for zero ticks.
    with pytest.raises(ValueError, match="positive"):
        stress(desk, margin, Shock(moves={"X": -5000}, depth={"X": 5000}))
