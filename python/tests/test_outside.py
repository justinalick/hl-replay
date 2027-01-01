"""Outside prices and hedges (docs/outside-prices.md)."""

import bisect

import polars as pl
import pytest

import hyperghost
from hyperghost import outside

MS = 1_000_000


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


@pytest.fixture(scope="module")
def clock(sol):
    return outside._clock(sol, "node")


def _feed(times, bid=100.0, ask=101.0, sz=5.0, **kw):
    n = len(times)
    each = lambda v: v if isinstance(v, list) else [v] * n
    return outside.Feed(pl.DataFrame({"exch_ns": times, "bid": each(bid), "ask": each(ask),
                                      "bid_sz": each(sz), "ask_sz": each(sz)}), delay_ms=kw.pop("delay_ms", 0))


class Call(hyperghost.Strategy):
    def __init__(self, f):
        self.f = f

    def on_block(self, ctx):
        self.f(ctx)


class Quote(hyperghost.Strategy):
    """One bid and one ask at the touch; hedges every fill on "x" if told to."""

    def __init__(self, hedge=False):
        self.hedge, self.side = hedge, {}

    def on_block(self, ctx):
        for oid, _px, sz, _liq in ctx.fills:
            if self.hedge:
                ctx.hedge("x", "sell" if self.side[oid] == "bid" else "buy", sz)
        if not ctx.open and ctx.best_bid and ctx.best_ask:
            self.side[ctx.submit("bid", ctx.best_bid, 1)] = "bid"
            self.side[ctx.submit("ask", ctx.best_ask, 1)] = "ask"


# --- time -------------------------------------------------------------------


def test_the_node_clock_is_the_recorded_write_time(sol, clock):
    import gzip
    import json

    stamps, seen = clock
    written = {}
    for path in sol._diffs:
        with gzip.open(path, "rt") as f:
            for line in f:
                d = json.loads(line)
                written[d["block_number"]] = pl.Series([d["local_time"]]).str.to_datetime(
                    "%Y-%m-%dT%H:%M:%S%.f", time_unit="ns").dt.epoch("ns")[0]
    heights = sol.events()["height"].unique(maintain_order=True).to_list()
    assert len(heights) == len(stamps) == len(seen)
    top = 0
    want = [top := max(top, written[h]) for h in heights]
    assert seen == want
    lag = sorted(s - t for s, t in zip(seen, stamps))
    assert 240 * MS < lag[len(lag) // 2] < 250 * MS


@pytest.mark.parametrize("latency", [1, 4, 15])
def test_no_price_from_after_the_block_was_seen_or_the_order_was_sent(sol, clock, latency):
    """The feed says at each ms when it was received. Every order must rest
    on a message received before the order landed, and by the time its block
    was seen; and that message must be the newest such one."""
    stamps, seen = clock
    recv = list(range(stamps[0] - 5_000 * MS, seen[-1] + 5_000 * MS, 7 * MS))
    feed = outside.Feed(pl.DataFrame({"recv_ns": recv, "stamp": recv}))
    got, sent = [], {}

    def on_block(ctx):
        t = ctx.feeds["x"].stamp
        got.append(t)
        assert ctx.seen_ns == seen[ctx.block]
        for oid in list(ctx.open):
            ctx.cancel(oid)
        sent[ctx.submit("bid", ctx.best_bid, 1)] = t

    sim = outside.simulate(sol, Call(on_block), {"x": feed}, latency=latency, order_ms=3)
    assert len(got) == len(stamps)
    for i, t in enumerate(got):
        lands = stamps[min(i + latency, len(stamps) - 1)] - 3 * MS
        assert t == recv[bisect.bisect_right(recv, min(seen[i], lands)) - 1]
    for oid, live in sim.orders.select("order_id", "live_block").iter_rows():
        if live < len(stamps):
            assert sent[oid] <= stamps[live] - 3 * MS
    capped = sim.assumptions["outside"]["blocks_capped"]
    assert capped == sum(stamps[min(i + latency, len(stamps) - 1)] - 3 * MS < s for i, s in enumerate(seen))
    assert capped > (0.9 if latency == 1 else 0) * len(stamps)


@pytest.mark.parametrize("latency", [1, 4])
def test_no_hedge_answer_from_after_the_order_was_sent(sol, clock, latency):
    """A hedge's fill price is an outside price too: a strategy must not see
    one that came back after its order had to be on its way."""
    stamps, seen = clock
    feed = _feed(list(range(stamps[0] - 5_000 * MS, seen[-1] + 5_000 * MS, 7 * MS)))
    known, told, late = {}, [], []

    def on_block(ctx):
        told.extend((h["id"], ctx.prices_ns) for h in ctx.hedge_fills)
        late.extend(h["id"] for h in ctx.hedge_fills if h["known_ns"] > ctx.prices_ns)
        out = [i for i, k in known.items() if k > ctx.prices_ns]
        assert sorted(ctx.hedge_pending) == out
        assert ctx.hedge_position["x"] == len(known) - len(out)
        known[ctx.hedge("x", "buy", 1)] = ctx.seen_ns + 2 * 20 * MS

    outside.simulate(sol, Call(on_block), {"x": feed}, hedges={"x": outside.Hedge(20, 0)}, latency=latency)
    assert len(told) > 0.9 * len(stamps)
    assert late == []


@pytest.mark.parametrize("as_dict", [False, True])
def test_random_delays_are_cut_at_the_shortest_that_can_be_drawn(sol, clock, as_dict):
    """No order may land before the price it was sent on had arrived,
    whatever delay it draws."""
    stamps, seen = clock
    span = stamps[-1] - stamps[0]
    delays = hyperghost.Delays([(i * span // 40, "alo", 3 + i % 9) for i in range(40)], run_ms=5_000,
                               cancel=4, taker=12)
    got, sent = [], {}

    def on_block(ctx):
        got.append(ctx.prices_ns)
        for oid in list(ctx.open):
            ctx.cancel(oid)
        sent[ctx.submit("bid", ctx.best_bid, 1)] = ctx.prices_ns

    sim = outside.simulate(sol, Call(on_block), {"x": outside.Feed(pl.DataFrame({"recv_ns": stamps}))},
                           latency=delays.to_dict() if as_dict else delays, seed=7)
    assert got == [min(s, stamps[min(i + 3, len(stamps) - 1)]) for i, s in enumerate(seen)]
    landed = sim.orders.drop_nulls("live_block").select("order_id", "live_block").rows()
    assert len(landed) > 0.9 * len(stamps)
    assert all(sent[oid] <= stamps[live] for oid, live in landed if live < len(stamps))
    assert {"delays_drawn", "outside_prices"} <= {c["code"] for c in sim.caveats}


@pytest.mark.parametrize("flow", ["shared", "per_order"])
def test_the_flow_option_reaches_the_simulator(sol, flow):
    feed = outside.Feed(pl.DataFrame({"recv_ns": [10**18]}))
    plain = sol.simulate(Quote(), latency=4, flow=flow)
    sim = outside.simulate(sol, Quote(), {"x": feed}, latency=4, flow=flow)
    assert sim.assumptions["options"]["flow"] == flow
    assert sim.fills.equals(plain.fills) and sim.pnl == plain.pnl


def test_a_paid_taker_rate_assumes_the_soonest_landing(sol, clock):
    stamps, seen = clock
    got = []
    feed = outside.Feed(pl.DataFrame({"recv_ns": stamps}))
    outside.simulate(sol, Call(lambda c: got.append(c.prices_ns)), {"x": feed},
                     latency=15, taker_rate_bps=8)
    assert got[:-1] == [min(s, t) for s, t in zip(seen, stamps[1:])]


def test_a_fixed_block_delay_and_data_without_a_clock(sol):
    r = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    stamps, _ = outside._clock(r, 0)
    feed = outside.Feed(pl.DataFrame({"recv_ns": stamps}))
    with pytest.raises(ValueError, match="block_seen=245"):
        outside.simulate(r, Quote(), {"x": feed})
    seen = []
    outside.simulate(r, Call(lambda c: seen.append(c.seen_ns)), {"x": feed}, block_seen=245)
    assert seen == [t + 245 * MS for t in stamps]
    # Written minutes late by a node that was catching up: no clock.
    gold = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    with pytest.raises(ValueError, match="catching up"):
        outside.Feed.from_replay(gold)
    assert outside.Feed.from_replay(gold, block_seen=100).delay_p50_ms == 100


class Ladder(hyperghost.Strategy):
    """Three quotes a side, requoted every 40 blocks; hedges every fill."""

    def __init__(self, hedge=True):
        self.hedge, self.side, self.heard = hedge, {}, []

    def on_block(self, ctx):
        if self.hedge:
            self.heard += [(ctx.block, h["id"], h["px"]) for h in ctx.hedge_fills]
            for oid, _px, sz, _liq in ctx.fills:
                ctx.hedge("x", "sell" if self.side[oid] == "bid" else "buy", sz)
        if ctx.block % 40 == 0:
            for oid in list(ctx.open):
                ctx.cancel(oid)
            for i in range(3):
                self.side[ctx.submit("bid", round(ctx.best_bid - i * 0.001, 3), 50)] = "bid"
                self.side[ctx.submit("ask", round(ctx.best_ask + i * 0.001, 3), 50)] = "ask"


@pytest.mark.parametrize("options", [{}, {"flow": "per_order"}, {"impact": True}])
def test_ladders_random_delays_hedges_and_windows_together(sol, clock, tmp_path, options):
    """A hedged ladder with drawn delays gives the same run whole and in two
    windows, and its Hyperliquid leg is that of the plain simulator."""
    fx = hyperghost.node_fixture_paths()
    mid = tmp_path / "sol_1260155000_l4_checkpoint.json.gz"
    sol.save_l4(str(mid), "SOL", block=1_260_155_000)
    c0, c1 = fx["checkpoints"]
    parts = [hyperghost.NodeReplay(fx["diffs"], fx["fills"], [c0, str(mid)], "SOL", 2, to_block=1_260_155_000),
             hyperghost.NodeReplay(fx["diffs"], fx["fills"], [str(mid), c1], "SOL", 2)]
    delays = hyperghost.Delays([(i * 400 * MS, a, 3 + (i * k) % 7) for i in range(500)
                                for a, k in (("cancel", 3), ("alo", 5), ("taker", 2))], run_ms=10_000)
    feed = {"x": _feed(list(range(clock[0][0] - 1_000 * MS, clock[1][-1] + 1_000 * MS, 50 * MS)), sz=1e6)}
    opts = dict(latency=delays, seed=5, maker_fee=0.00015, **options)
    runs = []
    for data in (sol, parts):
        s = Ladder()
        runs.append((s, outside.simulate(data, s, feed, hedges={"x": outside.Hedge(5, 0.0004)}, **opts)))
    (a, whole), (b, cut) = runs
    assert whole.hedges.height == whole.fills.height > 50
    assert whole.fills.equals(cut.fills) and whole.orders.equals(cut.orders)
    assert whole.hedges.equals(cut.hedges) and whole.total == cut.total and a.heard == b.heard

    plain = sol.simulate(Ladder(hedge=False), **opts)
    assert plain.fills.equals(whole.fills) and plain.pnl == whole.pnl


# --- the simulation is unchanged ----------------------------------------------


def test_a_strategy_that_ignores_the_feeds_gets_the_plain_result(sol, clock):
    opts = dict(latency=4, maker_fee=0.00015, taker_fee=0.00045)
    plain = sol.simulate(Quote(), **opts)
    sim = outside.simulate(sol, Quote(), {"x": _feed(clock[0])}, **opts)
    assert plain.fills.height > 0
    assert sim.fills.equals(plain.fills) and sim.orders.equals(plain.orders)
    assert sim.pnl == plain.pnl
    assert sim.total == {k: plain.pnl[k] for k in ("position", "gross", "fees", "net")}
    assert sim.assumptions["strategy"] == "Quote"
    a = dict(sim.assumptions)
    assert a.pop("outside")
    assert a == plain.assumptions


def test_windows_carry_hedges_and_never_show_a_later_price(sol, clock, tmp_path):
    """One window cut in two gives the same run, except that the last blocks
    of a window may show older prices."""
    fx = hyperghost.node_fixture_paths()
    mid = tmp_path / "sol_1260155000_l4_checkpoint.json.gz"
    sol.save_l4(str(mid), "SOL", block=1_260_155_000)
    c0, c1 = fx["checkpoints"]

    def two_windows():
        yield hyperghost.NodeReplay(fx["diffs"], fx["fills"], [c0, str(mid)], "SOL", 2, to_block=1_260_155_000)
        yield hyperghost.NodeReplay(fx["diffs"], fx["fills"], [str(mid), c1], "SOL", 2)

    feed = {"x": _feed(clock[0])}
    opts = dict(hedges={"x": outside.Hedge(5, 0.0004)}, latency=4)
    cuts = {}

    class Rec(Quote):
        def on_block(self, ctx):
            cuts.setdefault(id(self), []).append(ctx.prices_ns)
            super().on_block(ctx)

    a, b = Rec(True), Rec(True)
    whole = outside.simulate(sol, a, feed, **opts)
    parts = outside.simulate(two_windows(), b, feed, **opts)
    assert whole.hedges.height > 0
    assert parts.fills.equals(whole.fills) and parts.hedges.equals(whole.hedges)
    assert parts.total == whole.total
    x, y = cuts[id(a)], cuts[id(b)]
    assert len(x) == len(y) and all(q <= p for p, q in zip(x, y))
    assert sum(p != q for p, q in zip(x, y)) <= 4


# --- hedges -------------------------------------------------------------------


def _at(block, act, out):
    """Act at one block, and collect each answer with the block it came in."""
    def f(ctx):
        out.extend((ctx.block, h) for h in ctx.hedge_fills)
        if ctx.block == block:
            act(ctx)
    return Call(f)


def test_a_hedge_fills_at_the_quote_in_force_when_it_arrives(sol, clock):
    stamps, seen = clock
    t = seen[100]  # sent then, there 20 ms later
    feed = _feed([t, t + 20 * MS, t + 20 * MS + 1], bid=[100.0, 102.0, 104.0], ask=[101.0, 103.0, 105.0])
    out = []
    state = []

    def act(ctx):
        a, b = ctx.hedge("x", "buy", 2), ctx.hedge("x", "sell", 1)
        state.append((a, b, dict(ctx.hedge_pending), dict(ctx.hedge_position)))

    sim = outside.simulate(sol, _at(100, act, out), {"x": feed},
                           hedges={"x": outside.Hedge(20, 0.001, max_quote_age_ms=10**7)}, latency=4)
    assert state == [(0, 1, {0: ("x", "buy", 2.0), 1: ("x", "sell", 1.0)}, {"x": 0.0})]
    assert sim.hedges["px"].to_list() == [103.0, 102.0]
    assert sim.hedges["status"].to_list() == ["filled", "filled"]
    assert sim.hedges["sent_ns"].to_list() == [t, t]
    assert sim.hedges["arrive_ns"].to_list() == [t + 20 * MS] * 2
    # Known one more trip later, at the first block whose order can still
    # rest on it.
    first = next(i for i, w in enumerate(seen) if min(w, stamps[i + 4]) >= t + 40 * MS)
    assert [(b, h["id"]) for b, h in out] == [(first, 0), (first, 1)]
    p = sim.hedge_pnl["x"]
    assert p["position"] == 1.0 and p["mark"] == 104.5
    assert p["cash"] == pytest.approx(-2 * 103 + 102)
    assert p["fees"] == pytest.approx(0.001 * (206 + 102))
    assert p["net"] == pytest.approx(-104 + 104.5 - 0.308)
    assert sim.total["net"] == pytest.approx(sim.pnl["net"] + p["net"])


def test_hedges_share_the_size_shown(sol, clock):
    t = clock[1][100]
    feed = _feed([t, t + 500 * MS], sz=3.0)

    def f(ctx):
        if ctx.block == 100:
            for sz in (2, 2, 2):
                ctx.hedge("x", "buy", sz)
            ctx.hedge("x", "sell", 1)
        elif ctx.seen_ns > t + 600 * MS and not f.done:
            f.done = True
            ctx.hedge("x", "buy", 1)
    f.done = False
    sim = outside.simulate(sol, Call(f), {"x": feed}, hedges={"x": outside.Hedge(0, 0)}, latency=4)
    assert sim.hedges["filled"].to_list() == [2.0, 1.0, 0.0, 1.0, 1.0]
    assert sim.hedges["status"].to_list() == ["filled", "partial", "missed", "filled", "filled"]
    assert sim.hedge_pnl["x"]["unfilled"] == 2


def test_a_hole_in_the_recording_or_an_empty_side_is_not_a_price(sol, clock):
    t = clock[1][100]
    hedge = lambda ctx: (ctx.hedge("x", "buy", 1), ctx.hedge("x", "sell", 1))
    old = _feed([t - 5_001 * MS])
    sim = outside.simulate(sol, _at(100, hedge, []), {"x": old}, hedges={"x": outside.Hedge(0, 0)}, latency=4)
    assert sim.hedges["status"].to_list() == ["no_quote"] * 2
    assert sim.hedge_pnl["x"]["position"] == 0 and sim.total["net"] == 0
    one = _feed([t], ask=[None], sz=[1.0])
    sim = outside.simulate(sol, _at(100, hedge, []), {"x": one}, hedges={"x": outside.Hedge(0, 0)}, latency=4)
    assert sim.hedges["status"].to_list() == ["no_quote", "filled"]
    # Open at the end with no mark left: no made-up net.
    assert sim.hedge_pnl["x"]["net"] is None and sim.total["net"] is None


def test_a_hedge_on_another_hyperliquid_market_takes_the_worse_quote(sol, clock):
    stamps, seen = clock
    feed = outside.Feed.from_replay(sol)
    top = sol.top_of_book()
    ids = []

    def f(ctx):
        if ctx.block % 500 == 100:
            ids.append(ctx.hedge("x", "buy", 0.01))
    sim = outside.simulate(sol, Call(f), {"x": feed}, hedges={"x": outside.Hedge(30, 0)}, latency=4)
    assert len(ids) > 10
    for sent, px in sim.hedges.filter(pl.col("px").is_not_null()).select("sent_ns", "px").iter_rows():
        after = bisect.bisect_left(stamps, sent + 30 * MS)
        before = after if stamps[after] == sent + 30 * MS else after - 1
        assert px == max(top["ask_px_0"][before], top["ask_px_0"][after])


@pytest.mark.parametrize("delay_ms", [0, 30])
def test_a_hyperliquid_hedge_answer_waits_for_the_node_to_write_its_block(sol, clock, delay_ms):
    """The answer carries the book after the block the hedge landed in, and
    a block's stamp is not when you have the block."""
    stamps, seen = clock
    feed = outside.Feed.from_replay(sol)
    assert feed._recv.to_list() == seen and feed.moved_rows == 0
    told, early = [], []

    def f(ctx):
        for h in ctx.hedge_fills:
            if h["px"] is not None:
                land = bisect.bisect_right(stamps, h["arrive_ns"])
                told.append(h["id"])
                if seen[land] > ctx.seen_ns or h["known_ns"] < seen[land]:
                    early.append(h["id"])
        if ctx.block % 50 == 10:
            ctx.hedge("x", "buy", 0.01)

    outside.simulate(sol, Call(f), {"x": feed}, hedges={"x": outside.Hedge(delay_ms, 0)}, latency=4)
    assert len(told) > 100
    assert early == []


def test_a_context_from_an_earlier_call_cannot_hedge(sol, clock):
    """It would send the order at that call's time, at a price long gone."""
    kept = []

    def f(ctx):
        if ctx.block == 100:
            kept.append(ctx)
        if ctx.block == 200:
            ctx.hedge("x", "sell", 1)
            kept[0].hedge("x", "buy", 1)

    with pytest.raises(ValueError, match="earlier call"):
        outside.simulate(sol, Call(f), {"x": _feed(clock[0])}, hedges={"x": outside.Hedge(0, 0)}, latency=4)


# --- refusals -------------------------------------------------------------------

T = 1_797_448_000_000_000_000


@pytest.mark.parametrize("cols, kw, match", [
    ({"bid": [1.0]}, {}, "needs recv_ns"),
    ({"exch_ns": [T]}, {}, "needs recv_ns"),
    ({"recv_ns": [T]}, {"delay_ms": 1}, "leave delay_ms out"),
    ({"exch_ns": [T]}, {"delay_ms": -1}, "0 or more"),
    ({"recv_ns": [T // 1_000]}, {}, "not in ns"),
    ({"recv_ns": [T, None]}, {}, "no nulls"),
    ({"recv_ns": [float(T)]}, {}, "integers"),
    ({"recv_ns": pl.Series([], dtype=pl.Int64)}, {}, "empty"),
    ({"recv_ns": [T], "bid": [2.0], "ask": [1.0]}, {}, "above the ask"),
    ({"recv_ns": [T], "bid": [0.0], "ask": [1.0]}, {}, "positive"),
    ({"recv_ns": [T], "exch_ns": [T + 5 * MS]}, {}, "clocks disagree"),
])
def test_bad_feeds_are_refused(cols, kw, match):
    with pytest.raises(ValueError, match=match):
        outside.Feed(pl.DataFrame(cols), **kw)


def test_replay_feed_preserves_block_receipt_order_over_window_boundaries(monkeypatch):
    from types import SimpleNamespace

    def window(seed, stamp, written, bid):
        def top_of_book():
            return pl.DataFrame({
                "bid_px_0": [bid], "ask_px_0": [bid + 1],
                "bid_sz_0": [1], "ask_sz_0": [1],
            })

        return SimpleNamespace(
            _coin="SOL", _session=SimpleNamespace(node_bounds=(seed, seed + 1)),
            top_of_book=top_of_book, clocks=([stamp], [written]),
        )

    monkeypatch.setattr(outside, "_clock", lambda r, _: r.clocks)
    # A block at the end of the first file arrives later than the recorded
    # write time on its successor. Neither is usable until the first arrives.
    first = window(1, T, T + 50, 100)
    second = window(2, T + 10, T + 20, 101)
    feed = outside.Feed.from_replay([first, second])
    assert feed._recv.to_list() == [T + 50, T + 50]
    assert feed._by_recv["bid"].to_list() == [100, 101]
    assert feed._venue["recv_ns"].to_list() == [T + 50, T + 50]
    with pytest.raises(ValueError, match="consecutive"):
        outside.Feed.from_replay([first, window(3, T + 70, T + 90, 103)])
    with pytest.raises(ValueError, match="block time"):
        outside.Feed.from_replay([first, window(2, T - 1, T + 90, 103)])


def test_replay_feed_rejects_repeated_or_skipped_node_windows(sol):
    with pytest.raises(ValueError, match="consecutive"):
        outside.Feed.from_replay([sol, sol], block_seen=10)


def test_replay_feed_accepts_a_quiet_node_window_but_still_checks_its_bounds(sol, tmp_path):
    fx = hyperghost.node_fixture_paths()
    # SOL has changes at 1_260_150_005 and 1_260_150_007, but none between.
    heights = range(1_260_150_004, 1_260_150_008)
    paths = [str(tmp_path / f"sol_{h}_l4_checkpoint.json.gz") for h in heights]
    for h, path in zip(heights, paths):
        sol.save_l4(path, "SOL", block=h)

    def window(i, j):
        return hyperghost.NodeReplay(fx["diffs"], fx["fills"], [paths[i], paths[j]],
                                      "SOL", 2, to_block=heights[j])

    left, quiet, right = (window(i, i + 1) for i in range(3))
    feed = outside.Feed.from_replay([left, quiet, right], block_seen=10)
    whole = outside.Feed.from_replay(window(0, 3), block_seen=10)
    assert feed._by_recv.equals(whole._by_recv)
    assert outside.Feed.from_replay([quiet, right], block_seen=10)._by_recv.height == 1
    with pytest.raises(ValueError, match="consecutive"):
        outside.Feed.from_replay([quiet, quiet, right], block_seen=10)
    with pytest.raises(ValueError, match="no windows with replayed blocks"):
        outside.Feed.from_replay([quiet], block_seen=10)


def test_bad_runs_are_refused(sol, clock):
    good = _feed(clock[0])
    h = outside.Hedge(1, 0)
    with pytest.raises(ValueError, match="has no feed"):
        outside.simulate(sol, Quote(), {"x": good}, hedges={"y": h})
    with pytest.raises(ValueError, match="needs exch_ns, bid and ask"):
        outside.simulate(sol, Quote(), {"x": outside.Feed(pl.DataFrame({"recv_ns": [T]}))}, hedges={"x": h})
    with pytest.raises(ValueError, match="cover the same time"):
        outside.simulate(sol, Quote(), {"x": _feed([clock[1][-1] + 1])}, latency=4)
    with pytest.raises(ValueError, match="no hedge venue"):
        outside.simulate(sol, _at(5, lambda c: c.hedge("x", "buy", 1), []), {"x": good})
    for side, sz in (("bid", 1), ("buy", 0), ("buy", float("nan"))):
        with pytest.raises(ValueError):
            outside.simulate(sol, _at(5, lambda c: c.hedge("x", side, sz), []), {"x": good}, hedges={"x": h})
    with pytest.raises(ValueError):
        outside.Hedge(-1, 0)

    class Early(hyperghost.Strategy):
        def on_start(self, ctx):
            assert ctx.feeds == {"x": None}
            ctx.hedge("x", "buy", 1)

    with pytest.raises(ValueError, match="before the first block"):
        outside.simulate(sol, Early(), {"x": good}, hedges={"x": h})


def test_results_say_what_they_rest_on(sol, clock):
    import json

    sim = outside.simulate(sol, Quote(), {"x": _feed(clock[0])}, hedges={"x": outside.Hedge(5, 0.0004)}, latency=1)
    json.dumps(sim.assumptions, allow_nan=False)
    assert [c["code"] for c in sim.caveats][-2:] == ["outside_prices", "hedge_at_the_touch"]
    assert "latency is too short" in sim.caveats[-2]["text"]
    assert sim.hedges.schema["px"] == pl.Float64


def test_an_early_quote_is_moved_to_the_venue_time_and_counted():
    frame = pl.DataFrame({"exch_ns": [T, T + 10 * MS, T + 20 * MS], "recv_ns": [T + MS, T + 9 * MS, T + 21 * MS],
                          "bid": [100, 110, 110], "ask": [101, 111, 111]})
    feed = outside.Feed(frame)
    assert feed._recv.to_list() == [T + MS, T + 10 * MS, T + 21 * MS]
    assert (feed.moved_rows, feed.moved_max_ms, feed.delay_p50_ms) == (1, 1.0, 1.0)
    on_time = outside.Feed(frame.with_columns(recv_ns=pl.col("exch_ns")))
    assert (on_time.moved_rows, on_time.moved_max_ms) == (0, 0.0)


def test_results_say_how_many_quotes_were_moved(sol, clock):
    stamps = clock[0]
    seen = [t + 5 * MS for t in stamps]
    seen[1] = stamps[1] - 2 * MS
    n = len(stamps)
    feed = outside.Feed(pl.DataFrame({"exch_ns": stamps, "recv_ns": seen, "bid": [100.0] * n, "ask": [101.0] * n}))
    sim = outside.simulate(sol, Quote(), {"x": feed}, latency=4)
    row = sim.assumptions["outside"]["feeds"]["x"]
    assert (row["moved_rows"], row["moved_max_ms"]) == (1, 2.0)
    text = next(c["text"] for c in sim.caveats if c["code"] == "outside_prices")
    assert f"1 of {n} messages" in text and "up to 2 ms" in text


def _behind(monkeypatch, shift):
    """The node clock of the recording, each block's write time moved by
    ``shift(i)`` ns."""
    real = outside._block_clock

    def fake(session, diffs):
        stamps, written = real(session, diffs)
        return stamps, written if written is None else [w + shift(i) for i, w in enumerate(written)]
    monkeypatch.setattr(outside, "_block_clock", fake)


def test_a_node_clock_behind_the_chain_is_refused(sol, clock, monkeypatch):
    """A block written before its own stamp was not seen then: as a feed
    this recording is refused, and so it is as the replay's clock."""
    _behind(monkeypatch, lambda i: -400 * MS)
    with pytest.raises(ValueError, match="clocks disagree"):
        outside.Feed.from_replay(sol)
    with pytest.raises(ValueError, match="clocks disagree"):
        outside.simulate(sol, Quote(), {"x": _feed(clock[0])}, latency=4)
    outside.simulate(sol, Quote(), {"x": _feed(clock[0])}, latency=4, block_seen=245)


def test_no_block_is_seen_before_its_stamp(sol, clock, monkeypatch):
    stamps, seen = clock
    _behind(monkeypatch, lambda i: stamps[i] - seen[i] - 3 * MS if i in (40, 41, 900) else 0)
    calls = []
    sim = outside.simulate(sol, Call(lambda ctx: calls.append((ctx.block, ctx.seen_ns))), {"x": _feed(stamps)},
                           latency=4)
    assert all(at >= stamps[b] for b, at in calls)
    # Nor before the block ahead of it was.
    assert [at for b, at in calls if b in (40, 41, 900)] == [seen[39], seen[39], max(seen[899], stamps[900])]
    assert sim.assumptions["outside"]["blocks_moved"] == 3
    text = next(c["text"] for c in sim.caveats if c["code"] == "outside_prices")
    assert "wrote 3 blocks before their own stamp" in text
    plain = outside.simulate(sol, Quote(), {"x": _feed(stamps)}, latency=4, block_seen=245)
    assert plain.assumptions["outside"]["blocks_moved"] == 0


def test_numpy_numbers_are_taken_as_the_same_python_numbers(sol, clock):
    import json

    # Skipped where numpy is not installed: the release build runs these tests on the wheel with pytest alone.
    np = pytest.importorskip("numpy")

    feed = {"x": _feed(clock[0])}
    cuts = {}
    for name, latency in (("int", 4), ("numpy", np.int64(4))):
        cuts[name] = []
        sim = outside.simulate(sol, Call(lambda ctx: cuts[name].append(ctx.prices_ns)), feed, latency=latency)
        assert sim.assumptions["options"]["latency"] == 4
    assert cuts["numpy"] == cuts["int"]
    h = outside.Hedge(np.int64(5), np.float32(0.5), max_quote_age_ms=np.int64(100))
    assert h == outside.Hedge(5, 0.5, max_quote_age_ms=100)
    sim = outside.simulate(sol, Quote(hedge=True), feed, hedges={"x": h}, latency=4, block_seen=np.int64(245),
                           order_ms=np.float32(1))
    json.dumps(sim.assumptions, allow_nan=False)
    assert sim.hedges.height and set(sim.hedges["arrive_ns"] - sim.hedges["sent_ns"]) == {5 * MS}


def test_the_caveat_gives_a_long_move_in_plain_numbers():
    feed = {"messages": 10, "moved_rows": 3, "moved_max_ms": 1234.5, "longest_silence_ms": 5.0}
    text = next(c["text"] for c in hyperghost.caveats.caveats({"options": {}, "outside": {"feeds": {"x": feed}}})
                if c["code"] == "outside_prices")
    assert "up to 1,234 ms" in text


def test_one_replay_feed_cannot_change_hedge_market(sol):
    gold = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    with pytest.raises(ValueError, match="one market.*SOL.*xyz:GOLD"):
        outside.Feed.from_replay(iter([sol, gold]), block_seen=100)


@pytest.mark.parametrize("fail", [True, False])
def test_a_kept_final_context_cannot_submit_a_phantom_hedge(sol, clock, fail):
    last = []

    def act(ctx):
        last[:] = [ctx]
        if fail:
            raise RuntimeError("stopped")

    def run():
        return outside.simulate(sol, Call(act), {"x": _feed(clock[0])},
                                hedges={"x": outside.Hedge(0, 0)}, latency=4)

    if fail:
        with pytest.raises(RuntimeError, match="stopped"):
            run()
    else:
        assert run().hedges.is_empty()
    with pytest.raises(ValueError, match="earlier call"):
        last[0].hedge("x", "buy", 1)
    assert not last[0].hedge_pending


def test_only_the_callback_thread_can_submit_a_hedge(sol, clock):
    from concurrent.futures import ThreadPoolExecutor

    with ThreadPoolExecutor(max_workers=1) as worker:
        def act(ctx):
            with pytest.raises(ValueError, match="callback thread"):
                worker.submit(ctx.hedge, "x", "buy", 1).result()
            assert ctx.hedge("x", "buy", 1) == 0

        sim = outside.simulate(sol, _at(100, act, []), {"x": _feed(clock[0])},
                               hedges={"x": outside.Hedge(0, 0)}, latency=4)
        assert sim.hedges["id"].to_list() == [0]


@pytest.mark.parametrize("side", ["buy", "sell"])
def test_replay_hedges_share_both_quotes_around_arrival(sol, clock, side):
    stamps, _ = clock
    assert stamps[100] < stamps[101] < stamps[102]
    feed = _feed([stamps[100], stamps[102]], sz=[3, 5])
    feed._discrete = True

    def send(ctx):
        if 100 <= ctx.block <= 102:
            ctx.hedge("x", side, [2, 3, 5][ctx.block - 100])

    sim = outside.simulate(sol, Call(send), {"x": feed}, block_seen=0,
                           hedges={"x": outside.Hedge(0, 0)}, latency=4)
    # The middle hedge can rely on just one lot left before the block.
    # It also spends one of the five lots after it.
    assert sim.hedges["filled"].to_list() == [2.0, 1.0, 4.0]
