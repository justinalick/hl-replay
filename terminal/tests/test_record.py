import json
import threading
import time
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
        deadline = time.monotonic() + 8
        feed.capture(
            db,
            ["BTC"],
            url=f"ws://127.0.0.1:{srv.socket.getsockname()[1]}",
            pause=lambda _: None,
            stop=lambda: (
                time.monotonic() >= deadline
                or (
                    len(attempts) >= 2
                    and db.execute(
                        "SELECT count(*) FROM events WHERE kind='book'"
                    ).fetchone()[0]
                    >= 2
                )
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


def test_config_failure_does_not_reconnect(monkeypatch, tmp_path):
    def incompatible(*args, **kwargs):
        raise TypeError("unsupported ping_interval")

    monkeypatch.setattr(feed, "connect", incompatible)
    with closing(store.open_db(tmp_path / "db", True)) as db:
        with pytest.raises(ValueError, match="ping_interval"):
            feed.capture(
                db, ["SOL"], pause=lambda _: pytest.fail("retried configuration error")
            )
        assert [r["kind"] for r in store.read(db)] == ["gap", "gap"]
    with pytest.raises(feed.SubscriptionError):
        feed.decode({"channel": "error", "data": "unknown coin"}, 1, ["SOL"])


def test_bad_market_or_frame_does_not_expand_capture(monkeypatch):
    monkeypatch.setattr(feed, "info", lambda _: pytest.fail("unexpected discovery"))
    with pytest.raises(ValueError):
        feed.markets("")


@pytest.mark.parametrize(
    "key,value",
    [("time", 2**63), ("time", 1.5), ("tid", True), ("sz", "1e-999"), ("px", "1_000")],
)
def test_reject_lossy_trade_fields(key, value):
    row = {"coin": "BTC", "time": 123, "tid": 1, "side": "B", "px": "10", "sz": "1"}
    row[key] = value
    with pytest.raises(ValueError):
        feed.decode({"channel": "trades", "data": [row]}, 124, ["BTC"])


def test_snapshot_preserves_receipt_order(tmp_path, monkeypatch):
    monkeypatch.setattr(feed, "now", lambda: 10)
    monkeypatch.setattr(
        feed, "info", lambda _: {"coin": "BTC", "levels": [[], []], "time": 10}
    )
    with closing(store.open_db(tmp_path / "snap", True)) as db:
        store.append(db, [("BTC", "gap", 20, None, {})])
        feed.snapshot(db, ["BTC"])
        assert [e["recv"] for e in store.read(db)] == [20, 20, 20]
        with pytest.raises(ValueError, match="mismatch"):
            feed.snapshot(db, ["ETH", "BTC"])
        assert len(store.read(db)) == 3
