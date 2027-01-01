from contextlib import closing
from decimal import localcontext

import pytest
from hl_market import replay, scanner, store


def test_replay(tmp_path):
    path = tmp_path / "db"
    with closing(store.open_db(path, True)) as db:
        store.append(
            db,
            [
                (
                    "BTC",
                    "book",
                    1,
                    1,
                    {"bids": [["99.99", str(q)]], "asks": [["100.01", "1"]]},
                )
                for q in [10, 1, 0.1]
            ]
            + [("ETH", "gap", 2, None, {})],
        )
        session = replay.Replay(path, start=2, at=2)
        store.append(db, [("BTC", "gap", 3, None, {})])
        result = session.api("/data", {"coin": ["BTC"]})
        assert [e["seq"] for e in result["events"]] == [2, 3]
        assert result["alerts"] == list(scanner.scan(db))
        assert result["alerts"][0]["seq"] == 2
        assert session.api("/meta", {})["initial"] == "BTC"
        for options in [
            {"start": 3, "end": 1},
            {"at": 6},
            {"coin": "ETH", "at": 2},
            {"coin": "BAD"},
        ]:
            with pytest.raises(ValueError):
                replay.Replay(path, **options)


def test_clip(tmp_path, monkeypatch):
    monkeypatch.setattr(replay, "LIMIT", 4)
    path = tmp_path / "db"
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("X", "gap", i, None, {}) for i in range(10)])
    clip = replay.Replay(path, at=6).api("/data", {"coin": ["X"]})
    assert clip["limited"]
    assert [e["seq"] for e in clip["events"]] == [4, 5, 6, 7]


def test_expired_trade_cannot_trigger_flow_alert_in_replay(tmp_path):
    path = tmp_path / "db"
    rules = [{"name": "buy", "all": [["delta_30s", ">", 0]], "cooldown": 0}]

    def trade(t, side, size):
        data = {"tid": t, "px": "99999", "sz": size, "side": side}
        return "BTC", "trade", t, t, data

    with closing(store.open_db(path, True)) as db:
        store.append(
            db,
            [
                trade(0, "B", "1"),
                trade(29000, "B", "0.01"),
                ("ETH", "gap", 29500, None, {}),
                trade(30000, "A", "0.01"),
                trade(31000, "B", "0.01"),
            ],
        )
        alerts = list(scanner.scan(db, rules))

    # At #4 the first buy expires and the two remaining prints cancel exactly.
    with localcontext() as ctx:
        ctx.prec = 5
        clip = replay.Replay(path, start=4, at=4, rules=rules).api(
            "/data", {"coin": ["BTC"]}
        )
    assert clip["alerts"] == [a for a in alerts if a["seq"] >= 4]
    assert [a["seq"] for a in clip["alerts"]] == [5]
    assert clip["alerts"][0]["values"]["volume_30s"] == 2999.97
