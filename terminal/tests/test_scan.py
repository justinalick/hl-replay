from contextlib import closing

from hl_market.scanner import Scanner, scan
from hl_market.store import append, open_db, read


def test_depth_includes_exact_ten_bp_edges():
    from hl_market.scanner import book_values

    values = book_values(
        {
            "bids": [["2.997", "10"], ["2.99699", "100"]],
            "asks": [["3.003", "10"], ["3.00301", "100"]],
        }
    )
    assert values["bid_usd"] == 2.997 * 10
    assert values["ask_usd"] == 3.003 * 10
    assert values["spread_bps"] == 20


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


def test_custom_rules_cli_and_follow(tmp_path, monkeypatch, capsys):
    import json
    import sys

    from hl_market.__main__ import main

    path = tmp_path / "tape"
    rules = [
        {
            "name": "small",
            "all": [["trade_usd", "<", 10]],
            "coins": ["SOL"],
            "cooldown": 0,
        }
    ]
    config = tmp_path / "rules"
    config.write_text(json.dumps(rules))
    with closing(open_db(path, True)) as db:
        append(
            db,
            [
                (c, "trade", i, i, {"tid": i, "side": "B", "px": px, "sz": 1})
                for i, (c, px) in enumerate(
                    [("BTC", 5), ("SOL", 5), ("BTC", 120000)], 1
                )
            ],
        )
        assert list(scan(db, [])) == []
        expected = list(scan(db, rules))
        assert [(a["seq"], a["rule"]) for a in expected] == [(2, "small")]
        assert next(scan(db, rules, follow=True)) == expected[0]
    monkeypatch.setattr(
        sys, "argv", ["hl-market", "scan", str(path), "--rules", str(config)]
    )
    main()
    assert json.loads(capsys.readouterr().out) == expected[0]


def test_rule_schema():
    import pytest

    rule = {"name": "r", "all": [["trade_usd", ">", 10]]}
    for bad in [
        {"coins": "BTC"},
        {"coins": []},
        {"cooldown": float("nan")},
        {"cooldown": -1},
        {"coins": [1]},
        {"all": [["trade_usd", ">", float("inf")]]},
        {"all": [["x"]]},
        {"typo": True},
    ]:
        with pytest.raises(ValueError):
            Scanner([{**rule, **bad}])


def test_non_trade_expires_signed_flow():
    engine = Scanner(
        [
            {
                "name": "bear",
                "all": [["bid_drop_pct", ">", 50], ["delta_30s", "<", -10000]],
            },
            {"name": "bull", "all": [["bid_drop_pct", ">", 50], ["delta_30s", ">", 0]]},
        ]
    )
    for i, (t, k, data) in enumerate(
        [
            (0, "trade", {"side": "A", "px": 100, "sz": 200}),
            (28000, "trade", {"side": "B", "px": 100, "sz": 1}),
            (29000, "book", {"bids": [[99.99, 20]], "asks": [[100.01, 1]]}),
            (31000, "book", {"bids": [[99.99, 1]], "asks": [[100.01, 1]]}),
        ]
    ):
        alerts = engine.step(
            {"coin": "SOL", "kind": k, "recv": t, "seq": i, "data": data}
        )
    assert [a["rule"] for a in alerts] == ["bull"]
    assert alerts[0]["values"]["delta_30s"] == alerts[0]["values"]["volume_30s"] == 100


def test_clock_and_catchup(tmp_path):
    from hl_market.scanner import markout

    with closing(open_db(tmp_path / "db", True)) as db:
        append(
            db,
            [
                (
                    "SOL",
                    "book",
                    100000 + i,
                    t,
                    {"source": "node-live", "bids": [[p, 1]], "asks": [[p + 2, 1]]},
                )
                for i, (p, t) in enumerate([(99, 1000), (100, 62000)])
            ],
        )
        alerts = list(scan(db))
        assert len(alerts) == 2 and all(a["catchup"] for a in alerts)
        assert round(markout(db, alerts[0], 61)) == 100
        assert len(list(scan(db, clock="receipt"))) == 1
        assert not list(scan(db, suppress_catchup=True))
        append(
            db,
            [
                ("SOL", "gap", 100003, None, {}),
                (
                    "SOL",
                    "book",
                    100004,
                    100004,
                    {"source": "node-live", "bids": [[99, 1]], "asks": [[101, 1]]},
                ),
            ],
        )
        assert markout(db, alerts[1], 38) is None


def test_forward_skips_late_exchange_books(tmp_path):
    from hl_market.scanner import markout

    with closing(open_db(tmp_path / "late", True)) as db:
        append(
            db,
            [
                ("BTC", "book", 1, 0, {"bids": [[99, 1]], "asks": [[101, 1]]}),
                ("BTC", "trade", 2, 2000, {"side": "A", "tid": 1, "px": 100, "sz": 1}),
                ("BTC", "book", 3, 1000, {"bids": [[110, 1]], "asks": [[112, 1]]}),
                ("BTC", "book", 4, 3000, {"bids": [[100, 1]], "asks": [[102, 1]]}),
            ],
        )
        alert = next(scan(db, clock="exchange"))
        assert round(markout(db, alert, 1)) == 100


def test_invalid_depth_cannot_trigger_alert():
    s = Scanner()
    assert not s.step(
        {
            "coin": "X",
            "seq": 1,
            "kind": "book",
            "recv": 1,
            "data": {"bids": [[99, 1], [100, 1]], "asks": [[101, 1]]},
        }
    )


def test_forward_observes_the_full_native_horizon(tmp_path):
    from hl_market.scanner import markout

    start = 1_800_000_000_000_000_500
    with closing(open_db(tmp_path / "native", True)) as db:
        append(
            db,
            [
                (
                    "SOL",
                    "book",
                    i,
                    ns // 1_000_000,
                    {
                        "source": "node",
                        "ns": str(ns),
                        "bids": [[p - 1, 1]],
                        "asks": [[p + 1, 1]],
                    },
                )
                for i, (ns, p) in enumerate(
                    [
                        (start, 100),
                        (start + 999_999_999, 90),
                        (start + 1_000_000_000, 101),
                    ]
                )
            ],
        )
        alert = next(scan(db))
        assert round(markout(db, alert, 1)) == 100
        assert alert["time_ns"] == str(start)
        assert alert["time_ms"] == start // 1_000_000


def test_native_scanner_preserves_window_edges_and_skips_late_trades():
    engine = Scanner([{"name": "flow", "all": [["trade_usd", ">", 0]], "cooldown": 0}])
    start = 1_800_000_000_000_000_500

    def trade(i, offset):
        ns = start + offset
        return engine.step(
            {
                "seq": i,
                "coin": "SOL",
                "recv": i,
                "exchange_ms": ns // 1_000_000,
                "kind": "trade",
                "data": {
                    "source": "node-live",
                    "ns": str(ns),
                    "side": "B",
                    "px": "1",
                    "sz": "1",
                },
            }
        )

    assert trade(1, 0)
    assert not trade(2, -1)
    assert trade(3, 29_999_999_999)[0]["values"]["volume_30s"] == 2
    assert trade(4, 30_000_000_000)[0]["values"]["volume_30s"] == 2


def test_cooldown_does_not_round_away_native_nanoseconds():
    engine = Scanner(
        [{"name": "trade", "all": [["trade_usd", ">", 0]], "cooldown": 0.000000249}]
    )
    start = 1_800_000_000_000_000_000
    alerts = []
    for i in (0, 248, 249):
        alerts.extend(
            engine.step(
                {
                    "seq": i + 1,
                    "coin": "SOL",
                    "kind": "trade",
                    "recv": 0,
                    "exchange_ms": start // 1_000_000,
                    "data": {
                        "source": "node",
                        "ns": str(start + i),
                        "side": "A",
                        "px": 1,
                        "sz": 1,
                    },
                }
            )
        )
    assert [a["seq"] for a in alerts] == [1, 250]


def test_volume_multiple_starts_after_twenty_complete_utc_buckets():
    for start in (0, 1):
        engine = Scanner(
            [{"name": "burst", "cooldown": 0, "all": [["volume_multiple", ">=", 5]]}]
        )

        def trade(t, size, engine=engine):
            return engine.step(
                {
                    "coin": "BTC",
                    "kind": "trade",
                    "recv": t,
                    "seq": t,
                    "data": {"px": 1, "sz": size, "side": "B"},
                }
            )

        assert not trade(start, 1)
        for slot in range(1, 20):
            assert not trade(slot * 30000, 1)
        assert bool(trade(600000, 5)) == (start == 0)
        assert trade(630000, 5)


def test_volume_baseline_reused_until_bucket_rollover(monkeypatch):
    import statistics

    from hl_market.scanner import Market

    calls = []
    median = statistics.median

    def counted(values):
        calls.append(1)
        return median(values)

    monkeypatch.setattr(statistics, "median", counted)
    market = Market()

    def trade(slot):
        return market.update(
            {
                "kind": "trade",
                "recv": slot * 30000,
                "data": {"px": 1, "sz": slot + 1, "side": "B"},
            }
        )

    for i in range(21):
        trade(i)
    calls.clear()
    assert trade(21)["volume_multiple"] == 22 / 11.5
    assert trade(21)["volume_multiple"] == 44 / 11.5
    assert len(calls) == 1
    assert trade(22)["volume_multiple"] == 23 / 12.5
    assert "volume_multiple" not in trade(50)


def test_market_created_once_per_session(monkeypatch):
    from hl_market import scanner

    created = []
    market = scanner.Market

    def counted():
        created.append(1)
        return market()

    monkeypatch.setattr(scanner, "Market", counted)
    engine = Scanner([])
    for seq, kind in enumerate(("context", "context", "gap", "context")):
        engine.step({"coin": "SOL", "seq": seq, "recv": seq, "kind": kind, "data": {}})
    assert len(created) == 2
