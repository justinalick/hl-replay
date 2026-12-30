from pathlib import Path

import polars as pl
import pytest

import hyperghost

FIX = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "oxford"


@pytest.fixture(scope="module")
def replay():
    return hyperghost.OxfordReplay(
        FIX / "btc_20251201_00_book_diffs.jsonl.gz",
        FIX / "btc_20251201_00_order_statuses.bin.gz",
        FIX / "btc_20251201_00_trades.jsonl.gz",
        coin="BTC",
    )


def test_report(replay):
    assert replay.report["events"] == 173_367
    assert replay.report["blocks"] == 1_776
    assert replay.report["blocks_with_several_batches"] == 6
    # The whole book is checked after the first block, every 64th and the
    # last; in between, the levels each block touched.
    assert replay.report["whole_book_checks"] == 29
    assert replay.report["modifies"] == 933
    assert replay.report["fills"] == 3_253
    # 175 fills were taken by TWAP slices, which have no order status. 60 of
    # them leave the resting order on the book, so only the trade file dates
    # them.
    assert replay.report["fills_time_confirmed"] == 3_253 - 60
    assert replay.report["fills_size_confirmed"] == 2_504
    assert replay.report["resizes"] == 9


def test_the_whole_book_can_be_checked_after_every_block(replay, monkeypatch):
    monkeypatch.setenv("HYPERGHOST_FULL_BOOK_CHECK", "1")
    whole = hyperghost.OxfordReplay(
        FIX / "btc_20251201_00_book_diffs.jsonl.gz",
        FIX / "btc_20251201_00_order_statuses.bin.gz",
        FIX / "btc_20251201_00_trades.jsonl.gz",
        coin="BTC",
    )
    assert whole.report["whole_book_checks"] == whole.report["blocks"] == 1_776
    counts = dict(whole.report, whole_book_checks=29)
    assert counts == replay.report
    assert whole.events().equals(replay.events())


def test_events(replay):
    ev = replay.events()
    assert ev.height == 173_367
    assert ev["ts_ns"].is_sorted()
    counts = dict(ev.group_by("kind").len().iter_rows())
    assert counts["fill"] == 3_253
    assert counts["resize"] == 9
    assert ev.filter(pl.col("kind") == "add")["size_after"].min() > 0


def test_events_have_a_class(replay):
    ev = replay.events()
    counts = dict(ev.group_by("class").len().iter_rows())
    assert set(counts) == {"lead", "maker", "cancel", "taker"}
    assert sum(counts.values()) == 173_367
    # A modify is sorted by the order it places: 889 cancels run as makers.
    cancels = ev.filter(pl.col("remove_reason") == "cancel")
    assert cancels.filter(pl.col("class") == "maker").height == 889


def test_blocks(replay):
    chunks = list(replay.blocks(depth=2, chunk_blocks=1_000))
    assert [c.height for c in chunks] == [1_000, 776]
    top = pl.concat(chunks)
    assert top["block"].to_list() == list(range(1_776))
    assert top["ts_ns"].is_sorted() and top["ts_ns"].n_unique() == 1_776
    assert top["batches"].sum() == 1_782
    n_events = sum(top[c].sum() for c in ("n_lead", "n_maker", "n_cancel", "n_taker"))
    assert n_events == 173_367
    assert (top["bid_px_0"] < top["ask_px_0"]).all()
    assert (top["bid_px_1"] < top["bid_px_0"]).all()
    assert top.equals(replay.top_of_book(depth=2))


def test_bad_coin():
    with pytest.raises(ValueError):
        hyperghost.OxfordReplay(
            FIX / "btc_20251201_00_book_diffs.jsonl.gz",
            FIX / "btc_20251201_00_order_statuses.bin.gz",
            FIX / "btc_20251201_00_trades.jsonl.gz",
            coin="DOGE",
        )


class OneBid(hyperghost.Strategy):
    """A post-only bid of 0.001 BTC at the touch, before the first block."""

    def __init__(self):
        self.calls = 0
        self.seen = []

    def on_start(self, ctx):
        assert ctx.block is None
        self.id = ctx.submit("bid", ctx.best_bid, 0.001, "alo")

    def on_block(self, ctx):
        self.calls += 1
        self.seen.extend(ctx.fills)


@pytest.mark.parametrize("name", ["maker_fee", "taker_fee"])
@pytest.mark.parametrize("rate", [float("nan"), float("inf"), -float("inf")])
def test_nonfinite_fees_rejected_before_callbacks(replay, name, rate):
    strategy = OneBid()
    with pytest.raises(ValueError, match="finite"):
        replay.simulate(strategy, **{name: rate})
    assert not hasattr(strategy, "id")


def test_simulate_one_order(replay):
    s = OneBid()
    sim = replay.simulate(s, latency=2, maker_fee=0.00015)
    assert s.calls == sim.blocks == 1_776
    assert sim.anomalies == 0
    assert sim.orders.height == 1
    assert sim.fills.height == len(s.seen) > 0
    assert sim.fills["liquidity"].to_list() == ["maker"] * sim.fills.height
    filled = sim.fills["sz"].sum()
    assert sim.orders["filled"][0] == pytest.approx(filled)
    p = sim.pnl
    assert p["position"] == pytest.approx(filled)
    assert p["gross"] - p["net"] == pytest.approx(p["maker_notional"] * 0.00015)


class TwoBidsAndAnIoc(hyperghost.Strategy):
    """Two post-only bids at the touch and an IOC buy at the best ask."""

    def on_start(self, ctx):
        ctx.submit("bid", ctx.best_bid, 0.01, "alo")
        ctx.submit("bid", ctx.best_bid, 0.01, "alo")
        ctx.submit("bid", ctx.best_ask, 0.001, "ioc")
        ctx.submit("bid", ctx.best_ask, 0.001, "ioc")

    def on_block(self, ctx):
        pass


def test_impact_mode_never_fills_one_lot_twice(replay):
    off = replay.simulate(TwoBidsAndAnIoc())
    on = replay.simulate(TwoBidsAndAnIoc(), impact=True)
    assert on.anomalies == off.anomalies == 0
    # Each lot fills one order at most, so impact never adds fills.
    assert on.fills["sz"].sum() <= off.fills["sz"].sum() + 1e-12


class Requote(hyperghost.Strategy):
    """Join the best bid, then move the bid to each new best bid."""

    def __init__(self):
        self.id = None
        self.filled = 0.0

    def on_block(self, ctx):
        for order_id, _, sz, _ in ctx.fills:
            if order_id == self.id:
                self.filled += sz
        if self.id is None or self.filled >= 0.001 - 1e-12:
            self.id, self.filled = ctx.submit("bid", ctx.best_bid, 0.001), 0.0
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 0.001)


def test_simulate_modifies_and_validates(replay):
    sim = replay.simulate(Requote())
    o = sim.orders
    mods = o.filter(pl.col("replaces").is_not_null())
    assert mods.height > 10
    # Every modify that ran and found its order resting canceled it; the
    # others placed nothing. One may still be pending at the end.
    old = o["status"].gather(mods["replaces"]).to_list()
    ran = [(n, b) for n, b in zip(mods["status"].to_list(), old) if n != "pending"]
    assert len(ran) >= mods.height - 1
    for new_status, old_status in ran:
        assert (old_status == "canceled") == (new_status != "not_modified")
    assert set(o["status"]) <= {"filled", "canceled", "resting", "pending", "not_modified"}
    assert sim.anomalies == 0

    class Bad(hyperghost.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", ctx.best_bid + 0.05, 0.001)  # off the 0.1 grid

    with pytest.raises(ValueError, match="not a positive multiple"):
        replay.simulate(Bad())

    class Boom(hyperghost.Strategy):
        def on_block(self, ctx):
            raise KeyError("strategy bug")

    with pytest.raises(KeyError):
        replay.simulate(Boom())


def test_a_worker_can_release_a_saved_context(replay, monkeypatch):
    import sys
    from concurrent.futures import ThreadPoolExecutor

    errors = []
    monkeypatch.setattr(sys, "unraisablehook", lambda e: errors.append(str(e.exc_value)))
    saved = []

    class Save:
        def on_start(self, ctx):
            saved.append(ctx)

    replay.simulate(Save())
    # The final reference may go away on another thread, including when
    # Python collects a reference cycle left by an earlier callback.
    with ThreadPoolExecutor(max_workers=1) as pool:
        pool.submit(saved.clear).result()
    assert errors == []


def test_only_the_callback_thread_can_queue_actions(replay):
    from concurrent.futures import ThreadPoolExecutor

    with ThreadPoolExecutor(max_workers=1) as pool:
        class Submit:
            def on_start(self, ctx):
                with pytest.raises(ValueError, match="callback thread"):
                    pool.submit(ctx.submit, "bid", ctx.best_bid, 0.001).result()
                assert ctx.submit("bid", ctx.best_bid, 0.001) == 0

        replay.simulate(Submit())


def test_a_context_kept_after_its_call_takes_no_action(replay):
    # Every call gets a Context of its own, and the actions taken on it run
    # when the call returns. One kept and used in a later call took the
    # order, handed back an id that a real order also got, and sent nothing.
    class SubmitsOnAnOldOne(hyperghost.Strategy):
        def __init__(self):
            self.first, self.real, self.late = None, [], []

        def on_start(self, ctx):
            self.first = ctx

        def on_block(self, ctx):
            if len(self.real) < 2:
                self.real.append(ctx.submit("bid", ctx.best_bid, 0.001))
                self.late.append(self.first.submit("bid", ctx.best_bid, 0.001))

    s = SubmitsOnAnOldOne()
    with pytest.raises(ValueError, match="call that has returned"):
        replay.simulate(s)
    assert s.real == [0] and s.late == []

    # A cancel or a modify on it was dropped the same way: the order stayed.
    for late in ("cancel", "modify"):
        class ActsOnAnOldOne(hyperghost.Strategy):
            def __init__(self):
                self.kept = self.id = None

            def on_block(self, ctx):
                if self.kept is None:
                    self.kept, self.id = ctx, ctx.submit("bid", ctx.best_bid - 100, 0.001)
                elif ctx.block == 5 and late == "cancel":
                    self.kept.cancel(self.id)
                elif ctx.block == 5:
                    self.kept.modify(self.id, ctx.best_bid - 200, 0.001)

        with pytest.raises(ValueError, match="call that has returned"):
            replay.simulate(ActsOnAnOldOne())

    # Reading one is harmless: it shows what its call saw.
    class Reads(hyperghost.Strategy):
        def __init__(self):
            self.kept, self.blocks = [], []

        def on_block(self, ctx):
            self.kept.append(ctx)
            self.blocks.append(ctx.block)

    r = Reads()
    replay.simulate(r)
    assert [c.block for c in r.kept] == r.blocks


def test_orders_hyperliquid_rejects_never_rest(replay):
    # BTC prices above $10,000 have no room for a decimal under the
    # five-significant-figure rule, and an order must be worth $10.
    class Probe(hyperghost.Strategy):
        def __init__(self):
            self.ids = None

        def on_block(self, ctx):
            if self.ids is None:
                bid = ctx.best_bid
                self.ids = [
                    ctx.submit("bid", bid + 0.1, 0.001, "alo"),  # six figures
                    ctx.submit("bid", bid, 0.0001, "alo"),  # about $9
                    ctx.submit("bid", bid, 0.001, "alo"),  # valid
                ]

    p = Probe()
    sim = replay.simulate(p, latency=1)
    status = dict(zip(sim.orders["order_id"], sim.orders["status"]))
    assert [status[i] for i in p.ids[:2]] == ["rejected", "rejected"]
    assert status[p.ids[2]] != "rejected"
    rejected = set(p.ids[:2])
    assert not any(i in rejected for i in sim.fills["order_id"])
