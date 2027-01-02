"""Feed cutoffs and order arrivals must use the same measured delays."""

import polars as pl
import pytest

import hyperghost
from hyperghost import outside


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


class FirstBid(hyperghost.Strategy):
    def on_block(self, ctx):
        if ctx.block == 0:
            self.receipt = ctx.feeds["x"].stamp
            ctx.submit("bid", ctx.best_bid, 1)


def measured(samples):
    return {"samples": samples, "taker": 4, "cancel": 4}


def simulate(sol, latency, segmented=False):
    stamps = sol.top_of_book()["ts_ns"]
    feed = outside.Feed(pl.DataFrame({"recv_ns": stamps, "stamp": stamps}))
    strategy = FirstBid()
    result = outside.simulate(
        iter([sol]) if segmented else sol,
        strategy,
        {"x": feed},
        latency=latency,
        block_seen=1000,
    )
    return strategy.receipt, result.orders["live_block"][0]


@pytest.mark.parametrize("segmented", [False, True])
def test_delay_samples_consumed_once(sol, segmented):
    samples = [(0, "alo", 3)]
    expected = simulate(sol, measured(samples), segmented)
    assert expected == (sol.top_of_book()["ts_ns"][3], 3)
    assert simulate(sol, measured(iter(samples)), segmented) == expected


def test_changing_log_cannot_expose_a_price_after_arrival(sol):
    class Log:
        reads = 0

        def __iter__(self):
            self.reads += 1
            yield (0, "alo", 3 if self.reads == 1 else 1)

    log = Log()
    receipt, live = simulate(sol, measured(log))
    assert receipt <= sol.top_of_book()["ts_ns"][live]
    assert live == 3
    assert log.reads == 1


@pytest.mark.parametrize("segmented", [False, True])
def test_integer_latency_is_read_once(sol, segmented):
    class Blocks:
        reads = 0

        def __index__(self):
            self.reads += 1
            return 3 if self.reads == 1 else 1

    blocks = Blocks()
    receipt, live = simulate(sol, blocks, segmented)
    assert receipt <= sol.top_of_book()["ts_ns"][live]
    assert live == 3
    assert blocks.reads == 1


def test_boolean_latency_still_rejected(sol):
    with pytest.raises(TypeError, match="latency"):
        simulate(sol, True)
