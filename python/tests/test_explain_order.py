import hl_replay as h
import pytest
from hl_replay.explain_order import explain_order


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_events(btc):
    assert explain_order(btc, 253900105335)["filled"] == pytest.approx(1.3856)
    assert not explain_order(btc, 0)["matched"]
