from contextlib import closing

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
