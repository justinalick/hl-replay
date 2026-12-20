from contextlib import closing

from hl_market.scanner import Scanner, scan
from hl_market.store import append, open_db, read


def test_scan(tmp_path):
    events = [
        ("BTC", "book", t, t, {"bids": [["99.99", str(q)]], "asks": [["100.01", "1"]]})
        for t, q in [(1, 10), (2, 2), (3, 1), (4, 0.1), (6, 0.01)]
    ]
    events.insert(4, ("BTC", "gap", 5, None, {}))
    with closing(open_db(tmp_path / "db", True)) as db:
        append(db, events)
        expected = list(scan(db))
        assert [(a["seq"], a["rule"]) for a in expected] == [(2, "bid_thinning")]
        live = Scanner()
        assert expected == [a for e in read(db) for a in live.step(e)]


def test_flow():
    s = Scanner([{"name": "pressure", "all": [["delta_30s", "<", -5]], "cooldown": 0}])

    def trade(seq, c, t, side, old=False):
        return s.step(
            {
                "seq": seq,
                "coin": c,
                "kind": "trade",
                "recv": t,
                "data": {"side": side, "px": "4", "sz": "1", "bootstrap": old},
            }
        )

    assert not trade(1, "X", 1, "A", True)
    assert not trade(2, "X", 2, "A")
    assert not trade(3, "Y", 3, "A")
    assert trade(4, "X", 4, "A")[0]["values"]["delta_30s"] == -8
    assert not trade(5, "X", 30005, "A")


def test_markout(tmp_path):
    from hl_market.scanner import markout

    with closing(open_db(tmp_path / "db", True)) as db:
        alert = {"seq": 1, "coin": "BTC", "recv": 0, "values": {"mid": 100}}
        append(
            db,
            [
                ("BTC", "book", t, t, {"bids": [["100", "1"]], "asks": [["102", "1"]]})
                for t in [0, 1000]
            ],
        )
        assert round(markout(db, alert, 1)) == 100
        assert markout(db, alert, 2) is None
        append(db, [("BTC", "gap", 1200, None, {}), ("BTC", "book", 2000, 2000, {})])
        assert markout(db, alert, 2) is None
