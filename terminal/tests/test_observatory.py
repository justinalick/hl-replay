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
    r = execution.execute(
        db,
        "BTC",
        "exchange_ms",
        4,
        "buy",
        3,
        at_seq=1,
        slices=3,
        execution_policy="next",
    )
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


@pytest.mark.parametrize(
    "side,fee,cost", [("buy", 10, 110.1), ("sell", 10, 109.9), ("sell", -10, 90.1)]
)
def test_fees_reconcile_to_dollars(db, side, fee, cost):
    store.append(db, [book(0)])
    r = execution.execute(db, "BTC", "recv", 1, side, 1, fee_bps=fee)
    assert r["cost_bps"] == pytest.approx(cost)
    assert r["fee_usd"] == pytest.approx(r["vwap"] * fee / 10000)


@pytest.mark.parametrize(
    "marker", [trade(200, bootstrap=True), ("BTC", "context", 2000, None, {})]
)
def test_no_backdating(db, marker):
    store.append(db, [book(0), marker])
    with pytest.raises(ValueError, match="bootstrap|untimed"):
        execution.execute(db, "BTC", "exchange_ms", 2, "buy", 1)


def test_receipt_staleness_and_decision_time(db):
    store.append(db, [book(0), trade(200), ("BTC", "trade", 3000, 300, {"tid": 3})])
    with pytest.raises(ValueError, match="stale"):
        execution.execute(db, "BTC", "exchange_ms", 3, "buy", 1)
    leg = execution.execute(db, "BTC", "recv", 3, "buy", 1, at_seq=2)["legs"][0]
    assert leg["time_ms"] == 200 and leg["quote_age_ms"] == 200


@pytest.mark.parametrize("clock", ["recv", "exchange_ms"])
def test_next_execution_respects_sequence_on_timestamp_ties(db, clock):
    store.append(db, [book(10), trade(10), book(10, 105)])
    options = {"at_seq": 2, "execution_policy": "next"}
    prefix = execution.execute(db, "BTC", clock, 2, "buy", 1, **options)
    assert prefix["filled"] == 0 and prefix["stop"] == "end_of_tape"
    later = execution.execute(db, "BTC", clock, 3, "buy", 1, **options)
    assert later["legs"][0]["seq"] == 3 and later["vwap"] == 106
    prior = execution.execute(db, "BTC", clock, 3, "buy", 1, at_seq=2)
    assert prior["legs"][0]["seq"] == 1 and prior["vwap"] == 101
    store.append(db, [book(11, c="ETH")])
    default = execution.execute(db, "BTC", clock, 4, "buy", 1, execution_policy="next")
    assert default["legs"][0]["seq"] == 3


def test_execution_clock_and_no_future_price(db):
    store.append(db, [book(0), book(990), book(1400, 90)])
    opts = {"at_seq": 1, "slices": 2, "latency_ms": 25}
    store.append(db, [book(2000)])
    for policy, price, age, delay in [("asof", 101, 35, 25), ("next", 91, 0, 400)]:
        r = execution.execute(
            db,
            "BTC",
            "recv",
            4,
            "buy",
            2,
            execution_policy=policy,
            limit=101,
            depletion="optimistic",
            **opts,
        )
        last = r["legs"][-1]
        assert last["vwap"] == price and last["quote_age_ms"] == age
        assert last["realized_latency_ms"] == delay
        assert int(last["arrival_ns"]) == 1025000000
    r = execution.execute(db, "BTC", "recv", 1, "buy", 1, latency_ms=25)
    assert r["missed"][0]["reason"] == "end_of_tape" and r["filled"] == 0


def test_l2_replenishment_scenarios(db):
    store.append(db, [book(0, sz=1), book(500, sz=0.25), book(1000, sz=1)])
    r = execution.execute(db, "BTC", "recv", 3, "sell", 2, at_seq=1, slices=2)
    assert r["filled"] == 1
    assert r["scenarios"]["replenishment"]["filled"] == 1.75
    assert r["scenarios"]["optimistic"]["filled"] == 2


@pytest.mark.parametrize(
    "source,px,qty,interval",
    [("node", 53.873, 332.58, 56), ("oxford", 90325, 5.84799, 266)],
)
def test_unchanged_native_capacity(tmp_path, source, px, qty, interval):
    with l4.destination(tmp_path / "native", source) as d:
        for i in range(2):
            changes = (
                []
                if i
                else [
                    {
                        "kind": "add",
                        "side": "ask",
                        "oid": "1",
                        "px": px,
                        "size_after": qty,
                    }
                ]
            )
            l4.write(
                d,
                "BTC",
                "book",
                interval * i,
                interval * i,
                {"source": source, "bids": [[px - 1, 1]], "asks": [[px, qty]]},
                changes,
            )
        r = execution.execute(
            d,
            "BTC",
            "exchange_ms",
            2,
            "buy",
            2 * qty,
            at_seq=1,
            limit=px,
            slices=2,
            interval_ms=interval,
        )
        assert r["inventory"] == "order" and r["filled"] == qty
        assert r["scenarios"]["optimistic"]["filled"] == 2 * qty


@pytest.mark.parametrize("source", ["node", "node-live"])
def test_identity_resize_cancel_and_replacement(tmp_path, source):
    with l4.destination(tmp_path / "native", source) as d:
        for t, oid, kind, size in [
            (0, "a", "add", 1),
            (1, "a", "fill", 0.5),
            (2, "a", "resize", 0.75),
            (3, "b", "add", 1),
        ]:
            row = {
                "side": "ask",
                "oid": oid,
                "px": 101,
                "kind": kind,
                "size_after": size,
                "sz": size,
            }
            changes = [row]
            if t == 3 and source == "node":
                changes.insert(0, {**row, "kind": "remove", "oid": "a"})
            l4.write(
                d,
                "BTC",
                "book",
                t,
                t,
                {"source": source, "bids": [[99, 1]], "asks": [[101, size]]},
                changes,
            )
        r = execution.execute(
            d, "BTC", "exchange_ms", 4, "buy", 4, at_seq=1, slices=4, interval_ms=1
        )
        assert [x["filled"] for x in r["legs"]] == [1, 0, 0.25, 1]


def test_checkpoint_residual_is_not_new_queue(tmp_path):
    with l4.destination(tmp_path / "native", "node") as d:
        for i in (0, 1):
            changes = (
                []
                if not i
                else [
                    {
                        "kind": "fill",
                        "oid": "a",
                        "side": "ask",
                        "px": 101,
                        "size_before": 1,
                        "size_after": 0.75,
                    }
                ]
            )
            l4.write(
                d,
                "BTC",
                "book",
                i,
                i,
                {"source": "node", "bids": [[99, 1]], "asks": [[101, 1 - 0.25 * i]]},
                changes,
            )
        r = execution.execute(
            d, "BTC", "exchange_ms", 2, "buy", 2, at_seq=1, slices=2, interval_ms=1
        )
        assert r["inventory"] == "mixed" and r["filled"] == 1


def test_asof_next_and_prefix(db):
    store.append(db, [trade(0), book(99, 99)])
    assert result(db)["pending"] == 1
    store.append(db, [book(600, 101)])
    assert result(db)["weighted_net_bps"] == -100
    assert result(db, mark_policy="next")["weighted_net_bps"] == 100
    assert result(db, max_quote_age_ms=0)["expired"] == 1
    store.append(db, [book(700, 120)])
    assert result(db)["weighted_net_bps"] == -100


def test_native_nanosecond_boundaries(db):
    db.execute("INSERT INTO metadata VALUES('source','node')")
    store.append(
        db,
        [
            trade(0, ns="900000"),
            ("BTC", "book", 100, 100, {**book(100, 99)[4], "ns": "100100000"}),
            ("BTC", "book", 101, 101, {**book(101, 101)[4], "ns": "101000000"}),
        ],
    )
    assert result(db)["realized_ms"]["50"] == 99.2
    r = result(db, mark_policy="next")
    assert r["realized_ms"]["95"] == 100.1 and r["weighted_net_bps"] == 100
    assert result(db, mark_policy="next", tolerance_ms=0)["expired"] == 1


def test_native_close_horizon_and_pretrade_proxy(db):
    db.execute("INSERT INTO metadata VALUES('source','oxford')")
    store.append(db, [book(0, 101), trade(1), book(1, 103), book(90, 102)])
    r = next(
        observatory.monitor(
            db, "toxicity", horizons=(1,), mark_policy="block", fee_bps=2
        )
    )[0]
    assert r["pre_mid_source"] == "previous_block_close" and r["horizon_blocks"] == 1
    assert r["spread_capture_bps"] == 100 and r["price_movement_bps"] == 100
    assert r["paired_net_bps"] == r["weighted_net_bps"] == 198


@pytest.mark.parametrize("side,mid", [("A", 10001), ("B", 9999)])
def test_exact_breakeven(db, side, mid):
    row = trade(0, side)
    row[-1]["px"] = 10000
    store.append(db, [row, book(100, mid)])
    r = result(db, fee_bps=1)
    assert r["weighted_net_bps"] == r["negative_fraction"] == 0
    assert r["neutral_fraction"] == 1 and r["paired_net_bps"] is None


def test_missing_notional_and_rank_thresholds(db):
    store.append(
        db,
        [
            book(0),
            book(1, 101),
            trade(2),
            book(102),
            trade(103, "B", 200),
            gap(104),
            trade(105),
            book(1000),
        ],
    )
    r = result(db, min_matured=1, min_count_coverage=0.3)
    assert r["count_coverage"] == pytest.approx(1 / 3)
    assert r["notional_coverage"] == pytest.approx(1 / 202)
    assert r["interrupted_usd"] == 20000 and r["expired_usd"] == 100
    assert r["coverage_by_group"]["ge_10k"]["count_coverage"] == 0
    assert r["coverage_by_group"]["high_vol"]["matured"] == 1
    assert r["coverage_by_group"]["ask"]["prints"] == 1
    assert not r["eligible"] and r["rank"] is None
    assert (
        result(db, min_matured=1, min_count_coverage=0.3, min_notional_coverage=0)[
            "rank"
        ]
        == 1
    )


def test_pretrade_only_is_censored(db):
    store.append(db, [book(0), trade(1), trade(102), trade(100)])
    r = result(db)
    assert (r["late"], r["expired"], r["pending"], r["matured"]) == (1, 1, 1, 0)
    assert r["pending_usd"] == 100


@pytest.mark.parametrize(
    ("end_mid", "group"), [(100050, "high_vol"), (100040, "normal_vol")]
)
@pytest.mark.parametrize("start", [[99890], [99996, 99999]])
def test_volatility_threshold_after_old_moves_expire(db, end_mid, group, start):
    # At 1100 ms only the move from 100000 remains in the trailing second.
    store.append(
        db,
        [book(t, p) for t, p in enumerate(start)]
        + [book(100, 100000), book(700, end_mid), trade(1100)],
    )
    groups = result(db, max_quote_age_ms=1000)["coverage_by_group"]
    assert groups[group]["prints"] == 1


def test_time_block_bootstrap(db):
    store.append(
        db,
        [
            e
            for i in range(12)
            for e in [trade(i * 1000), book(i * 1000 + 100, 99 + i % 3)]
        ],
    )
    r = result(db, block_ms=1000)
    assert r["bootstrap_blocks"] == 12
    low, high = r["weighted_net_ci95_bps"]
    assert low < 0 < high
    assert r == result(db, block_ms=1000)
    assert result(db)["weighted_net_ci95_bps"] is None


def test_asof_does_not_consume_a_future_book(db):
    store.append(db, [book(0), book(950, 105), book(1100, 90)])
    r = execution.execute(db, "BTC", "recv", 3, "buy", 2, at_seq=1, slices=2)
    assert r["legs"][1]["seq"] == 2 and r["legs"][1]["vwap"] == 106
    assert r["legs"][1]["quote_age_ms"] == 50


def test_bootstrap_updates_do_not_double_count(db, monkeypatch):
    monkeypatch.setattr(observatory.time, "sleep", lambda _: None)
    opts = {"horizons": (100,), "block_ms": 1000, "bootstrap_reps": 100}
    stream = observatory.monitor(db, "toxicity", follow=True, **opts)
    for i in range(20):
        store.append(db, [trade(i * 500), book(i * 500 + 100, 99 + i % 4)])
        online = next(stream)
    assert online == next(observatory.monitor(db, "toxicity", **opts))


def test_execution_native_ns_delay(db):
    first = book(0)
    first[-1].update(ns="750000", source="node")
    second = book(100, 105)
    second[-1].update(ns="100100000", source="node")
    store.append(db, [first, second, book(101, 150)])
    r = execution.execute(
        db, "BTC", "exchange_ms", 3, "buy", 1, at_seq=1, latency_ms=100
    )
    assert r["legs"][0]["execution_ns"] == "100750000"
    assert r["legs"][0]["quote_age_ms"] == 0.65
    assert r["vwap"] == 106


def test_rank_only_eligible_markets(db):
    store.append(
        db,
        [
            trade(0),
            book(100),
            ("ETH", "trade", 0, 0, trade(0)[4]),
            book(100, 90, c="ETH"),
            ("ETH", "gap", 101, None, {}),
            trade(150),
        ],
    )
    rows = next(observatory.monitor(db, "toxicity", horizons=(100,), min_matured=1))
    assert [(r["coin"], r["rank"]) for r in rows] == [("ETH", 1), ("BTC", None)]


def test_cli_new_options(db, tmp_path, monkeypatch, capsys):
    store.append(db, [trade(0), book(90), book(101, 110)])
    monkeypatch.setattr(
        sys,
        "argv",
        [
            "hl-market",
            "toxicity",
            str(tmp_path / "data"),
            "--horizons",
            "100",
            "--mark-policy",
            "next",
            "--min-matured",
            "1",
            "--bootstrap-reps",
            "0",
        ],
    )
    main()
    r = json.loads(capsys.readouterr().out)
    assert r["weighted_net_bps"] == 1000 and r["rank"] == 1


@pytest.mark.parametrize(("bid", "ask"), [("2.997", "3.003"), ("99.9", "100.1")])
def test_exact_band_edges_are_visible_and_cover_the_band(db, bid, ask):
    levels = {"bids": [[bid, 1]], "asks": [[ask, 1]]}
    store.append(db, [("BTC", "book", t, t, levels) for t in (0, 100)])
    report = result(db, "liquidity", band_bps=10)
    for side, price in (("bids", bid), ("asks", ask)):
        assert report["latest"][side]["usd"] == float(price)
        assert report["latest"][side]["band_covered"]
        assert report[side + "_overlap"] == 1
