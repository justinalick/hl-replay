"""A holdout report must describe a usable, reproducible sample."""
import json

import hyperghost as hg
import pytest
from hyperghost.selection import audit


@pytest.fixture(scope="module")
def replay():
    return hg.OxfordReplay(*hg.fixture_paths())


@pytest.mark.parametrize("options", [
    dict(count=True), dict(seed=True), dict(seed=-1), dict(seed=2**64),
    dict(fee_bps=True), dict(fee_bps=float("nan")), dict(fee_bps=float("inf")),
    dict(horizons=iter(())), dict(horizons="10"),
])
def test_invalid_scoring_settings_are_rejected(replay, options):
    with pytest.raises(ValueError):
        audit(replay, **{"count": 3, **options})


def test_integer_protocol_values_round_trip(replay):
    class Index:
        def __index__(self):
            return 3

    expected = audit(replay, count=3, seed=3, horizons=[100], fee_bps=-0.3)
    got = audit(replay, count=Index(), seed=Index(), horizons=iter([100]), fee_bps=-0.3)
    assert json.loads(json.dumps(got, allow_nan=False)) == expected
