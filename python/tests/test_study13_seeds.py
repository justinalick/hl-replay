"""Delay ranges must run exactly the seeds they promise."""

from types import SimpleNamespace

import pytest

from hyperghost import Delays, kit


DELAYS = Delays([(0, "alo", 1), (1, "alo", 2)], cancel=1, taker=2)


@pytest.mark.parametrize("kwargs", [
    {"runs": 2.5}, {"seed": 3.9}, {"seed": True}, {"seed": -1}, {"seed": 2**64 - 1},
])
def test_invalid_range_fails_before_strategy_creation(kwargs):
    def unexpected():
        pytest.fail("strategy created before checking the full range")

    with pytest.raises((ValueError, TypeError), match="seed|runs"):
        kit.delay_range(None, unexpected, DELAYS, **{"runs": 2, **kwargs})


def test_range_keeps_large_integer_indices_and_crosses_signed_boundary():
    seen = []

    class Seed:
        def __int__(self):
            return 19

        def __index__(self):
            return 2**63 - 100

    class Replay:
        def simulate(self, strategy, latency, seed):
            seen.append(seed)
            return SimpleNamespace(pnl=dict.fromkeys(("net", "gross", "fees", "fills", "position"), 0))

    result = kit.delay_range(Replay(), object, DELAYS, seed=Seed(), runs=101)
    expected = list(range(2**63 - 100, 2**63 + 1))
    assert seen == expected + [0, 0]  # two fixed-delay controls
    assert result["runs"]["seed"].to_list() == expected
