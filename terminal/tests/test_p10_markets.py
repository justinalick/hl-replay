"""Markets joining a live recorder after startup are selectable."""

from contextlib import closing

import pytest

from hl_market import store, web


@pytest.mark.parametrize("first", ["meta", "poll", "direct"])
def test_delayed_symbol(tmp_path, first):
    path = tmp_path / "tape"
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("SOL", "gap", 1, None, {})])
        tape = web.Tape(path, rules=[])
        assert tape.api("/meta", {})["coins"] == ["SOL"]
        store.append(db, [(c, "gap", 2, None, {}) for c in ("BTC", "xyz:GOLD", "BTC")])
        names = ["BTC", "SOL", "xyz:GOLD"]
        if first == "poll":
            page = tape.api("/data", {"coin": ["SOL"], "after": ["1"]})
            assert page["events"] == [] and page["coins"] == names
        elif first == "meta":
            assert tape.api("/meta", {})["coins"] == names
        page = tape.api("/data", {"coin": ["BTC"]})
        assert [e["seq"] for e in page["events"]] == [2, 4]
        with pytest.raises(ValueError, match="unknown coin"):
            tape.api("/data", {"coin": ["XYZ"]})
