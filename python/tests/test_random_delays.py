"""Delays per action and drawn delays (docs/random-delays.md), on the public
SOL node fixture. The engine itself is tested in Rust (tests/spec.rs,
tests/random_delays.rs); this checks what Python adds."""

from __future__ import annotations

import json

import polars as pl
import pytest

import hyperghost
from hyperghost import Delays, backtest, kit


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


def log():
    """Three kinds of action every half second for 100 s, all of them ten
    blocks slower in the last fifth."""
    return [(i * 500_000_000, a, base + (10 if i >= 160 else 0) + i % 3)
            for i in range(200) for a, base in (("cancel", 1), ("alo", 2), ("taker", 7))]


def quoter():
    return kit.JoinTouch(size=0.5, requote=10)


def same(a, b):
    return a.fills.equals(b.fills) and a.pnl == b.pnl


def test_equal_constants_are_the_plain_latency(sol):
    plain = sol.simulate(quoter(), latency=3, maker_fee=0.00015)
    each = sol.simulate(quoter(), latency=Delays(cancel=3, alo=3, taker=3), maker_fee=0.00015, seed=9)
    assert plain.fills.height > 20
    assert same(plain, each)
    assert plain.assumptions["options"]["latency"] == 3
    assert plain.assumptions["options"]["delays"] is None
    d = each.assumptions["options"]
    assert d["latency"] is None and d["delays"]["alo"] == {"constant": 3}
    assert "latency_in_blocks" in {c["code"] for c in each.caveats}


def test_kinds_are_told_apart(sol):
    class One(hyperghost.Strategy):
        def on_start(self, ctx):
            self.alo = ctx.submit("bid", round(ctx.best_bid - 1, 2), 1, "alo")
            self.ioc = ctx.submit("bid", round(ctx.best_ask + 1, 2), 1, "ioc")
            self.gtc = ctx.submit("bid", round(ctx.best_bid - 1, 2), 1, "gtc")
            self.gone = None

        def on_block(self, ctx):
            if ctx.block == 10:
                ctx.cancel(self.alo)
            if ctx.block > 10 and self.gone is None and self.alo not in ctx.open:
                self.gone = ctx.block

    s = One()
    sim = sol.simulate(s, latency={"cancel": 2, "alo": 4, "taker": 8})
    assert sim.orders["live_block"].to_list() == [3, 7, 7]
    assert s.gone == 12


@pytest.mark.parametrize("segmented", [False, True])
def test_assumptions_use_the_delays_supplied_before_callbacks(sol, segmented):
    settings = {"cancel": 2, "alo": 4, "taker": 8}
    expected = Delays.from_dict(settings).describe()

    class One(hyperghost.Strategy):
        def on_start(self, ctx):
            settings["alo"] = 7
            ctx.submit("bid", round(ctx.best_bid - 1, 2), 1, "alo")

    if segmented:
        sim = hyperghost.simulate_segments([sol], One(), latency=settings, seed=9)
    else:
        sim = sol.simulate(One(), latency=settings, seed=9)
    assert sim.orders["live_block"].to_list() == [3]
    assert sim.assumptions["options"]["delays"] == {**expected, "seed": 9}


def test_a_seed_repeats_and_assumptions_name_it(sol):
    d = Delays(log(), run_ms=20_000)
    a, b, c = (sol.simulate(quoter(), latency=d, seed=s) for s in (1, 1, 2))
    assert same(a, b) and not a.fills.equals(c.fills)
    assert a.assumptions == b.assumptions
    json.dumps(a.assumptions, allow_nan=False)
    o = a.assumptions["options"]["delays"]
    assert o["seed"] == 1 and o["run_ms"] == 20_000
    assert o["taker"] == {"samples": 200, "p50": d.quantile("taker", 0.5), "p90": d.quantile("taker", 0.9)}
    assert "delays_drawn" in {x["code"] for x in a.caveats}


def test_the_dict_form_is_json_and_draws_the_same(sol):
    d = Delays(log(), run_ms=20_000, taker=6)
    j = json.loads(json.dumps(d.to_dict()))
    assert Delays.from_dict(j) == d
    assert same(sol.simulate(quoter(), latency=d, seed=4), sol.simulate(quoter(), latency=j, seed=4))
    with pytest.raises(ValueError, match="unknown delay settings: ack"):
        Delays.from_dict({"cancel": 1, "alo": 1, "taker": 1, "ack": 3})


def test_samples_as_a_frame_or_dicts():
    rows = [{"sent_ns": t, "action": a, "blocks": k} for t, a, k in log()]
    assert Delays(rows) == Delays(pl.DataFrame(rows)) == Delays(log())


@pytest.mark.parametrize("args, kwargs, match", [
    ((), {"cancel": 1, "alo": 1}, "taker"),
    ((), {"cancel": 0, "alo": 1, "taker": 1}, "at least 1 block"),
    (([(0, "ioc", 2)],), {"cancel": 1, "alo": 1}, "cancel, alo, taker"),
    (([(0, "taker", 2)],), {"cancel": 1, "alo": 1, "run_ms": 0}, "run_ms"),
])
def test_bad_delays_say_what_is_wrong(args, kwargs, match):
    with pytest.raises(ValueError, match=match):
        Delays(*args, **kwargs)


def test_segments_draw_the_same_delays(sol, tmp_path):
    """One window at a time gives the run over the whole."""
    d = Delays(log(), run_ms=20_000)
    whole = sol.simulate(quoter(), latency=d, seed=5)
    one = hyperghost.simulate_segments([sol], quoter(), latency=d, seed=5)
    assert same(whole, one)
    assert one.assumptions["options"] == whole.assumptions["options"]


def test_from_a_measured_report(sol):
    report = {"orders": [
        {"sent_ns": 10**18 + t, "action": a, "replay_blocks": k, "oid": 5} for t, a, k in log()]}
    d = Delays.from_report(report)
    assert d == Delays(log())
    assert "oid" not in json.dumps(d.to_dict())
    assert max(s[0] for s in d.samples) == log()[-1][0], "times count from the first order"
    with pytest.raises(ValueError, match="per_order=True"):
        Delays.from_report({"place": {}})


def test_delay_range(sol):
    d = Delays(log(), run_ms=20_000)
    r = kit.delay_range(sol, quoter, d, runs=8, seed=3, maker_fee=0.00015)
    t = r["runs"]
    assert t["seed"].to_list() == list(range(3, 11))
    net = sorted(t["net"].to_list())
    assert [r["net"][k] for k in ("min", "p5", "p50", "p95", "max")] == [net[0], net[0], net[3], net[7], net[7]]
    assert net[0] < net[-1]
    assert r["losing"] == sum(x < 0 for x in net) / 8
    single = sol.simulate(quoter(), latency=d, seed=4, maker_fee=0.00015)
    assert t["net"][1] == single.pnl["net"]
    p90 = sol.simulate(quoter(), latency=d.at_quantile(0.9), maker_fee=0.00015)
    assert r["constant"]["p90"] == p90.pnl["net"]
    seg = kit.delay_range(lambda: [sol], quoter, d, runs=2, seed=3, maker_fee=0.00015)
    assert seg["runs"].equals(t.head(2))
    with pytest.raises(ValueError, match="every delay is constant"):
        kit.delay_range(sol, quoter, d.at_quantile(0.5))
    with pytest.raises(TypeError, match="sets latency itself"):
        kit.delay_range(sol, quoter, d, latency=2)


def test_passive_then_cross_survives_a_lost_cancel(sol):
    """The cancel overtakes the order; the strategy cancels again instead of
    waiting for ever."""
    # Far below the market, so that only the cancel can end the order.
    s = kit.PassiveThenCross("buy", 20, limit=1.0, patience=2)
    sim = sol.simulate(s, latency=Delays(cancel=1, alo=6, taker=2))
    assert s.crossed
    assert sim.orders["status"].to_list() == ["canceled", "expired"]


def test_a_backtest_says_that_delays_were_drawn_once_or_lots_filled_twice():
    drawn = Delays(log(), taker=6).to_dict()
    cfg = {"strategy": "join_touch", "params": {"size": 0.5}, "latencies": [drawn],
           "windows": [{"fixture": "xyz:GOLD"}]}
    note = lambda c: ["one draw" in " ".join(c["caveats"]), "same traded lots" in " ".join(c["caveats"])]
    assert note(backtest.break_even(cfg, workers=1)) == [True, False]
    assert note(backtest.break_even({**cfg, "latencies": [2]}, workers=1)) == [False, False]
    assert note(backtest.break_even({**cfg, "simulate": {"flow": "per_order"}}, workers=1)) == [True, True]


def test_a_sweep_config_can_hold_delays():
    cfg = {"strategy": "join_touch", "grid": {"size": [0.5]},
           "simulate": {"latency": Delays(log(), taker=6).to_dict(), "seed": 2},
           "train": [{"fixture": "SOL"}], "test": [{"fixture": "xyz:GOLD"}]}
    json.dumps(cfg)
    out = kit.sweep(cfg, workers=1)
    assert any("one draw" in c for c in out["caveats"])
    # Nothing is drawn where every kind has a constant, whatever log comes with it.
    for latency in (2, Delays(log(), cancel=1, alo=2, taker=6).to_dict()):
        cfg["simulate"] = {"latency": latency}
        assert not any("one draw" in c for c in kit.sweep(cfg, workers=1)["caveats"])
    cfg["simulate"] = {"latency": Delays(log(), taker=6).to_dict(), "seed": 2}
    row = kit._run({"window": {"fixture": "SOL"}, "strategy": cfg["strategy"], "params": {"size": 0.5},
                    "simulate": cfg["simulate"], "horizon_blocks": 10})
    assert row["fills"] > 0
