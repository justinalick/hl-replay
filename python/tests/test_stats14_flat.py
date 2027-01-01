"""A flat PnL bucket can contain two fills at the same price."""

import hyperghost
from hyperghost import backtest


class RoundTrip(hyperghost.Strategy):
    def on_block(self, ctx):
        if ctx.block == 6:
            ctx.submit("bid", 60.0, 0.3, "ioc")
        if ctx.block == 27:
            ctx.submit("ask", 50.0, 0.3, "ioc")


def test_flat_round_trip_is_not_an_idle_strategy():
    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("SOL"))
    sim = replay.simulate(RoundTrip(), latency=1)
    assert sim.fills["px"].to_list() == [53.867, 53.867]
    result = backtest.interval(replay, sim)
    assert result["active_buckets"] == result["net"] == 0
    assert result["verdict"] == "too_short"
    assert backtest.interval(replay, sim, bucket_s=1)["active_buckets"] > 0


def test_delay_and_fold_verdicts_use_the_fills_of_their_own_runs():
    cfg = {"strategy": f"{__name__}:RoundTrip"}
    sol, gold = {"fixture": "SOL"}, {"fixture": "xyz:GOLD"}
    report = backtest.break_even({**cfg, "windows": [sol], "latencies": [1]}, workers=1)
    row, = report["rows"]
    assert (row["fills"], row["verdict"]) == (2, "too_short")
    assert not any("nothing traded" in c for c in report["caveats"])

    walk = backtest.walk_forward({**cfg, "grid": {}, "steps": [sol, gold],
                                  "simulate": {"latency": 1}}, workers=1)
    fold, = walk["folds"]
    assert fold["train"]["verdict"] == "too_short"
    assert fold["luck_p"] is None
    assert walk["test"] == fold["test"]
