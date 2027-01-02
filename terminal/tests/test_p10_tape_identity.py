"""Never combine a session's display state with a replacement database."""

from contextlib import closing

import pytest

from hl_market import replay, store, web


def record(path, px):
    with closing(store.open_db(path, True)) as db:
        store.append(db, [
            ("BTC", "book", i, i, dict(bids=[[px, 1]], asks=[[px + 1, 1]]))
            for i in (1, 2)
        ])


@pytest.mark.parametrize("viewer", [web.Tape, replay.Replay])
@pytest.mark.parametrize("route", ["/meta", "/data", "/orders", "/analysis"])
def test_tape_replacement(tmp_path, viewer, route):
    path, other = tmp_path / "original", tmp_path / "second"
    record(path, 10)
    tape = viewer(path)
    q = {"coin": ["BTC"], "seq": ["2"], "side": ["buy"], "quantity": ["1"]}
    before = tape.api("/data", q)
    record(other, 20)
    other.replace(path)
    assert before != viewer(path).api("/data", q)
    with pytest.raises(ValueError, match="tape changed"):
        tape.api(route, q)


@pytest.mark.parametrize("viewer", [web.Tape, replay.Replay])
def test_append_preserves_identity(tmp_path, viewer):
    path = tmp_path / "tape"
    record(path, 10)
    tape = viewer(path)
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("BTC", "gap", 3, None, {})])
    rows = tape.api("/data", {"coin": ["BTC"]})["events"]
    assert len(rows) == (3 if viewer is web.Tape else 2)
