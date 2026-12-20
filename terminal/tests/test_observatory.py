import json
import sys
from contextlib import closing

import pytest
from hl_market import execution, investigation, l4, observatory, replay, store, web
from hl_market.__main__ import main


@pytest.fixture
def db(tmp_path):
    with closing(store.open_db(tmp_path / "data", True)) as conn:
        yield conn


def book(t, p=100, sz=2, c="BTC"):
    return c, "book", t, t, {"bids": [[p - 1, sz]], "asks": [[p + 1, 1], [p + 2, 2]]}


def trade(t, side="A", sz=1, **kw):
    return (
        "BTC",
        "trade",
        t,
        t,
        {"px": 100, "sz": sz, "side": side, "tid": f"{t}-{side}", **kw},
    )


def gap(t):
    return "BTC", "gap", t, None, {"reason": "<script>"}


def result(db, name="toxicity", **kw):
    return next(observatory.monitor(db, name, horizons=(100,), **kw))[0]


def test_fee_sign_and_weighting(db):
    store.append(
        db, [trade(0, "B", 3), trade(0), trade(1, bootstrap=True), book(100, 101)]
    )
    r = result(db, fee_bps=2)
    assert r["matured"] == 2 and r["negative_fraction"] == 0.5
    assert r["weighted_net_bps"] == pytest.approx(-52)
    assert r["mean_net_bps"] == pytest.approx(-2)
    assert r["bid_net_bps"] == pytest.approx(98)
    assert r["ask_net_bps"] == pytest.approx(-102)


def test_clock_and_boundaries(db):
    store.append(
        db,
        [trade(0), book(101), trade(102), gap(103), trade(104), book(103), trade(105)],
    )
    r = result(db, tolerance_ms=0)
    assert (r["expired"], r["pending"], r["interrupted"]) == (1, 2, 1)
    assert r["counts"]["late_or_untimed"] == 1 and r["weighted_net_bps"] is None
    db.execute("INSERT INTO metadata VALUES('source','node-live')")
    db.execute("UPDATE events SET exchange_ms=100 WHERE seq=2")
    assert result(db, tolerance_ms=0)["matured"] == 1


def test_crossed_book_breaks_continuity(db):
    row = book(100)
    row[-1]["bids"] = [[101, 1]]
    store.append(db, [trade(0), row, book(101)])
    assert result(db)["interrupted"] == 1
    with pytest.raises(ValueError, match="invalid"):
        execution.execute(db, "BTC", "recv", 2, "buy", 1)


def test_displayed_overlap(db):
    store.append(db, [book(0), book(100, sz=1), book(101, c="ETH")])
    r = result(db, "liquidity", band_bps=150, coin="BTC")
    assert r["bids_overlap"] == 0.5 and r["asks_overlap"] == 1
    assert r["latest"]["asks"]["band_covered"]
    assert not r["latest"]["bids"]["band_covered"]
    assert result(db, "liquidity", coin="BTC")["bids_overlap"] is None


def test_follow_incremental(db, monkeypatch):
    monkeypatch.setattr(observatory.time, "sleep", lambda _: None)
    store.append(db, [trade(0)])
    stream = observatory.monitor(db, "toxicity", horizons=(100,), follow=True)
    assert next(stream)[0]["pending"] == 1
    store.append(db, [book(100), book(200)])
    assert next(stream)[0]["matured"] == 1


def test_walk_and_shortfall(db):
    store.append(db, [book(0), book(10, 120)])
    r = execution.execute(db, "BTC", "recv", 2, "buy", 4, at_seq=1, fee_bps=1)
    assert r["unfilled"] == 1 and r["vwap"] == pytest.approx(305 / 3)
    assert r["fee_usd"] == pytest.approx(0.0305)
    assert execution.execute(db, "BTC", "recv", 1, "sell", 1)["cost_bps"] == 100
    assert execution.execute(db, "BTC", "recv", 1, "buy", 3, limit=101)["filled"] == 1
    assert (
        execution.execute(db, "BTC", "recv", 1, "sell", 3, limit=100)["cost_bps"]
        is None
    )


def test_schedule_skips_and_stops(db):
    store.append(db, [book(0), book(2000), gap(2001), book(3000)])
    r = execution.execute(db, "BTC", "recv", 4, "sell", 4, at_seq=1, slices=4)
    assert [x["slice"] for x in r["legs"]] == [1, 3]
    assert r["unfilled"] == 2 and r["stop"] == "gap"
    with pytest.raises(ValueError, match="session"):
        execution.execute(db, "BTC", "recv", 3, "buy", 1)


def test_session_report(db, tmp_path):
    store.append(
        db,
        [
            book(0),
            gap(1),
            book(2),
            trade(3, seq="<script>", time_ms="<script>"),
            gap(4),
            book(5),
        ],
    )
    r = investigation.investigate(db, 4, 6, 10, "public", "recv")
    assert r["signed_usd"] == -100
    assert [e["seq"] for e in r["timeline"]] == [2, 3, 4, 5]
    path = tmp_path / "event.html"
    investigation.report({**r, "source": "public", "clock": "receipt"}, path)
    assert "<script>" not in path.read_text() and "&lt;script&gt;" in path.read_text()
    with pytest.raises(FileExistsError):
        investigation.report(r, path)


def test_native_remove_is_not_a_second_fill(tmp_path):
    with l4.destination(tmp_path / "node", "node") as d:
        l4.write(
            d,
            *book(0),
            orders=[
                {"kind": "fill", "remove_reason": None},
                {"kind": "remove", "remove_reason": "fill"},
            ],
        )
        r = investigation.investigate(d, 1, 1, 10, "node", "exchange_ms")
        assert r["timeline"][0]["changes"] == {"fill": 1, "remove_fill": 1}


def test_panel_bounds(db, tmp_path):
    store.append(db, [trade(0), book(1000), book(2000)])
    q = {"seq": ["2"], "side": ["buy"], "quantity": ["2"]}
    path = tmp_path / "data"
    assert web.Tape(path).api("/analysis", q)["toxicity"][0]["matured"] == 1
    player = replay.Replay(path, start=2, end=2)
    assert player.api("/analysis", q)["toxicity"][0]["matured"] == 0
    with pytest.raises(ValueError, match="outside"):
        player.api("/analysis", {**q, "seq": ["3"]})


@pytest.mark.parametrize(
    "args",
    [
        "toxicity",
        "liquidity",
        "execute --coin BTC --quantity 1 --side buy",
        "investigate --at-seq 1",
    ],
)
def test_cli(db, tmp_path, monkeypatch, capsys, args):
    store.append(db, [book(0)])
    cmd, *flags = args.split()
    monkeypatch.setattr(sys, "argv", ["hl-market", cmd, str(tmp_path / "data"), *flags])
    main()
    assert json.loads(capsys.readouterr().out.splitlines()[0])["coin"] == "BTC"


def test_truncation_is_censored(db):
    store.append(db, [book(0), book(100, 101)])
    r = result(db, "liquidity", band_bps=150)
    assert r["bids_overlap"] is None and r["bids_unobserved_share"] == 1
    assert r["asks_overlap"] == 0 and r["asks_unobserved_share"] == 0


@pytest.mark.parametrize("value", [0, -1, float("inf"), float("nan")])
def test_invalid_quantities(db, value):
    store.append(db, [book(0)])
    with pytest.raises(ValueError, match="positive"):
        execution.execute(db, "BTC", "recv", 1, "sell", value)


def test_never_sweep_a_partially_written_native_block(db):
    store.append(db, [book(0), trade(10, source="node", block=2), book(10, 120)])
    with pytest.raises(ValueError, match="block close"):
        execution.execute(db, "BTC", "recv", 3, "buy", 1, at_seq=2)


def test_scheduled_execution_ignores_late_books(db):
    store.append(db, [book(0), trade(2000), book(1000, 80), book(2010, 120)])
    r = execution.execute(db, "BTC", "exchange_ms", 4, "buy", 3, at_seq=1, slices=3)
    assert [x["seq"] for x in r["legs"]] == [1, 4]
    assert r["unfilled"] == 1


def test_unavailable_flow_is_not_zero(db):
    store.append(db, [book(0), book(100)])
    assert (
        investigation.investigate(db, 1, 2, 10, "node-live", "recv")["signed_usd"]
        is None
    )


def test_late_arrival_is_rejected_only_on_exchange_clock(db):
    row = book(1100)
    store.append(db, [trade(1000), (*row[:3], 900, row[-1])])
    with pytest.raises(ValueError, match="late arrival"):
        execution.execute(db, "BTC", "exchange_ms", 2, "buy", 1)
    assert execution.execute(db, "BTC", "recv", 2, "buy", 1)["filled"] == 1
