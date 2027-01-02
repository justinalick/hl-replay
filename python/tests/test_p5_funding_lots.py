"""Funding and marks must see the same flat position as the simulator."""

import json

import pytest

import hyperghost
from hyperghost import backtest


class RoundTrip(hyperghost.Strategy):
    def __init__(self, sell):
        self.sell = sell

    def on_start(self, ctx):
        ctx.submit("bid", 1.01, 89999999999990.1, "ioc")
        ctx.submit("ask", 1.0, 40000000000000.0, "ioc")
        ctx.submit("ask", 1.0, self.sell, "ioc")


@pytest.mark.parametrize("sell, remaining", [(49999999999990.09, 0), (49999999999990.08, 0.01)])
@pytest.mark.parametrize("segmented", [False, True])
def test_large_decimal_round_trip(tmp_path, sell, remaining, segmented):
    # The bid fills 8,999,999,999,999,009 lots. Its displayed size
    # rounds up by one lot, while the two smaller sales do not.
    bid = dict(coin="WLD", oid=1, side="B", limitPx="1", sz="99999999999999")
    ask = dict(coin="WLD", oid=2, side="A", limitPx="1.01", sz="99999999999999")
    checkpoints = [tmp_path / name for name in ("000100.json", "000102.json")]
    low = dict(coin="WLD", oid=3, side="B", limitPx="0.5", sz="3000")
    for path, best in zip(checkpoints, [bid, low]):
        path.write_text(json.dumps([["WLD", [[best], [ask]]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for block, time, order, change in [(101, "00:59:59", low, {"new": {"sz": low["sz"]}}),
                                            (102, "01:00:01", bid, "remove")]:
            row = dict(block_time=f"2026-12-16T{time}", block_number=block)
            event = dict(coin="WLD", oid=order["oid"], side="B", px=order["limitPx"], raw_book_diff=change)
            print(json.dumps(dict(row, events=[event])), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    replay = hyperghost.NodeReplay(diffs, fills, checkpoints, "WLD", 2)
    strategy = RoundTrip(sell)
    sim = hyperghost.simulate_segments([replay], strategy) if segmented else replay.simulate(strategy)
    assert sim.pnl["position"] == remaining
    rate = {"time": replay.top_of_book()["ts_ns"][0] // 10**6 + 1000, "fundingRate": 0.001}
    paid = backtest.funding(replay, sim, [rate] if remaining else [])
    assert [row["position"] for row in paid["payments"]] == ([remaining] if remaining else [])
    assert backtest.interval(replay, sim)["unpaid_funding_hours"] == int(bool(remaining))
