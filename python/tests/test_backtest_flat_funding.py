"""Funding and marks must see the same flat position as the simulator."""

import json

import pytest

import hyperghost
from hyperghost import backtest


class RoundTrip(hyperghost.Strategy):
    def __init__(self, sell):
        self.sell = sell

    def on_start(self, ctx):
        for _ in range(3):
            ctx.submit("bid", 0.01001, 5_000_000.1, "ioc")
        ctx.submit("ask", 0.01, self.sell, "ioc")


@pytest.mark.parametrize("sell, remaining", [(15_000_000.3, 0.0), (15_000_000.2, 0.1)])
def test_funding_after_decimal_fills(tmp_path, sell, remaining):
    # The best bid disappears after the hour. Only an open position should revalue.
    bid = dict(coin="WLD", oid=1, side="B", limitPx="0.01", sz="20000000")
    ask = dict(coin="WLD", oid=2, side="A", limitPx="0.01001", sz="20000000")
    checkpoints = [tmp_path / name for name in ("000100.json", "000102.json")]
    low = dict(coin="WLD", oid=3, side="B", limitPx="0.005", sz="3000")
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
    replay = hyperghost.NodeReplay(diffs, fills, checkpoints, "WLD", 1)
    sim = replay.simulate(RoundTrip(sell))
    assert sim.fills.height == 4 and sim.pnl["position"] == remaining
    interval = backtest.interval(replay, sim)
    assert interval["unpaid_funding_hours"] == (1 if remaining else 0)
    assert interval["active_buckets"] == (2 if remaining else 1)
    rate = {"coin": "WLD", "time": replay.top_of_book()["ts_ns"][0] // 10**6 + 1000, "fundingRate": "0.001"}
    paid = backtest.funding(replay, sim, [rate])["payments"]
    assert [p["position"] for p in paid] == ([remaining] if remaining else [])
    if not remaining:
        assert backtest.funding(replay, sim, [])["payments"] == []
