import hl_replay as h
import pytest
from hl_replay.quality import quality


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_quality(btc):
    t = btc.top_of_book()["ts_ns"][30]
    obs = quality(
        btc, budget=50000, reference=[{"ts_ns": t, "closed": True}], samples=2
    )["observations"]
    assert [x["reference_state"] for x in obs] == ["absent", "closed"]
    assert all(x["basis_bps"] is None for x in obs)
