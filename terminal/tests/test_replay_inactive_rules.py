"""An excluded market has no scanner state to warm up."""

from contextlib import closing

import pytest
from hl_market import replay, scanner, store, web

RULE = dict(name="wide", all=[["spread_bps", ">", 1]], cooldown=0)


@pytest.mark.parametrize("rules", [[], [dict(RULE, coins=["Y"])]])
def test_replay_does_not_decode_history_with_no_matching_rule(tmp_path, rules, monkeypatch):
    path = tmp_path / "tape"
    with closing(store.open_db(path, True)) as db:
        store.append(db, [
            ("X", "book", i, i, dict(bids=[[99, 1]], asks=[[101, 1]]))
            for i in range(12)
        ])
    calls = []
    step = scanner.Scanner.step

    def count(engine, event):
        calls.append(event["seq"])
        return step(engine, event)

    monkeypatch.setattr(scanner.Scanner, "step", count)
    q = {"coin": ["X"]}
    data = replay.Replay(path, start=10, rules=rules).api("/data", q)
    assert [e["seq"] for e in data["events"]] == [10, 11, 12]
    assert data["alerts"] == [] and calls == []
    if not rules:
        assert web.Tape(path, rules=[]).data("X", 0)["alerts"] == []
        assert not calls
    enabled = replay.Replay(path, start=10, rules=[RULE]).api("/data", q)
    assert calls == list(range(1, 13))
    assert [a["seq"] for a in enabled["alerts"]] == [10, 11, 12]
