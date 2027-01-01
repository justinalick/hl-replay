"""hyperghost.backtest: the PnL path is checked against the simulator, the
interval and the luck correction against data whose answer is known, funding
by hand, and the retest logic on runs with made-up PnL."""

import json
import math
import random
import statistics
import shutil
import subprocess
import sys
import textwrap
from pathlib import Path

import polars as pl
import pytest

import hyperghost
from hyperghost import backtest, kit

HOUR = 3_600 * 10**9
REPLICA = Path(__file__).parents[2] / "tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz"


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


@pytest.fixture(scope="module")
def gold():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))


class Taker(hyperghost.Strategy):
    """Buy with an IOC every 500 blocks, so that taker fees are paid."""

    def on_block(self, ctx):
        if ctx.block % 500 == 1 and ctx.best_ask:
            ctx.submit("bid", ctx.best_ask, 0.01, "ioc")


# --- the path adds up to what the simulator says --------------------------

@pytest.mark.parametrize("bucket_s", [1, 60, 3600])
def test_bucket_pnl_adds_up_to_net(sol, bucket_s):
    sim = sol.simulate(kit.JoinTouch(size=0.5), latency=2, maker_fee=0.00015, taker_fee=0.00045)
    ts, mids = backtest._marks(sol)
    b = backtest._buckets(ts, mids, sim, [], bucket_s * 10**9)
    assert sum(b.values()) == pytest.approx(sim.pnl["net"], abs=1e-9)
    assert sorted(b) == list(range(ts[0] // (bucket_s * 10**9), ts[-1] // (bucket_s * 10**9) + 1))


def test_bucket_pnl_includes_both_priority_fees(gold):
    rates = hyperghost.read_replica(str(REPLICA), 110003)
    ts, mids = backtest._marks(gold)
    for strategy, opts, fee in ((kit.JoinTouch(size=0.01), {"alo_rate_bps": 1.0}, "alo_priority_fees"),
                                (Taker(), {"taker_rate_bps": 1.0}, "taker_priority_fees")):
        sim = gold.simulate(strategy, latency=2, taker_fee=0.00045, alo_rates=rates, **opts)
        assert sim.pnl[fee] > 0
        b = backtest._buckets(ts, mids, sim, [], 60 * 10**9)
        assert sum(b.values()) == pytest.approx(sim.pnl["net"], abs=1e-9)


def test_priority_fees_fall_on_the_orders_that_can_have_paid():
    class S:
        fills = pl.DataFrame({"order_id": [2, 3], "block": [7, 8], "px": [10.0, 10.0], "sz": [1.0, 1.0],
                              "liquidity": ["taker", "taker"]})
        # Order 4 is what a modify of order 0 placed: only a fresh post-only order pays.
        orders = pl.DataFrame({"order_id": [0, 1, 2, 3, 4], "live_block": [1, 2, 7, 8, 9], "px": [10.0] * 5,
                               "sz": [3.0, 1.0, 1.0, 1.0, 3.0], "tif": ["alo", "alo", "ioc", "gtc", "alo"],
                               "status": ["canceled", "rejected", "filled", "filled", "resting"],
                               "replaces": [None, None, None, None, 0]})
        pnl = {"alo_priority_fees": 0.4, "taker_priority_fees": 0.2}
        assumptions = {"options": {"maker_fee": 0.0, "taker_fee": 0.0}}

    fees = {b: f for b, f in backtest._fees_by_block(S()).items() if f}
    assert fees == {1: pytest.approx(0.4), 7: pytest.approx(0.2)}


class Follow(hyperghost.Strategy):
    """Rest a post-only bid ``below`` the best bid and follow it with modify.
    When it is gone, place a new one."""

    def __init__(self, below):
        self.below, self.oid = below, None

    def on_block(self, ctx):
        if ctx.best_bid is None:
            return
        px = round(ctx.best_bid - self.below, 4)
        if self.oid not in ctx.open:
            self.oid = ctx.submit("bid", px, 0.05, "alo")
        elif self.oid in ctx.resting and ctx.resting[self.oid][1] != px:
            self.oid = ctx.modify(self.oid, px, 0.05)


def test_a_modify_pays_no_priority_fee(gold):
    rates = hyperghost.read_replica(str(REPLICA), 110003)
    for below in (0.0, 30.0):  # at the touch it fills and is placed again; far below it never fills
        sim = gold.simulate(Follow(below), latency=2, maker_fee=0.00015, alo_rates=rates, alo_rate_bps=1.0)
        o, f = sim.orders, sim.fills
        # Nearly every order is one that a modify placed.
        assert o["replaces"].null_count() < 10 < o.height and bool(f.height) == (below == 0.0)
        # What each block cost: the maker fee of its fills, and 1 bp of each
        # fresh order that came to rest in it.
        cost = {}
        for b, px, sz in zip(f["block"], f["px"], f["sz"]):
            cost[b] = cost.get(b, 0.0) + px * sz * 0.00015
        for b, px, sz, st, old in zip(o["live_block"], o["px"], o["sz"], o["status"], o["replaces"]):
            if old is None and st not in ("pending", "rejected"):
                cost[b] = cost.get(b, 0.0) + px * sz * 1e-4
        assert sum(cost.values()) == pytest.approx(sim.pnl["fees"])
        assert backtest._fees_by_block(sim) == pytest.approx(cost)
    # Far below, one fee is all that happened: one minute lost money, not one for every modify.
    got = backtest.interval(gold, sim)
    assert len(cost) == 1 and (got["active_buckets"], got["verdict"]) == (1, "too_short")


# --- a fake run, small enough to do by hand -------------------------------

class Book:
    """Four blocks, 30 minutes apart, from 10 minutes past an hour."""

    _coin = "SOL"

    def __init__(self):
        self.ts = [1000 * HOUR + m * 60 * 10**9 for m in (10, 40, 70, 100)]

    def top_of_book(self):
        return pl.DataFrame({"ts_ns": self.ts, "bid_px_0": [99.0, 101.0, 103.0, 97.0],
                             "ask_px_0": [101.0, 103.0, 105.0, 99.0]})


class Sim:
    """Buys 2 at 99 in block 1 and sells 1 at 104 in block 2; mids are
    100, 102, 104 and 98."""

    fills = pl.DataFrame({"order_id": [0, 1], "block": [1, 2], "side": ["bid", "ask"], "px": [99.0, 104.0],
                          "sz": [2.0, 1.0], "liquidity": ["maker", "taker"]})
    orders = pl.DataFrame({"order_id": [0, 1], "tif": ["alo", "ioc"]})
    pnl = {"net": -198 + 104 + 98 - 0.198 - 0.208, "alo_priority_fees": 0.0, "taker_priority_fees": 0.0}
    assumptions = {"options": {"maker_fee": 0.001, "taker_fee": 0.002}}


def rate(hour, r, ms=76, **kw):
    return {"coin": "SOL", "time": hour * 3_600_000 + ms, "fundingRate": str(r), "premium": "0", **kw}


def test_bucket_pnl_by_hand():
    book, sim = Book(), Sim()
    ts, mids = backtest._marks(book)
    b = backtest._buckets(ts, mids, sim, [], HOUR)
    # Hour 1000: long 2 from 99, mid 102, less the maker fee. Hour 1001: the rest.
    assert b[1000] == pytest.approx(2 * 3 - 0.198)
    assert b[1001] == pytest.approx(2 * 2 - 6 - 0.208)


def test_funding_by_hand():
    # One payment falls inside the window, at 1001:00, on 2 SOL at the mid before it, 102.
    f = backtest.funding(Book(), Sim(), [rate(1000, 0.5e-2), rate(1001, 1e-4), rate(1002, 1e-2)])
    assert len(f["payments"]) == 1
    assert f["pnl"] == pytest.approx(-2 * 102 * 1e-4)  # long pays when the rate is positive
    assert f["net"] == pytest.approx(Sim.pnl["net"] - 2 * 102 * 1e-4)
    assert backtest.funding(Book(), Sim(), [rate(1001, -1e-4)])["pnl"] == pytest.approx(2 * 102 * 1e-4)


def test_funding_counts_only_what_was_held_before_the_payment():
    # Moved to one hour later, the payment at 1002:00 is after the window's end,
    # and the hour the run started in was never held into.
    book = Book()
    book.ts = [t - 60 * 60 * 10**9 for t in book.ts]
    assert [p["ts_ns"] // HOUR for p in backtest.funding(book, Sim(), [rate(1000, 1e-4)])["payments"]] == [1000]


@pytest.mark.parametrize("rates, match", [
    ([rate(1000, 1e-4)], "no funding rate"),
    ([rate(1001, 1.25)], "fraction"),
    ([rate(1001, "nan")], "fraction"),
    ([rate(1001, 1e-4, coin="BTC")], "BTC"),
    ([rate(1001, 1e-4), rate(1001, 2e-4)], "two funding rates"),
])
def test_funding_refuses_rates_it_cannot_use(rates, match):
    with pytest.raises(ValueError, match=match):
        backtest.funding(Book(), Sim(), rates)


def test_interval_says_when_funding_is_left_out(tmp_path):
    assert backtest.interval(Book(), Sim())["unpaid_funding_hours"] == 1
    path = tmp_path / "f.json"
    path.write_text(json.dumps([rate(1001, 1e-4)]))
    got = backtest.interval(Book(), Sim(), rates=path)
    assert got["unpaid_funding_hours"] == 0 and got["funding"] == pytest.approx(-0.0204)
    assert got["net"] == pytest.approx(Sim.pnl["net"] - 0.0204)


class BuyFirst(hyperghost.Strategy):
    """Buy 1 at 12 with an IOC that lands in the first block."""

    def on_start(self, ctx):
        ctx.submit("bid", 12.0, 1.0, "ioc")


def test_an_ending_position_without_a_mid_is_refused_in_words(tmp_path):
    # Two made-up blocks: the first adds a bid, the second takes the only ask away.
    def order(oid, side, px):
        return {"coin": "SOL", "oid": oid, "side": side, "limitPx": px, "sz": "1.0"}

    def event(o, diff):
        return {"coin": "SOL", "oid": o["oid"], "side": o["side"], "px": o["limitPx"], "raw_book_diff": diff}

    bid, ask, low = order(1, "B", "10.0"), order(2, "A", "12.0"), order(3, "B", "9.0")
    paths = {"diffs": str(tmp_path / "diffs"), "fills": str(tmp_path / "fills"), "coin": "SOL", "sz_decimals": 2,
             "checkpoints": [str(tmp_path / "before"), str(tmp_path / "after")], "heights": [100, 102]}
    for path, book in zip(paths["checkpoints"], ([[bid], [ask]], [[bid, low], []])):
        Path(path).write_text(json.dumps([["SOL", book]]))
    with open(paths["diffs"], "w") as diffs, open(paths["fills"], "w") as fills:
        for height, e in ((101, event(low, {"new": {"sz": "1.0"}})), (102, event(ask, "remove"))):
            row = {"block_time": f"2026-12-16T00:00:0{height - 100}", "block_number": height}
            print(json.dumps({**row, "events": [e]}), file=diffs)
            print(json.dumps({**row, "events": []}), file=fills)
    r = hyperghost.NodeReplay(**paths)
    sim = r.simulate(BuyFirst())
    assert sim.pnl["position"] == 1 and sim.pnl["net"] is None
    buy, tiny = {"strategy": f"{__name__}:BuyFirst"}, {"label": "tiny", "paths": paths}
    for run in (lambda: backtest.funding(r, sim, []),
                lambda: backtest.interval(r, sim),
                lambda: backtest.break_even({**buy, "latencies": [1], "windows": [tiny]}, workers=1),
                lambda: backtest.walk_forward({**buy, "grid": {}, "steps": [tiny, {"fixture": "SOL"}]}, workers=1)):
        with pytest.raises(ValueError, match="no mid to value it at"):
            run()


# --- the interval and its verdict -----------------------------------------

def test_t_quantiles_match_the_tables():
    for df, want in ((4, 2.7764), (9, 2.2622), (11, 2.2010), (30, 2.0423), (100, 1.9840)):
        assert backtest._t975(df) == pytest.approx(want, abs=1e-3)


def noise(n, mu=0.0, rho=0.0, seed=1):
    r, v, out = random.Random(seed), 0.0, {}
    for k in range(n):
        v = rho * v + math.sqrt(1 - rho * rho) * r.gauss(0, 1)
        out[k] = mu + v
    return out


def test_the_interval_is_students_t_on_the_buckets():
    j = backtest._judge(dict(enumerate([1.0, -1.0] * 5)), 60)
    half = 2.2622 * math.sqrt(10) * math.sqrt(10 / 9)
    assert (j["net"], j["high"]) == (0, pytest.approx(half, abs=1e-2)) and j["low"] == -j["high"]


def test_verdicts():
    say = lambda b: backtest._judge(b, 60)["verdict"]
    assert say(noise(60, mu=1.5)) == "profit"
    assert say(noise(60, mu=-1.5)) == "loss"
    assert say(noise(60)) == "unclear"
    assert say(noise(8, mu=5)) == "too_short"
    assert say({k: 0.0 for k in range(50)}) == "no_trades"
    # Ten stretches, but only one of them traded: nothing to estimate from.
    assert say({**{k: 0.0 for k in range(50)}, 7: 3.0}) == "too_short"


def test_the_interval_covers_zero_about_95_times_in_100():
    hits = sum(backtest._judge(noise(20, seed=s), 60)["verdict"] == "unclear" for s in range(1000))
    assert 925 <= hits <= 970


def test_buckets_that_move_together_are_joined():
    b = noise(400, rho=0.8)
    j = backtest._judge(b, 60)
    assert j["bucket_s"] > 60 and j["net"] == pytest.approx(sum(b.values()))
    # A steady drift from loss to profit moves together at every length.
    assert backtest._judge({k: k - 9.5 for k in range(20)}, 60)["verdict"] == "too_short"


def test_the_text_warns_about_few_days():
    assert "1 day," in backtest._judge(noise(60), 60)["text"]
    week = {k * 1440 + m: x for k in range(5) for m, x in noise(30, seed=k).items()}
    got = backtest._judge(week, 60)
    assert got["days"] == 5 and "day" not in got["text"]


def test_a_recording_that_starts_a_moment_before_midnight_is_one_day():
    oxf = hyperghost.OxfordReplay(*hyperghost.fixture_paths())  # 180 s, the first 0.13 s before 00:00 UTC
    sim = oxf.simulate(kit.JoinTouch(size=0.3), latency=2)
    out = backtest.interval(oxf, sim, bucket_s=10)
    assert (out["days"], out["short_days"]) == (1, 1), (out["by_day"], out["text"])
    assert "covers 1 day and part of another," in out["text"]
    # The moment before midnight is not lost: it is counted with the day that follows.
    assert [d["day"] for d in out["by_day"]] == ["2025-12-01"]
    assert out["by_day"][0]["net"] == pytest.approx(out["net"])


def test_a_sliver_before_midnight_does_not_unlock_the_day_interval():
    rng = random.Random(0)
    first = 20_000 * 1440  # a minute that opens a UTC day
    four_days = {k: rng.gauss(0.05, 1.0) for k in range(first, first + 4 * 1440)}
    before = backtest._judge(four_days, 60)
    assert (before["days"], before["short_days"], before["day_low"]) == (4, 0, None)
    assert "covers 4 days, so the interval says nothing about how other days differ" in before["text"]
    # The same four days, with a first block stamped a moment before midnight: one more, empty, minute.
    after = backtest._judge({first - 1: 0.0, **four_days}, 60)
    assert (after["days"], after["short_days"], after["day_low"]) == (4, 1, None), after["text"]
    assert after["by_day"] == before["by_day"]
    assert after["text"] == before["text"].replace("4 days,", "4 days and part of another,")


def test_a_day_counts_when_it_has_more_than_half_the_data_of_the_fullest():
    def judged(*minutes, pnl=1.0):
        return backtest._judge({d * 1440 + m: pnl * (1 + (m + d) % 3) for d, n in enumerate(minutes)
                                for m in range(n)}, 60)

    # Short sessions of one length are days like any other.
    assert judged(*[30] * 5)["days"] == 5
    # Six hours, four whole days and one hour: neither end is a day, and their PnL is not dropped.
    got = judged(360, 1440, 1440, 1440, 1440, 60)
    assert (got["days"], got["short_days"], got["day_low"]) == (4, 2, None)
    assert "covers 4 days and parts of 2 others," in got["text"]
    assert [d["day"] for d in got["by_day"]] == ["1970-01-02", "1970-01-03", "1970-01-04", "1970-01-05"]
    assert sum(d["net"] for d in got["by_day"]) == pytest.approx(got["net"])
    assert got["by_day"][0]["net"] > got["by_day"][1]["net"] < got["by_day"][3]["net"]
    # Exactly half is not more than half; one minute more is.
    assert judged(720, 1440)["days"] == 1 and judged(721, 1440)["days"] == 2
    # A short day between two whole ones goes with the earlier.
    three = judged(1440, 10, 1440)
    assert three["days"] == 2 and three["by_day"][0]["net"] > three["by_day"][1]["net"]
    # Five days that count and one that does not: the interval is over the five.
    five = judged(1440, 1440, 1440, 1440, 1440, 5)
    nets = [d["net"] for d in five["by_day"]]
    assert (five["days"], five["short_days"], len(nets)) == (5, 1, 5) and "the 5 days" in five["text"]
    half = 2.7764 * statistics.stdev(nets) * math.sqrt(5)
    assert five["day_high"] - five["net"] == pytest.approx(half, rel=1e-3)


def test_a_day_is_labeled_the_same_on_every_system():
    # The label came from `datetime.fromtimestamp`, which on Windows takes no
    # time before 1970 or after the year 3000: four tests further down, whose
    # made-up days lie in 3284, failed there and nowhere else. This one passed
    # before the change everywhere but on Windows.
    got = backtest._judge({d * 1440 + m: 1.0 + m % 2 for d in (-1, 0, 20_000, 480_000) for m in range(30)}, 60)
    assert [d["day"] for d in got["by_day"]] == ["1969-12-31", "1970-01-01", "2024-10-04", "3284-03-12"]
    assert got["days"] == 4 and got["short_days"] == 0


def test_a_verdict_must_also_stand_out_from_day_to_day():
    # Every minute of a day shares that day's drift, so the minutes agree with
    # one another and the days do not.
    def days(*drifts):
        return {k * 1440 + m: x + d for k, d in enumerate(drifts) for m, x in noise(600, seed=k).items()}

    got = backtest._judge(days(0.5, -0.2, 0.4, -0.2, 0.5, 0.3), 60)
    if got["bucket_s"] == 60:
        assert got["low"] > 0
    assert got["day_low"] < 0 < got["day_high"] and got["verdict"] in ("unclear", "too_short")
    assert [d["day"] for d in got["by_day"]][:2] == ["1970-01-01", "1970-01-02"]
    assert sum(d["net"] for d in got["by_day"]) == pytest.approx(got["net"])

    steady = backtest._judge(days(*[0.5] * 6), 60)
    assert steady["verdict"] == "profit" and steady["day_low"] > 0 and "6 days" in steady["text"]
    totals = [d["net"] for d in steady["by_day"]]
    half = 2.5706 * statistics.stdev(totals) * math.sqrt(6)
    assert steady["day_high"] - steady["net"] == pytest.approx(half, rel=1e-3)
    few = backtest._judge(days(*[0.5] * 4), 60)
    assert few["day_low"] is None and few["verdict"] == "profit" and "4 days" in few["text"]


def test_interval_on_the_fixture_is_unclear(sol):
    sim = sol.simulate(kit.JoinTouch(size=0.3), latency=2, maker_fee=0.00015)
    got = backtest.interval(sol, sim)
    assert got["net"] == pytest.approx(sim.pnl["net"]) and got["low"] < 0 < got["high"]
    assert got["verdict"] == "unclear"
    for bad in (0, 7, 1.5, True):
        with pytest.raises(ValueError, match="bucket_s"):
            backtest.interval(sol, sim, bucket_s=bad)


# --- luck of the best variant ---------------------------------------------

def test_best_by_luck_is_right_when_nothing_has_an_edge():
    n, tries = 30, 8
    left, small = [], 0
    for s in range(200):
        series = [noise(n, seed=1000 * s + v) for v in range(tries)]
        luck, p = backtest._best_of_many(series, seed=s, draws=200)
        left.append(max(sum(x.values()) for x in series) - luck)
        small += p <= 0.1
    # The best of 8 earns about 1.42 standard deviations of a total; marked down, about none.
    assert abs(sum(left) / 200) < 0.25 * math.sqrt(n)
    assert 8 <= small <= 34  # about 20 of 200


def test_copies_of_a_variant_are_not_more_tries():
    a, b = noise(30, seed=1), noise(30, seed=2)
    assert backtest._best_of_many([a, b]) == backtest._best_of_many([a, b, a, dict(b), a])
    many = [noise(30, seed=s) for s in range(30)]
    assert backtest._best_of_many(many)[0] > 1.5 * backtest._best_of_many(many[:3])[0]


def test_a_real_edge_survives_the_mark_down():
    series = [noise(60, seed=s) for s in range(9)] + [noise(60, mu=1.0, seed=99)]
    luck, p = backtest._best_of_many(series)
    assert sum(series[-1].values()) > luck > 0 and p < 0.01


def test_one_variant_has_no_luck_to_mark_down():
    # The best of one variant without an edge earns nothing on average, and
    # the best of several never less than nothing. The average of the draws
    # came out below zero for about half the seeds, so a marked-down training
    # net could be above the net it marks down.
    one = noise(30, seed=7)
    assert [backtest._best_of_many([one], seed=s, draws=200)[0] for s in range(20)] == [0.0] * 20
    # Two variants that trade almost alike: nearly one try, never less than none.
    twin = {k: x + 1e-9 * (k % 2) for k, x in one.items()}
    assert min(backtest._best_of_many([one, twin], seed=s, draws=200)[0] for s in range(20)) >= 0.0
    # The chance is still that of the one variant's own total.
    assert 0.0 < backtest._best_of_many([one], draws=200)[1] <= 1.0


def test_best_by_luck_by_hand():
    # Two stretches, one variant earning (1, -1) and one (-1, 1). Half the
    # draws take one stretch twice, and the best total is then 2; the others
    # give 0. Two observations widen the draws by sqrt(2 / 1).
    luck, p = backtest._best_of_many([{0: 1.0, 1: -1.0}, {0: -1.0, 1: 1.0}], draws=4000)
    assert luck == pytest.approx(math.sqrt(2), rel=0.05) and p == 1.0


# --- break-even latency ---------------------------------------------------

BREAK = {"strategy": "join_touch", "params": {"size": 0.3}, "latencies": [1, 2, 16],
         "simulate": {"maker_fee": 0.00015}, "windows": [{"label": "SOL", "fixture": "SOL"}]}


def test_break_even_runs_each_delay(sol, tmp_path):
    out = tmp_path / "b.json"
    got = backtest.break_even(BREAK, workers=1, out=out)
    times = sol.top_of_book()["ts_ns"].to_list()
    mean_gap_ms = (times[-1] - times[0]) / (len(times) - 1) / 1e6
    for row in got["rows"]:
        sim = sol.simulate(kit.JoinTouch(size=0.3), latency=row["latency"], maker_fee=0.00015)
        assert row["net"] == pytest.approx(sim.pnl["net"]) and row["fills"] == sim.fills.height
        assert row["delay_ms"] == pytest.approx(mean_gap_ms * row["latency"])
        assert "_intervals" not in row["windows"][0]
    # On these 12 minutes the fastest delay loses and a slower one makes money: noise.
    assert got["break_even"] is None and got["clear_to"] is None and got["profitable_again"] == [2]
    assert any("mostly noise" in c for c in got["caveats"])
    again = backtest.break_even(json.loads(out.read_text())["config"], workers=2)
    assert again == got == json.loads(out.read_text())


def test_the_first_docs_example_runs_as_a_script(tmp_path):
    page = (Path(__file__).parents[2] / "docs/backtest.md").read_text(encoding="utf-8")
    code = page.split("```python\n")[1].split("```")[0]
    # Workers are started with spawn. The page and the module say what a script needs for that.
    for text in (page, backtest.__doc__):
        assert 'if __name__ == "__main__":' in text and "workers=1" in text
    script = tmp_path / "example.py"
    script.write_text('if __name__ == "__main__":\n' + textwrap.indent(code, "    ")
                      + '    print((result["break_even"], result["clear_to"], result["profitable_again"]))\n',
                      encoding="utf-8")
    done = subprocess.run([sys.executable, str(script)], capture_output=True, text=True)
    assert done.returncode == 0, done.stderr[-2000:]
    assert done.stdout.strip() == code.strip().splitlines()[-1].lstrip("# ")


def _made_up(monkeypatch, pnl, *, fills=1):
    """Replace the runs with made-up PnL: ``pnl(window label, params,
    latency)`` per bucket of 40. Returns the list of runs asked for."""
    asked = []
    labels = {}

    def bounds(w):
        i = labels.setdefault(w["label"], len(labels))
        return w.get("market", "SOL"), 100 * w.get("at", i), 100 * w.get("at", i) + 100

    def run(jobs, workers, *fns):
        rows = []
        for j in jobs:
            w, k = j["window"], j["simulate"].get("latency")
            asked.append((w["label"], json.dumps(j["params"], sort_keys=True)))
            at = bounds(w)[1] // 100 * 40
            b = {at + i: x + pnl(w["label"], j["params"], k) for i, x in noise(40, seed=at).items()}
            rows.append({"window": w["label"], "market": bounds(w)[0], "params": j["params"], "fills": fills,
                         "blocks": 10, "_intervals": 9, "seconds": 1.0, "unpaid_funding_hours": 0, "_buckets": b})
        return rows

    monkeypatch.setattr(kit, "_bounds", bounds)
    monkeypatch.setattr(kit, "_map", run)
    monkeypatch.setattr(kit, "_resolved", lambda w, role: {"label": w["label"], "role": role})
    return asked


def test_break_even_latency_needs_two_observations_in_one_stretch(monkeypatch):
    _made_up(monkeypatch, lambda w, p, k: 0)
    original = kit._map

    def singletons(*args):
        return [{**r, "blocks": 1, "_intervals": 0, "seconds": 0} for r in original(*args)]

    monkeypatch.setattr(kit, "_map", singletons)
    cfg = {"strategy": "x", "latencies": [1], "windows": [{"label": "a"}, {"label": "b"}]}
    assert backtest.break_even(cfg)["rows"][0]["delay_ms"] is None


def test_break_even_is_the_last_delay_before_the_first_loss(monkeypatch):
    _made_up(monkeypatch, lambda w, p, k: {1: 2, 2: 1.5, 3: 0.3, 4: -2, 5: 2}[k])
    cfg = {"strategy": "x", "latencies": [1, 2, 3, 4, 5], "windows": [{"label": "a"}]}
    got = backtest.break_even(cfg)
    assert (got["break_even"], got["clear_to"], got["profitable_again"]) == (3, 2, [5])
    assert not got["reached_end"]
    got = backtest.break_even({**cfg, "latencies": [1, 2]})
    assert got["break_even"] == 2 and got["reached_end"] and not got["profitable_again"]


def test_break_even_names_drawn_delays_without_their_samples(sol):
    """A log of delays is thousands of samples: once in the config is enough."""
    from hyperghost import Delays

    drawn = Delays([(i * 10**9, kind, 1 + i % 7) for i in range(600) for kind in ("alo", "cancel", "taker")])
    got = backtest.break_even({**BREAK, "latencies": [1, drawn.to_dict(), 2],
                               "simulate": {"maker_fee": 0.00015, "seed": 3}}, workers=1)
    assert got["config"]["latencies"][1] == drawn.to_dict()
    assert [r["latency"] for r in got["rows"]] == [1, drawn.describe(), 2]
    assert got["rows"][1]["delay_ms"] is None
    assert got["rows"][0]["delay_ms"] > 0
    assert got["rows"][2]["delay_ms"] == pytest.approx(2 * got["rows"][0]["delay_ms"])
    assert got["profitable_again"] == [drawn.describe(), 2]
    assert max(map(len, got["caveats"])) < 1_000
    # Nothing says which of these is slower than which.
    assert any("again at delays listed later" in c and "600 samples" in c for c in got["caveats"])
    assert any("drawn once" in c for c in got["caveats"])
    sim = sol.simulate(kit.JoinTouch(size=0.3), latency=drawn, seed=3, maker_fee=0.00015)
    assert got["rows"][1]["net"] == pytest.approx(sim.pnl["net"])


@pytest.mark.parametrize("pnl, verdict", [
    ({1: 2, 2: -2}, "profit"), ({1: 0.2, 2: -2}, "unclear"), ({1: -0.2, 2: -2}, "unclear"), ({1: -2, 2: -3}, "loss"),
])
def test_break_even_says_what_the_fastest_delay_did(monkeypatch, pnl, verdict):
    _made_up(monkeypatch, lambda w, p, k: pnl[k])
    got = backtest.break_even({"strategy": "x", "latencies": [1, 2], "windows": [{"label": "a"}]})
    first = got["rows"][0]
    assert first["verdict"] == verdict and (first["net"] > 0) == (pnl[1] > 0)
    said = [c for c in got["caveats"] if "fastest delay" in c]
    if verdict == "profit":
        assert got["clear_to"] == 1 and said == []
    elif verdict == "loss":
        assert len(said) == 1 and "the loss is larger than chance explains" in said[0]
    else:
        word = "profit" if pnl[1] > 0 else "loss"
        assert len(said) == 1 and f"the {word} cannot be told apart from luck" in said[0]


def test_break_even_tells_a_clear_loss_from_an_unclear_result(monkeypatch):
    _made_up(monkeypatch, lambda w, p, k: {1: -2, 2: 0}[k])
    cfg = {"strategy": "x", "latencies": [1, 2], "windows": [{"label": "a"}]}
    lost, unclear = backtest.break_even(cfg), backtest.break_even({**cfg, "latencies": [2]})
    assert (lost["rows"][0]["verdict"], unclear["rows"][0]["verdict"]) == ("loss", "unclear")
    assert lost["clear_to"] is None and unclear["clear_to"] is None
    assert "the loss is larger than chance explains" in lost["caveats"][0]
    assert not any("cannot be told apart from luck" in c for c in lost["caveats"])
    # The made-up noise sums to a loss of 4.4 there, so the caveat does not call it a profit.
    assert unclear["rows"][0]["net"] == pytest.approx(-4.4, abs=0.01)
    assert "the loss cannot be told apart from luck" in unclear["caveats"][0]


def test_break_even_says_so_when_nothing_traded_at_the_fastest_delay(monkeypatch):
    """A quoter that is never filled has no profit and no loss to tell from luck."""
    monkeypatch.setattr(sys.modules[__name__], "noise", lambda n, seed=1: dict.fromkeys(range(n), 0.0))
    _made_up(monkeypatch, lambda w, p, k: 0.0, fills=0)
    got = backtest.break_even({"strategy": "x", "latencies": [1, 2], "windows": [{"label": "a"}]})
    assert [(r["verdict"], r["net"]) for r in got["rows"]] == [("no_trades", 0.0)] * 2
    assert got["break_even"] is None and got["clear_to"] is None
    said = [c for c in got["caveats"] if "fastest delay" in c]
    assert len(said) == 1 and "nothing traded" in said[0] and "luck" not in said[0]


@pytest.mark.parametrize("change, match", [
    ({"latencies": []}, "at least one latency"),
    ({"latencies": [2, 1]}, "fastest first"),
    ({"simulate": {"latency": 2}}, "not in 'simulate'"),
    ({"windows": []}, "at least one window"),
    ({"windows": BREAK["windows"] * 2}, "count twice"),
    ({"latency": [1]}, "unknown config keys"),
    ({"funding": {"SOL": [rate(1, 9)]}}, "fraction"),
    ({"latencies": 2}, "'latencies' must be a list"),
    ({"windows": BREAK["windows"][0]}, "'windows' must be a list"),
    ({"params": [0.3]}, "'params' must be an object"),
    ({"simulate": None}, "'simulate' must be an object"),
    ({"funding": None}, "'funding' must be an object"),
])
def test_break_even_refuses(change, match):
    with pytest.raises(ValueError, match=match):
        backtest.break_even({**BREAK, **change})


# --- rolling retests ------------------------------------------------------

STEPS = [{"label": x} for x in "abcd"]
WALK = {"strategy": "x", "grid": {"v": [0, 1, 2]}, "steps": STEPS}


def test_each_fold_tunes_only_on_steps_before_its_test(monkeypatch):
    # Variant 1 is best in a, 2 in b, 0 in c; in d variant 1 would win by far.
    best = {"a": 1, "b": 2, "c": 0, "d": 1}
    asked = _made_up(monkeypatch, lambda w, p, k: 3.0 * (p["v"] == best[w]))
    got = backtest.walk_forward(WALK)
    assert [(f["train_steps"], f["test_step"], f["chosen"]["v"]) for f in got["folds"]] == \
        [([0], 1, 1), ([1], 2, 2), ([2], 3, 0)]
    # The last step is only a test, so only the chosen variant ran there.
    assert [p for w, p in asked if w == "d"] == ['{"v": 0}']
    # Every test step missed its own best variant: no edge out of sample.
    assert all(f["train"]["verdict"] == "profit" for f in got["folds"])
    assert got["test"]["net"] == pytest.approx(sum(f["test"]["net"] for f in got["folds"]))
    assert got["test"]["verdict"] == "unclear"


def test_anchored_folds_keep_every_earlier_step(monkeypatch):
    _made_up(monkeypatch, lambda w, p, k: {"a": 9, "b": 1, "c": 1, "d": 0}[w] * (p["v"] == (w == "a")))
    roll = backtest.walk_forward({**WALK, "train_steps": 2})
    anch = backtest.walk_forward({**WALK, "train_steps": 2, "anchored": True})
    assert [f["train_steps"] for f in roll["folds"]] == [[0, 1], [1, 2]]
    assert [f["train_steps"] for f in anch["folds"]] == [[0, 1], [0, 1, 2]]
    assert [f["chosen"]["v"] for f in roll["folds"]] == [1, 0]
    assert [f["chosen"]["v"] for f in anch["folds"]] == [1, 1]


def test_the_luck_correction_uses_the_stretches_of_the_interval(monkeypatch):
    # PnL that carries over from minute to minute: both must use longer stretches.
    steady = noise
    monkeypatch.setitem(globals(), "noise", lambda n, seed: steady(n, rho=0.8, seed=seed))
    _made_up(monkeypatch, lambda w, p, k: 0.1 * p["v"])
    seen = []
    monkeypatch.setattr(backtest, "_best_of_many", lambda s: seen.append([len(x) for x in s]) or (0.0, 1.0))
    fold = backtest.walk_forward({**WALK, "train_steps": 3})["folds"][0]
    assert fold["train"]["bucket_s"] > 60 and seen == [[fold["train"]["buckets"]] * 3]


def _days_of_hours(monkeypatch, pnl, days, hours=24):
    """Training steps of one UTC day each, with made-up PnL per hour:
    ``pnl(day, variant, hour)``. Returns the config."""
    labels = [f"d{i}" for i in range(days + 1)]
    midnight = 480_000 * 24  # the hour number of a UTC midnight, in the year 3284: any day will do

    def bounds(w):
        i = labels.index(w["label"])
        return "SOL", 100 * i, 100 * i + 100

    def run(jobs, workers, *fns):
        return [{"window": j["window"]["label"], "market": "SOL", "params": j["params"], "fills": 1, "blocks": 10,
                 "seconds": 1.0, "unpaid_funding_hours": 0,
                 "_buckets": {midnight + hours * d + h: pnl(d, j["params"]["v"], h) for h in range(hours)}}
                for j in jobs for d in [labels.index(j["window"]["label"])]]

    monkeypatch.setattr(kit, "_bounds", bounds)
    monkeypatch.setattr(kit, "_map", run)
    monkeypatch.setattr(kit, "_resolved", lambda w, role: {"label": w["label"], "role": role})
    return {"strategy": "x", "grid": {"v": list(range(8))}, "steps": [{"label": d} for d in labels],
            "train_steps": days, "bucket_s": 3600}


@pytest.mark.parametrize("days, redrawn", [(4, 96), (5, 5), (6, 6)])
def test_the_luck_correction_redraws_whole_days_from_five_days_up(monkeypatch, days, redrawn):
    # The verdict has an interval over days from five days up, because the
    # hours of one day share its trend. The luck correction has to redraw the
    # same thing, or it calls a few good days an edge.
    r = random.Random(3)
    cfg = _days_of_hours(monkeypatch, lambda d, v, h: r.gauss(0, 1), days)
    seen = []
    monkeypatch.setattr(backtest, "_best_of_many", lambda s: seen.append({len(x) for x in s}) or (0.0, 1.0))
    fold = backtest.walk_forward(cfg)["folds"][0]
    assert fold["train"]["days"] == days and fold["train"]["bucket_s"] == 3600
    assert (fold["train"]["day_low"] is None) == (days < 5)
    assert seen == [{redrawn}]


def test_luck_p_is_seldom_small_when_days_differ_and_nothing_has_an_edge(monkeypatch):
    # Six days of hours, eight variants, none with an edge. Each variant has a
    # level of its own on each day, 0.35 of an hour's standard deviation:
    # neighboring hours correlate 0.11, too little for the fields to be
    # withheld. Redrawing the hours gave luck_p <= 0.05 in 33 of these 60
    # trials; it should be about 3 of 60.
    r = random.Random(42)
    small = 0
    for _ in range(60):
        level = {}
        cfg = _days_of_hours(
            monkeypatch, lambda d, v, h: level.setdefault((d, v), r.gauss(0, 0.35)) + r.gauss(0, 1), 6)
        fold = backtest.walk_forward(cfg)["folds"][0]
        small += fold["luck_p"] is not None and fold["luck_p"] <= 0.05
    assert small <= 9, f"luck_p <= 0.05 in {small} of 60 trials with no edge"


def test_markets_in_one_step_share_their_time(monkeypatch):
    _made_up(monkeypatch, lambda w, p, k: 0.0)
    two = [[{"label": f"{m}{i}", "market": m, "at": i} for m in ("SOL", "BTC")] for i in range(3)]
    got = backtest.walk_forward({**WALK, "steps": two})
    # The same noise in both markets: one stretch of time each, not two.
    assert got["test"]["buckets"] == 80
    with pytest.raises(ValueError, match="after its training"):
        backtest.walk_forward({**WALK, "steps": [w for s in two for w in s]})


def test_walk_forward_agrees_with_a_sweep(gold):
    sweep = {"strategy": "inventory_skew", "grid": {"size": [0.3, 0.6], "skew": [0, 0.002]},
             "simulate": {"latency": 2, "maker_fee": 0.00015}}
    sol, xyz = {"label": "SOL", "fixture": "SOL"}, {"label": "GOLD", "fixture": "xyz:GOLD"}
    a = kit.sweep({**sweep, "train": [sol], "test": [xyz]}, workers=1)
    b = backtest.walk_forward({**sweep, "steps": [sol, xyz]}, workers=1)
    fold = b["folds"][0]
    assert fold["chosen"] == a["chosen"] and b["variants_tried"] == a["variants_tried"] == 4
    assert b["test"]["net"] == pytest.approx(a["test"][0]["net"])
    assert fold["train"]["net"] == pytest.approx(max(r["net"] for r in a["train"]))
    assert fold["train_net_marked_down"] == pytest.approx(fold["train"]["net"] - fold["best_by_luck"])
    assert len(b["runs"]) == 5 and not any("_buckets" in r for r in b["runs"])
    json.dumps(b, allow_nan=False)


@pytest.mark.parametrize("change, match", [
    ({"steps": STEPS[:1]}, "more than 1 steps"),
    ({"train_steps": 4}, "more than 4 steps"),
    ({"train_steps": 0}, "train_steps"),
    ({"steps": [{"label": "b", "at": 1}, {"label": "a", "at": 0}]}, "after its training"),
    ({"steps": [[{"label": "a"}, {"label": "b"}], {"label": "c"}]}, "two windows of one market"),
    ({"grid": {"v": []}}, "grid is empty"),
    ({"select": "net"}, "unknown config keys"),
    ({"steps": STEPS[0]}, "'steps' must be a list"),
    ({"grid": [0, 1, 2]}, "'grid' must be an object"),
])
def test_walk_forward_refuses(monkeypatch, change, match):
    _made_up(monkeypatch, lambda w, p, k: 0.0)
    with pytest.raises(ValueError, match=match):
        backtest.walk_forward({**WALK, **change})


@pytest.mark.parametrize("run, cfg", [
    (backtest.break_even, {"strategy": "x", "params": {"max_position": float("inf")}, "latencies": [1, 2],
                           "windows": [{"label": "a"}]}),
    (backtest.walk_forward, {**WALK, "grid": {"v": [0, 1], "limit": [float("inf")]}}),
])
def test_a_config_that_cannot_be_saved_is_refused_before_it_runs(monkeypatch, tmp_path, run, cfg):
    # A result file is strict JSON, which has no infinity. kit.InventorySkew's
    # documented default is max_position=inf, so a config can hold one. The
    # error came when the file was written: every run was made, then lost.
    asked = _made_up(monkeypatch, lambda w, p, k: 0.1)
    out = tmp_path / "result.json"
    with pytest.raises(ValueError, match="not finite"):
        run(cfg, out=out)
    assert asked == [] and not out.exists()
    # Without a file to write, the same config runs as it did.
    assert run(cfg)["config"] == cfg and asked


# --- archives -------------------------------------------------------------

def test_an_archive_window_gives_the_same_run(tmp_path, sol):
    p, files = hyperghost.node_fixture_paths(), []
    for stream, src in (("diffs", p["diffs"]), ("fills", p["fills"])):
        files.append({"stream": stream, "path": f"{stream}.jsonl.gz", "from": 1260150001, "to": 1260160000})
        shutil.copy(src, tmp_path / f"{stream}.jsonl.gz")
    for h, src in zip((1260150000, 1260160000), p["checkpoints"]):
        files.append({"stream": "checkpoint", "path": f"{h}.json.gz", "height": h})
        shutil.copy(src, tmp_path / f"{h}.json.gz")
    (tmp_path / "manifest.json").write_text(json.dumps(
        {"market": "SOL", "sz_decimals": 2, "from_block": 1260150001, "to_block": 1260160000, "files": files}))
    got = backtest.break_even({**BREAK, "windows": [{"label": "SOL", "archive": str(tmp_path)}]}, workers=1)
    assert got["rows"] == backtest.break_even(BREAK, workers=1)["rows"]


def test_split_archive_covers_every_interval_once(tmp_path):
    files = [{"stream": s, "path": f"{s}_{i}.gz", "from": 100 * i + 1, "to": 100 * i + 100}
             for i in range(5) for s in ("diffs", "fills")]
    for f in files:
        (tmp_path / f["path"]).write_bytes(b"")
    files += [{"stream": "checkpoint", "path": f"ck_{i}.gz", "height": 100 * i} for i in range(6)]
    (tmp_path / "manifest.json").write_text(json.dumps(
        {"market": "SOL", "sz_decimals": 2, "from_block": 1, "to_block": 500, "files": files}))
    steps = backtest.split_archive(tmp_path, 3)
    assert [s["blocks"] for s in steps] == [[1, 100], [101, 300], [301, 500]]
    bounds = [kit._bounds(s) for s in steps]
    assert all(a[2] == b[1] for a, b in zip(bounds, bounds[1:]))
    with pytest.raises(ValueError, match="between 1 and 5"):
        backtest.split_archive(tmp_path, 6)


def test_walk_forward_withholds_luck_when_buckets_still_move_together(monkeypatch):
    # At 240 seconds there are ten buckets, but still a strong trend.
    monkeypatch.setitem(globals(), "noise", lambda n, seed: {i: i + 1 for i in range(n)})
    _made_up(monkeypatch, lambda w, p, k: p["v"])
    fold = backtest.walk_forward(WALK)["folds"][0]
    assert fold["train"]["active_buckets"] == 10
    assert fold["train"]["verdict"] == "too_short"
    for key in ("luck_p", "best_by_luck", "train_net_marked_down"):
        assert fold[key] is None
