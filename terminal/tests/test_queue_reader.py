import sqlite3
import json
import zlib

import pytest
from hl_market import l4
from hl_market.depletion import Inventory


def test_incremental_inventory_reads_one_patch_per_close(tmp_path, monkeypatch):
    monkeypatch.setattr(l4, "KEYFRAME", 4)
    with l4.destination(tmp_path / "db", "node-live") as db:
        queues = l4.Queues()
        with db:
            for n in range(12):
                if n == 6:
                    queues.previous.clear()
                for coin in ("X", "Y"):
                    orders = [
                        {"side": "ask", "px": 10, "oid": coin + str(i), "sz": i + 1}
                        for i in (range(2) if n % 2 else reversed(range(2)))
                    ]
                    if n == 3:
                        orders = []
                    l4.write(db, coin, "book", n, n, {"asks": []}, orders, queues)
        rows = [{"seq": i, "data": {"asks": []}} for i in range(1, 25, 2)]
        expected = {i: l4.unpack(db, i) for i in range(1, 25)}
        inv = Inventory(db, "buy", "node-live")
        queries = []
        db.set_trace_callback(queries.append)
        for row in rows:
            inv.observe(row)
            assert list(inv.levels.get(10, {})) == [
                o["oid"] for o in expected[row["seq"]]
            ]
        db.set_trace_callback(None)
        assert sum("FROM orders" in sql for sql in queries) == len(rows)
        reader = l4.QueueReader(db)
        for seq in (1, 7, 3, 5, 2, 4, 9, 13, 15, 15):
            assert reader.read(seq) == expected[seq]
        db.execute("DELETE FROM orders WHERE seq=15")
        with pytest.raises(ValueError, match="incomplete"):
            reader.read(17)


def test_cache_cannot_extend_ancestry_limit_or_bypass_invalid_parent(
    tmp_path, monkeypatch
):
    monkeypatch.setattr(l4, "KEYFRAME", 2)
    with l4.destination(tmp_path / "db", "node-live") as db:
        for i, parent in enumerate((None, 1, 2, 4), 1):
            payload = zlib.compress(json.dumps([parent, [], []]).encode())
            db.execute("INSERT INTO orders VALUES (?,?)", (i, payload))
        reader = l4.QueueReader(db)
        assert reader.read(1) == reader.read(2) == []
        with pytest.raises(ValueError, match="keyframe"):
            reader.read(3)
        with pytest.raises(ValueError, match="ancestry"):
            reader.read(4)
        db.execute("INSERT INTO orders VALUES (5,'[1]')")
        assert reader.read(5) == [1]


def test_rollback_invalidates_cached_order_queue():
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE orders(seq INTEGER PRIMARY KEY, payload BLOB)")
    q = l4.Queues()
    row = dict(side="bid", px="100", oid="1", sz="1", ahead="0")
    for i in (1, 2):
        db.execute("INSERT INTO orders VALUES (?,?)", (i, q.pack("A", i, [row])))
    db.commit()
    reader = l4.QueueReader(db)
    temp = l4.Queues().pack("A", 1, [dict(row, sz="9")])
    db.execute("UPDATE orders SET payload=? WHERE seq=1", (temp,))
    assert reader.read(1)[0]["sz"] == "9"
    db.rollback()
    assert reader.read(2) == l4.QueueReader(db).read(2) == [row]
    db.close()
