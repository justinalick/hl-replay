import json
from argparse import Namespace
from decimal import Decimal
from pathlib import Path

import pytest
from hl_market import l4, replay, scanner, store, web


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
        def block_updates(self, depth, seconds):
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
                    "reset": False,
                    "markets": {
                        "X": {
                            "l2": self.l2("X", depth),
                            "l4": self.l4("X"),
                            "executions": [],
                        }
                    },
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
    assert [e["kind"] for e in events] == [
        "gap",
        "book",
        "gap",
        "book",
        "gap",
        "book",
        "gap",
    ]
    assert events[2]["data"]["reason"] == "lost sync"
    assert events[4]["data"]["reason"] == "expected 5, received 7"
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
                book, rows = l4.snapshot(
                    {"l2": demo.live.l2("SOL", 3), "l4": demo.live.l4("SOL")}
                )
                assert book["bids"] and book["asks"] and rows
                for r in rows:
                    assert float(r["ahead"]) == pytest.approx(
                        demo.live.queue_ahead("SOL", int(r["oid"]))
                    )
                return
    pytest.fail("LiveDemo did not seed a book")


@pytest.mark.parametrize("coin", ["SOL", "xyz:GOLD"])
def test_native_burst_to_sqlite(tmp_path, coin):
    import gzip
    import shutil

    h = pytest.importorskip("hl_replay")
    paths = h.node_fixture_paths(coin)
    archived = h.NodeReplay(**paths)
    checkpoint = Path(paths["checkpoints"][0])
    end = archived.report["verified_to"]
    start = int(checkpoint.name.split("_")[-3])
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(checkpoint, ck)
    streams = {}
    for channel, key in [
        ("raw_book_diffs", "diffs"),
        ("fills", "fills"),
        ("order_statuses", "statuses"),
    ]:
        if paths.get(key):
            directory = tmp_path / f"node_{channel}_by_block" / "hourly" / "20260206"
            directory.mkdir(parents=True)
            streams[key] = directory / "16"
    live = h.Live(tmp_path, ck, {coin: paths["sz_decimals"]})
    for key, file in streams.items():
        with gzip.open(paths[key], "rb") as source, file.open("wb") as dest:
            shutil.copyfileobj(source, dest)

    class Burst:
        def __init__(self, reader):
            self.reader = reader

        def block_updates(self, depth, seconds):
            for u in self.reader.block_updates(depth, seconds):
                yield u
                if u["block"] == end:
                    return
            pytest.fail("reader did not drain the burst")

    with l4.destination(tmp_path / "stream.db", "node-live") as db:
        l4.follow(db, Burst(live), [coin], 2, seconds=60)
        books = db.execute("SELECT payload FROM events WHERE kind='book' ORDER BY seq")
        heights = [json.loads(row[0])["block"] for row in books]
        assert heights == list(range(start + 1, end + 1))
        counts = live.stats()["integrity"]
        assert all(
            c["expected"] == c["received"] == 10000
            and c["missing"] == c["duplicates"] == 0
            for c in counts.values()
        )
        with db:
            db.execute(
                "UPDATE events SET recv=2000000000000+seq WHERE exchange_ms IS NOT NULL"
            )
        automatic = list(scanner.scan(db))
        assert automatic == list(scanner.scan(db, clock="exchange"))
        assert len(automatic) == (24 if coin == "SOL" else 21)
        assert not list(scanner.scan(db, suppress_catchup=True))
        assert all(a["catchup"] for a in automatic)
        trades = [
            json.loads(row[0])
            for row in db.execute(
                "SELECT payload FROM events WHERE kind='trade' ORDER BY seq"
            )
        ]
        fills = [
            e for e in archived.events().iter_rows(named=True) if e["kind"] == "fill"
        ]
        assert len(trades) == len(fills) > 0
        for trade, e in zip(trades, fills, strict=True):
            assert (
                trade["block"],
                trade["maker_oid"],
                trade["ns"],
                trade["px"],
                trade["side"],
            ) == (
                e["height"],
                str(e["oid"]),
                str(e["ts_ns"]),
                e["px"],
                "B" if e["side"] == "ask" else "A",
            )
            assert Decimal(str(trade["sz"])) == Decimal(
                str(e["size_before"])
            ) - Decimal(str(e["size_after"]))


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


def test_reseed_replays_no_duplicate_executions(tmp_path):
    class Reader:
        def block_updates(self, depth, seconds):
            for height, reset in [(3, False), (2, True), (3, False), (4, False)]:
                yield {
                    "health": {"serving": True, "verified_at": 1},
                    "block": height,
                    "block_time_ns": height * 1000000,
                    "reset": reset,
                    "markets": {
                        "BTC": {
                            "l2": [],
                            "l4": [],
                            "executions": [
                                {
                                    "seq": 1,
                                    "side": "B",
                                    "px": 5,
                                    "sz": 1,
                                    "maker_oid": 1,
                                }
                            ],
                        }
                    },
                }

    with l4.destination(tmp_path / "live", "node-live") as db:
        l4.follow(db, Reader(), ["BTC"], 2)
        rows = store.read(db)
        for kind in ("trade", "book"):
            assert [e["data"]["block"] for e in rows if e["kind"] == kind] == [3, 4]
        assert rows[3]["kind"] == "gap"
