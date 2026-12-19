import hl_replay as h
import pytest
from hl_replay.survival import _cohort, survival


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def test_cohort():
    events = [
        {"oid": 1, "kind": "fill", "ts_ns": 1, "size_after": 30, "remove_reason": None},
        {
            "oid": 2,
            "kind": "remove",
            "ts_ns": 2,
            "size_after": None,
            "remove_reason": "cancel",
        },
        {"oid": 3, "kind": "add", "ts_ns": 3, "size_after": 70, "remove_reason": None},
    ]
    row = _cohort({1: 50, 2: 50}, events, 0, 4)
    assert row["departed"] == {"fill": 20, "cancel": 50}
    assert (
        row["survival"] == 0.3
        and row["new_depth"] == 70
        and row["recovery_ns"]["90"] == 3
    )


def test_tape(btc):
    f = btc.top_of_book()
    t = f["ts_ns"][30]
    assert survival(btc, time_ns=t, side="buy", limit=90300)["initial"] > 0
    assert survival(btc, time_ns=f["ts_ns"][-1], side="sell", limit=90000)["censored"]
