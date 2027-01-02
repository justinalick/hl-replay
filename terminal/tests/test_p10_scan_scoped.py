"""Scoped scans do not need to maintain rolling state on other symbols."""

from contextlib import closing

import pytest

from hl_market import scanner, store


@pytest.mark.parametrize("all_markets", [True, False])
def test_scoped_rules(tmp_path, monkeypatch, all_markets):
    rules = [dict(name="spread", all=[["spread_bps", ">", 1]], cooldown=0, coins=["A"])]
    if all_markets:
        rules.append(dict(name="other", all=[["spread_bps", ">", 1]], cooldown=0))
    measured = []
    measure = scanner.Market._measure

    def counted(self, event):
        measured.append(event["coin"])
        return measure(self, event)

    monkeypatch.setattr(scanner.Market, "_measure", counted)
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        store.append(db, [
            (coin, "book", i, i, dict(bids=[[99, 2]], asks=[[101, 1]]))
            for i, coin in enumerate("ABCA", 1)
        ])
        alerts = list(scanner.scan(db, rules))
    assert [a["seq"] for a in alerts if a["rule"] == "spread"] == [1, 4]
    assert [a["seq"] for a in alerts if a["rule"] == "other"] == ([1, 2, 3, 4] if all_markets else [])
    assert measured == list("ABCA" if all_markets else "AA")
