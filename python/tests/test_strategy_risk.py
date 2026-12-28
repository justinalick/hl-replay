"""Check strategy risk against independent accounting from callback observations."""

from decimal import Decimal
from itertools import accumulate
from pathlib import Path

import pytest

import hyperghost as h


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


class PrefixLedger(h.Strategy):
    """Track decimal coin balances after fills and marked equity after blocks."""

    rates = {"maker": Decimal("-0.001"), "taker": Decimal("0.00025")}

    def __init__(self):
        self.signs = {}
        self.cash = self.position = self.fees = self.peak_position = Decimal(0)
        self.net = []

    def on_start(self, ctx):
        self.signs[ctx.submit("bid", ctx.best_bid, 0.001, "alo")] = 1

    def on_block(self, ctx):
        assert ctx.block == len(self.net)
        for order, price, size, liquidity in ctx.fills:
            qty = Decimal(str(size))
            amount = Decimal(str(price)) * qty
            self.position += self.signs[order] * qty
            self.peak_position = max(self.peak_position, abs(self.position))
            self.cash -= self.signs[order] * amount
            self.fees += amount * self.rates[liquidity]
        mid = (Decimal(str(ctx.best_bid)) + Decimal(str(ctx.best_ask))) / 2
        self.net.append(self.cash + self.position * mid - self.fees)

        if ctx.block == 30:
            # Both sides fill in the same block. Closing exposure hides the peak.
            self.signs[ctx.submit("bid", 90500, 0.01, "ioc")] = 1
            self.signs[ctx.submit("ask", 89000, 0.01, "ioc")] = -1


def test_risk_matches_callback_ledger_and_preserves_results(btc):
    options = dict(latency=2, maker_fee=-0.001, taker_fee=0.00025)
    baseline = btc.simulate(PrefixLedger(), **options)
    assert not hasattr(baseline, "risk")
    ledger = PrefixLedger()
    result = btc.simulate(ledger, risk=True, **options)
    assert result.fills.equals(baseline.fills)
    assert result.orders.equals(baseline.orders)
    assert result.pnl == baseline.pnl
    assert set(result.fills["liquidity"]) == {"maker", "taker"}
    assert result.pnl["fees"] == pytest.approx(float(ledger.fees))
    assert result.pnl["net"] == pytest.approx(float(ledger.net[-1]))
    assert ledger.peak_position == Decimal("0.011")
    assert ledger.position == Decimal("0.001")

    # Include the zero seed. Python max/index choose the first occurrence on ties.
    equity = [Decimal(0), *ledger.net]
    drawdowns = [high - value for high, value in zip(accumulate(equity, max), equity)]
    trough = drawdowns.index(max(drawdowns))
    peak = equity.index(max(equity[:trough + 1]))
    assert 0 < peak < trough
    risk = result.risk
    assert risk["mark"] == "mid"
    assert risk["blocks"] == risk["marked_blocks"] == len(ledger.net) == result.blocks
    assert risk["unmarked_blocks"] == 0
    assert risk["peak_abs_position"] == float(ledger.peak_position)
    assert risk["max_drawdown"] == pytest.approx(float(drawdowns[trough]))
    assert risk["observed_drawdown"] == risk["max_drawdown"]
    assert (risk["peak_block"], risk["trough_block"]) == (peak - 1, trough - 1)
    assert risk["final_net"] == result.pnl["net"]


def test_flat_strategy_has_no_drawdown_interval(btc):
    assert not hasattr(btc.simulate(h.Strategy(), risk=False), "risk")
    result = btc.simulate(h.Strategy(), risk=True)
    risk = result.risk
    assert risk["blocks"] == risk["marked_blocks"] == result.blocks > 0
    assert risk["unmarked_blocks"] == 0
    assert risk["peak_abs_position"] == risk["final_net"] == 0
    assert risk["max_drawdown"] == risk["observed_drawdown"] == 0
    assert risk["peak_block"] is risk["trough_block"] is None


def test_priority_cost_is_charged_at_placement_without_a_fill():
    paths = h.node_fixture_paths("xyz:GOLD")
    rates = h.read_replica(next(Path(paths["diffs"]).parent.glob("*replica*")), 110003)

    class Passive(h.Strategy):
        def on_start(self, ctx):
            self.price = ctx.best_bid - 100
            ctx.submit("bid", self.price, 0.01, "alo")

    strategy = Passive()
    result = h.NodeReplay(**paths).simulate(strategy, risk=True, alo_rates=rates, alo_rate_bps=1)
    assert result.fills.is_empty()
    cost = strategy.price * 0.01 / 10000
    assert result.alo_priority_fees == pytest.approx(cost)
    risk = result.risk
    assert risk["max_drawdown"] == pytest.approx(cost)
    assert risk["peak_block"] is None
    assert risk["trough_block"] == 0
    assert risk["final_net"] == result.pnl["net"] == pytest.approx(-cost)


@pytest.mark.parametrize("flag", [None, 0, 1, "false", []])
def test_risk_flag_is_strictly_boolean(btc, flag):
    with pytest.raises(TypeError, match="risk must be a bool"):
        btc.simulate(h.Strategy(), risk=flag)


@pytest.mark.parametrize("rate", [1e308, -1e308])
@pytest.mark.parametrize("options", [{}, {"risk": True}])
def test_finite_fee_overflow_is_an_error(btc, rate, options):
    with pytest.raises(ValueError):
        btc.simulate(PrefixLedger(), latency=2, maker_fee=rate, **options)


def test_open_inventory_with_a_missing_mark_and_tied_timestamps(tmp_path):
    import json

    def order(oid, side, px):
        return dict(coin="SOL", oid=oid, side=side, limitPx=px,
                    sz="1.0", tif="Alo", isTrigger=False)

    bid = order(1, "B", "10.0")
    ask = order(2, "A", "12.0")
    deeper = order(3, "B", "9.0")
    restored = order(4, "A", "14.0")
    checkpoints = []
    for height, levels in [(100, [[bid], [ask]]), (103, [[bid, deeper], [restored]])]:
        path = tmp_path / f"{height:06}.json"
        path.write_text(json.dumps([["SOL", levels]]))
        checkpoints.append(path)

    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as changes, fills.open("w") as trades:
        for height, item in enumerate([deeper, ask, restored], start=101):
            event = dict(user="u", coin="SOL", side=item["side"], px=item["limitPx"],
                         oid=item["oid"], raw_book_diff="remove" if height == 102
                         else {"new": {"sz": "1.0"}})
            row = dict(local_time="x", block_time="2026-12-16T00:00:00.123",
                       block_number=height)
            print(json.dumps(dict(row, events=[event])), file=changes)
            print(json.dumps(dict(row, events=[])), file=trades)

    class Buy(h.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", 12.0, 1.0, "ioc")

    replay = h.NodeReplay(diffs, fills, checkpoints, "SOL", 2)
    flat = replay.simulate(h.Strategy(), risk=True).risk
    assert flat["marked_blocks"] == 3
    assert flat["max_drawdown"] == 0
    # Midpoints 11, unavailable, 12. Net -1, unavailable, 0.
    result = replay.simulate(Buy(), risk=True)
    risk = result.risk
    assert risk["marked_blocks"] == 2
    assert risk["unmarked_blocks"] == 1
    assert risk["max_drawdown"] is risk["peak_block"] is risk["trough_block"] is None
    assert risk["observed_drawdown"] == 1
    assert risk["final_net"] == result.pnl["net"] == 0

    class Sell(h.Strategy):
        def on_start(self, ctx):
            ctx.submit("ask", 10.0, 1.0, "ioc")

    # The historical midpoint still values a short in impact mode.
    short = replay.simulate(Sell(), risk=True, impact=True)
    assert short.pnl["position"] == -1
    assert short.risk["peak_abs_position"] == 1
    assert short.risk["max_drawdown"] is None
    assert short.risk["observed_drawdown"] == 2
    assert short.risk["final_net"] == short.pnl["net"] == -2


@pytest.mark.parametrize("rate", [float("nan"), float("inf"), -float("inf"), 1e308, 1e20])
def test_unrepresentable_placement_rate(btc, rate):
    with pytest.raises(ValueError, match="alo_rate_bps"):
        btc.simulate(h.Strategy(), alo_rate_bps=rate, risk=True)
