"""A scalar flag must never become a one-unit reference price."""
import polars as pl
import pytest

from hyperghost.research import quality


class Tape:
    _coin = "X"

    def top_of_book(self):
        return pl.DataFrame({"ts_ns": [1, 2], "bid_px_0": [99, 99], "ask_px_0": [101, 101]})

    def cost(self, *args, **kwargs):
        return {"mid": "100"}


def test_reference_flag_is_invalid_but_numeric_one_is_valid():
    np = pytest.importorskip("numpy")

    def observation(px):
        ref = [{"ts_ns": 1, "px": px}]
        return quality(Tape(), budget=100, samples=1, reference=ref)["observations"][0]

    assert observation(np.bool_(True)) == observation(True)
    assert observation(True)["reference_state"] == "invalid"
    assert observation(True)["basis_bps"] is None
    assert observation(np.int16(1))["basis_bps"] == 990000


@pytest.mark.parametrize("field", ["budget", "multiplier", "samples", "max_age_ms"])
def test_numpy_flags_are_not_numeric_inputs(field):
    np = pytest.importorskip("numpy")
    with pytest.raises(ValueError):
        quality(Tape(), **{"budget": 100, field: np.bool_(True)})
