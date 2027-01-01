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


def test_failed_export_leaves_nothing_and_retry_works(tmp_path, monkeypatch):
    import polars as pl

    rows = 25000
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        store.append(
            db,
            [
                ("BTC", "trade", i, i, {"px": "1", "sz": "1", "side": "B", "tid": i})
                for i in range(rows)
            ],
        )
        real = pl.DataFrame.write_parquet
        calls = []

        def flaky(self, *args, **kwargs):
            calls.append(1)
            if len(calls) == 2:
                raise OSError("disk full (simulated)")
            return real(self, *args, **kwargs)

        monkeypatch.setattr(pl.DataFrame, "write_parquet", flaky)
        out = tmp_path / "exports" / "out"
        with pytest.raises(OSError, match="disk full"):
            store.export(db, out)
        assert not out.exists()
        assert list(out.parent.iterdir()) == []
        monkeypatch.setattr(pl.DataFrame, "write_parquet", real)
        assert store.export(db, out) == rows
        assert json.loads((out / "manifest.json").read_text())["rows"] == rows
        assert pl.read_parquet(out / "**" / "*.parquet").height == rows
        assert [p.name for p in out.parent.iterdir()] == ["out"]
        with pytest.raises(FileExistsError):
            store.export(db, out)
        assert (out / "manifest.json").exists()


def _serve_bad_frame(frame, attempts):
    def serve_feed(ws):
        attempts.append(1)
        for _ in range(3):
            sub = json.loads(ws.recv())["subscription"]
            ws.send(
                json.dumps(
                    {"channel": "subscriptionResponse", "data": {"subscription": sub}}
                )
            )
        if len(attempts) == 1:
            ws.send(json.dumps(frame))
        else:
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
        try:
            ws.recv(timeout=5)
        except Exception:
            pass

    return serve_feed


@pytest.mark.parametrize(
    "frame",
    [
        {"channel": "trades", "data": None},
        {"channel": "trades", "data": {"coin": "BTC"}},
        {"channel": "l2Book", "data": None},
        {"channel": "l2Book", "data": ["BTC"]},
        {"channel": "activeAssetCtx", "data": {"coin": "BTC", "ctx": None}},
        {"channel": "subscriptionResponse", "data": None},
        ["not", "an", "object"],
    ],
)
def test_malformed_frame_reconnects_with_gap(tmp_path, frame):
    attempts = []
    with (
        serve(_serve_bad_frame(frame, attempts), "127.0.0.1", 0) as srv,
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
                or db.execute("SELECT count(*) FROM events WHERE kind='book'").fetchone()[0]
                >= 1
            ),
        )
        srv.shutdown()
        thread.join(3)
        kinds = [x["kind"] for x in store.read(db)]
    assert len(attempts) >= 2
    assert kinds == ["gap", "gap", "gap", "book", "gap"]


def test_malformed_frame_is_a_value_error():
    for message in (
        {"channel": "activeAssetCtx", "data": {"coin": "BTC", "ctx": None}},
        {"channel": "trades", "data": None},
        {"channel": "l2Book", "data": {"coin": "BTC", "time": 1, "levels": None}},
    ):
        with pytest.raises(feed.MalformedFrame):
            feed.decode(message, 1, ["BTC"])
    with pytest.raises(feed.SubscriptionError):
        feed.decode({"channel": "error", "data": None}, 1, ["BTC"])


def test_subscription_rejection_stays_fatal(tmp_path):
    attempts = []
    frame = {"channel": "error", "data": "Invalid subscription"}
    with (
        serve(_serve_bad_frame(frame, attempts), "127.0.0.1", 0) as srv,
        closing(store.open_db(tmp_path / "test", True)) as db,
    ):
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        with pytest.raises(ValueError, match="check recorder configuration"):
            feed.capture(
                db,
                ["BTC"],
                url=f"ws://127.0.0.1:{srv.socket.getsockname()[1]}",
                pause=lambda _: pytest.fail("retried a subscription rejection"),
            )
        srv.shutdown()
        thread.join(3)
        assert [x["kind"] for x in store.read(db)] == ["gap", "gap"]
    assert attempts == [1]


def _tape(tmp_path, rows=3):
    db = store.open_db(tmp_path / "tape", True)
    store.append(
        db,
        [
            ("BTC", "trade", i, i, {"px": "1", "sz": "1", "side": "B", "tid": i})
            for i in range(rows)
        ],
    )
    return db


def test_export_preserves_unrelated_empty_lock_path(tmp_path):
    import os

    lock = tmp_path / ".out.hyperghost-export.lock"
    lock.touch()
    with closing(_tape(tmp_path)) as db:
        if os.name == "nt":
            with pytest.raises(FileExistsError):
                store.export(db, tmp_path / "out")
        else:
            assert store.export(db, tmp_path / "out") == 3
    assert lock.read_bytes() == b""


def test_competing_export_cannot_discard_first_batch(tmp_path, monkeypatch):
    import polars as pl

    out = tmp_path / "exports" / "out"
    write = pl.DataFrame.write_parquet
    competing = False
    attempts = []

    def overlap(self, *args, **kwargs):
        nonlocal competing
        if competing:
            raise OSError("competing write failed")
        write(self, *args, **kwargs)
        if not attempts:
            competing = True
            with (
                closing(store.open_db(tmp_path / "tape")) as other,
                pytest.raises(OSError) as error,
            ):
                store.export(other, out)
            attempts.append(error.value)
            competing = False

    monkeypatch.setattr(pl.DataFrame, "write_parquet", overlap)
    with closing(_tape(tmp_path, rows=10001)) as db:
        assert store.export(db, out) == 10001
    assert json.loads((out / "manifest.json").read_text())["rows"] == 10001
    assert pl.read_parquet(out / "**" / "*.parquet").height == 10001
    assert isinstance(attempts[0], FileExistsError)
    assert list(out.parent.iterdir()) == [out]


def test_export_has_umask_permissions(tmp_path):
    # Audit R5d: the staged directory must not keep mkdtemp's mode 0700.
    import os

    old = os.umask(0o027)
    try:
        with closing(_tape(tmp_path)) as db:
            store.export(db, tmp_path / "exports" / "out")
    finally:
        os.umask(old)
    out = tmp_path / "exports" / "out"
    for path in [out, *out.rglob("*")]:
        want = 0o750 if path.is_dir() else 0o640
        assert path.stat().st_mode & 0o777 == want, path


def test_export_preserves_completed_and_unrelated_lookalikes(tmp_path):
    import polars as pl

    out = tmp_path / "out"
    completed = tmp_path / ".out.partial-0123456789abcdef"
    notes = tmp_path / ".out.partial-123456789abcdef0"
    notes.mkdir()
    (notes / "keep").write_text("notes")
    with closing(_tape(tmp_path)) as db:
        store.export(db, completed)
        store.export(db, out)
    assert (completed / "manifest.json").is_file()
    assert pl.read_parquet(completed / "**" / "*.parquet").height == 3
    assert (notes / "keep").read_text() == "notes"


def test_export_removes_stale_partials_of_its_name(tmp_path):
    # Audit R5e: polars globs such as exports/**/*.parquet match hidden
    # directories, so a killed export's .out.partial-* would be read as data.
    import subprocess
    import sys

    import polars as pl

    exports = tmp_path / "exports"
    keep = [".other.partial-0123456789abcdef", ".out.partial-notes"]
    for name in keep:
        (exports / name / "x").mkdir(parents=True)
        pl.DataFrame({"seq": [99]}).write_parquet(exports / name / "x" / "1.parquet")
    crash = """
import os, sys
import polars as pl
from hl_market import store

write = pl.DataFrame.write_parquet
def abort_after_write(self, *args, **kwargs):
    write(self, *args, **kwargs)
    os._exit(9)

pl.DataFrame.write_parquet = abort_after_write
store.export(store.open_db(sys.argv[1]), sys.argv[2])
"""
    with closing(_tape(tmp_path)) as db:
        child = subprocess.run(
            [sys.executable, "-c", crash, tmp_path / "tape", exports / "out"],
            timeout=30,
        )
        assert child.returncode == 9
        assert not (exports / "out").exists()
        assert store.export(db, exports / "out") == 3
    assert sorted(p.name for p in exports.iterdir()) == [*keep, "out"]
    assert pl.scan_parquet(exports / "out" / "**" / "*.parquet").collect().height == 3


def test_subscription_timeout_reports_missing_ack(tmp_path, monkeypatch, capsys):
    from contextlib import nullcontext
    from unittest.mock import Mock

    socket = Mock()
    socket.recv.side_effect = TimeoutError
    monkeypatch.setattr(feed, "connect", lambda *a, **kw: nullcontext(socket))
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        feed.capture(db, ["BTC"], stop=lambda: socket.recv.called)
    assert "subscription acknowledgement missing" in capsys.readouterr().err


def test_subscription_wait_uses_remaining_deadline(tmp_path, monkeypatch):
    from contextlib import nullcontext

    waits = []

    class Socket:
        def send(self, _):
            pass

        def recv(self, timeout):
            waits.append(timeout)
            if len(waits) == 3:
                raise TimeoutError
            channel = ("trades", "activeAssetCtx")[len(waits) - 1]
            return json.dumps({
                "channel": "subscriptionResponse",
                "data": {"subscription": {"coin": "BTC", "type": channel}},
            })

    monkeypatch.setattr(feed, "connect", lambda *a, **kw: nullcontext(Socket()))
    monkeypatch.setattr(feed.time, "monotonic", lambda: 10 * len(waits))
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        feed.capture(db, ["BTC"], lite=True, stop=lambda: len(waits) == 3)
    assert waits == [20, 10, 45]
