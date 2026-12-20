import json
import threading
from contextlib import closing

import pytest
from hl_market import feed, store
from websockets.sync.server import serve


def test_reconnect(tmp_path):
    attempts = []

    def serve_feed(ws):
        attempts.append(1)
        for _ in range(3):
            sub = json.loads(ws.recv())["subscription"]
            ws.send(
                json.dumps(
                    {"channel": "subscriptionResponse", "data": {"subscription": sub}}
                )
            )
        trade = {
            "coin": "BTC",
            "px": "101",
            "sz": "1",
            "time": 1,
            "tid": 345,
            "side": "B",
            "users": ["a", "b"],
        }
        ws.send(json.dumps({"channel": "trades", "data": [trade, trade]}))
        ws.send(
            json.dumps(
                {
                    "channel": "l2Book",
                    "data": {
                        "coin": "BTC",
                        "time": 2,
                        "levels": [[{"px": "99", "sz": "1"}], []],
                    },
                }
            )
        )

    with (
        serve(serve_feed, "127.0.0.1", 0) as srv,
        closing(store.open_db(tmp_path / "test", True)) as db,
    ):
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        feed.capture(
            db,
            ["BTC"],
            url=f"ws://127.0.0.1:{srv.socket.getsockname()[1]}",
            pause=lambda _: None,
            stop=lambda: (
                len(attempts) >= 2
                and db.execute(
                    "SELECT count(*) FROM events WHERE kind='book'"
                ).fetchone()[0]
                >= 2
            ),
        )
        rows = store.read(db)
        assert [x["kind"] for x in rows] == [
            "gap",
            "trade",
            "book",
            "gap",
            "gap",
            "book",
            "gap",
        ]
        assert rows[1]["data"]["bootstrap"] and "users" not in rows[1]["data"]
        assert store.export(db, tmp_path / "export") == 7
        store.prune(db, rows[-1]["recv"] + 1)
        assert store.read(db) == []
        srv.shutdown()
        thread.join(3)


def test_limit(tmp_path):
    with (
        closing(store.open_db(tmp_path / "test", True)) as db,
        pytest.raises(ValueError),
    ):
        feed.capture(db, list(range(334)))
