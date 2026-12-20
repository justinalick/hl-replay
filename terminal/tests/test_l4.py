import json
from argparse import Namespace
from decimal import Decimal
from pathlib import Path

import pytest
from hl_market import l4, replay, store, web


@pytest.mark.parametrize("coin,books,fills", [("SOL", 8259, 931), ("BTC", 1776, 3253)])
def test_archive(tmp_path, coin, books, fills):
    h = pytest.importorskip("hl_replay")
    path = tmp_path / "archive"
    source = "node" if coin == "SOL" else "oxford"
    session = (
        h.NodeReplay(**h.node_fixture_paths())
        if coin == "SOL"
        else h.OxfordReplay(*h.fixture_paths())
    )
    with l4.destination(path, source) as db:
        assert l4.archive(db, session, coin, source, 2) == books
        assert (
            db.execute("SELECT COUNT(*) FROM events WHERE kind='trade'").fetchone()[0]
            == fills
        )
        assert (
            db.execute("SELECT SUM(json_array_length(payload)) FROM orders").fetchone()[
                0
            ]
            == session.report["events"]
        )
        seq, payload = db.execute(
            "SELECT seq,payload FROM events WHERE kind='book' ORDER BY seq DESC LIMIT 1"
        ).fetchone()
        book = json.loads(payload)
        native = session.top_of_book(depth=2).row(-1, named=True)
        assert book["bids"][1] == [native["bid_px_1"], native["bid_sz_1"]]
        assert book["asks"][0] == [native["ask_px_0"], native["ask_sz_0"]]
        trade = json.loads(
            db.execute(
                "SELECT payload FROM events WHERE kind='trade' ORDER BY seq LIMIT 1"
            ).fetchone()[0]
        )
        event = next(
            e for e in session.events().iter_rows(named=True) if e["kind"] == "fill"
        )
        assert trade["side"] == ("B" if event["side"] == "ask" else "A")
        assert Decimal(trade["sz"]) == Decimal(str(event["size_before"])) - Decimal(
            str(event["size_after"])
        )
    viewer = replay.Replay(path, start=seq)
    rows = viewer.api("/orders", {"seq": [str(seq)]})
    assert len(rows) == book["changes"]
    assert rows[-1]["oid"] == str(session.events().row(-1, named=True)["oid"])
    with pytest.raises(ValueError):
        viewer.api("/orders", {"seq": ["1"]})
    with pytest.raises(FileExistsError), l4.destination(path, source):
        pass


def test_live_queue_and_gap(tmp_path):
    class Reader:
        def updates(self, seconds):
            for block, serving in [
                (1, True),
                (1, True),
                (2, False),
                (4, True),
                (7, True),
            ]:
                yield {
                    "block": block,
                    "block_time_ns": block * 1000000,
                    "health": {
                        "serving": serving,
                        "verified_at": 1,
                        "reason": "lost sync",
                    },
                    "notes": [],
                }

        def l2(self, coin, depth):
            return [("bid", 10, 0.3, 2), ("ask", 11, 2, 1)]

        def l4(self, coin):
            return [
                ("bid", 10, 2**60, 0.1),
                ("bid", 10, 8, 0.2),
                ("bid", 9, 9, 100),
                ("ask", 11, 10, 2),
            ]

    path = tmp_path / "node"
    with l4.destination(path, "node-live") as db:
        l4.follow(db, Reader(), ["X"], 1)
        events = store.read(db)
    assert [e["kind"] for e in events] == ["gap", "book", "gap", "book", "book", "gap"]
    assert events[2]["data"]["reason"] == "lost sync"
    assert events[3]["data"]["span"] is None
    assert events[4]["data"]["span"] == 3
    orders = web.Tape(path).api("/orders", {"seq": ["2"]})
    assert [o["oid"] for o in orders] == [str(2**60), "8", "10"]
    assert [o["ahead"] for o in orders] == ["0", "0.1", "0"]


def test_mirror():
    args = Namespace(
        coin="BTC",
        mirror="root",
        hour="20251201-02",
        diffs=None,
        statuses=None,
        trades=None,
    )
    assert l4.oxford_paths(args) == (
        Path("root/book_diffs/20251201/ex2.gz"),
        Path("root/orders/20251201/btc_02.data.gz"),
        Path("root/trades/20251201/2.gz"),
    )
    args.trades = "other"
    with pytest.raises(ValueError):
        l4.oxford_paths(args)


def test_native_queue():
    h = pytest.importorskip("hl_replay")
    with h.LiveDemo(speed=5) as demo:
        for u in demo.live.updates(seconds=8):
            if u["health"]["serving"]:
                book, rows = l4.snapshot(demo.live, "SOL", 3)
                assert book["bids"] and book["asks"] and rows
                for r in rows:
                    assert float(r["ahead"]) == pytest.approx(
                        demo.live.queue_ahead("SOL", int(r["oid"]))
                    )
                return
    pytest.fail("LiveDemo did not seed a book")


def test_queue_delta_random_seeks_and_gap(tmp_path, monkeypatch):
    monkeypatch.setattr(l4, "KEYFRAME", 3)
    path = tmp_path / "db"
    expected = {}
    with l4.destination(path, "node-live") as db:
        queues = l4.Queues()
        with db:
            for i in range(12):
                if i == 7:
                    queues.previous.clear()
                for coin in ["X", "Y"]:
                    rows = [
                        {"side": "bid", "px": 1, "oid": coin + str(j), "sz": j}
                        for j in range(25)
                    ]
                    if i % 2:
                        rows.reverse()
                    if i % 4:
                        rows.append({"side": "ask", "px": 2, "oid": str(i)})
                    if i == 5:
                        rows = []
                    l4.write(db, coin, "book", i, i, {}, rows, queues)
                    expected[len(expected) + 1] = rows
        assert db.execute("SELECT sum(length(payload)) FROM orders").fetchone()[
            0
        ] < sum(len(json.dumps(v)) for v in expected.values())
        for seq in reversed(expected):
            assert l4.unpack(db, seq) == expected[seq]
        with db:
            db.execute("DELETE FROM orders WHERE seq<15")
        assert l4.unpack(db, 15) == expected[15]


def test_failed_archive_can_retry_without_clobbering_live_tape(tmp_path):
    path = tmp_path / "archive"
    with pytest.raises(ValueError, match="broken"), l4.destination(path, "oxford"):
        raise ValueError("broken")
    assert not path.exists()
    with pytest.raises(ValueError, match="broken"), l4.destination(path, "node-live"):
        raise ValueError("broken")
    assert path.exists()
    with pytest.raises(FileExistsError), l4.destination(path, "node"):
        pass
    assert path.exists()
