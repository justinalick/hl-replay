import hl_replay as h
import pytest
from hl_replay.tables import tables


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_research(btc, tmp_path):
    f, l = tables(btc, output=tmp_path / "study")
    assert (
        len(f) == len(l)
        and "future_mid" not in f.columns
        and l["future_mid"][-1] is None
    )
