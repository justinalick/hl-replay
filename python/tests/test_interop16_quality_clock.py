"""Quality clocks from row adapters must retain nanosecond ordering."""

import pytest
from hyperghost.research import quality


class Tape:
    _coin = "TEST"

    def __init__(self, first, last):
        self.times = (first, last)

    def top_of_book(self):
        return self

    def to_dicts(self):
        return [dict(ts_ns=t, bid_px_0=9, ask_px_0=11) for t in self.times]

    def cost(self, side, *, time_ns, quote_budget):
        return {"mid": "10", "time_ns": time_ns}


def test_mixed_clock_types_cannot_admit_a_future_price():
    np = pytest.importorskip("numpy")
    start = 1_700_000_000_000_000_001
    opts = dict(budget=10, samples=2, reference=[{"ts_ns": start + 1, "px": 10}])
    got = quality(Tape(np.int64(start), np.uint64(start + 10)), **opts)
    first, second = got["observations"]
    assert first["reference_state"] == "absent"
    assert second["reference_age_ns"] == 4
    assert got["coverage_ns"]["valid"] == 10
    assert got == quality(Tape(start, start + 10), **opts)


def test_elapsed_clock_times_sample_index_cannot_wrap():
    np = pytest.importorskip("numpy")
    tape = Tape(np.uint32(0), np.uint32(3_000_000_000))
    result = quality(tape, budget=1, samples=3)
    assert [r["cost"]["time_ns"] for r in result["observations"]] == [0, 10**9, 2 * 10**9]
