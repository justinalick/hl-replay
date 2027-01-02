"""Rows and scanner alerts in a live response describe one snapshot."""

from contextlib import closing

import pytest

from hl_market import store, web


@pytest.mark.parametrize("prune", [True, False])
def test_concurrent_retention(tmp_path, prune, monkeypatch):
    path = tmp_path / "tape"
    with closing(store.open_db(path, True)) as writer:
        store.append(writer, [
            ("BTC", "book", 1, 1, dict(bids=[[99, 1]], asks=[[101, 1]]))
        ])
        tape = web.Tape(path, rules=[dict(name="wide", all=[["spread_bps", ">", 1]])])
        original = web.read

        def interleaved(*args, **kwargs):
            page = original(*args, **kwargs)
            if kwargs.get("limit") == 20000:
                if prune:
                    store.prune(writer, 2)
                else:
                    store.append(writer, [("BTC", "gap", 2, None, {})])
            return page

        monkeypatch.setattr(web, "read", interleaved)
        result = tape.api("/data", {"coin": ["BTC"]})
        assert [a["seq"] for a in result["alerts"]] == [1]
        assert [e["seq"] for e in result["events"]] == [1]
        monkeypatch.setattr(web, "read", original)
        refreshed = tape.api("/data", {"coin": ["BTC"]})
        assert [e["seq"] for e in refreshed["events"]] == ([] if prune else [1, 2])
