"""Post-only priority rates from replica_cmds (ROADMAP M33), on the
committed xyz:GOLD node fixture and its replica_cmds."""

from pathlib import Path

import pytest

import hyperghost

FIX = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "node_hip3"
BASE = FIX / "xyzGOLD_1260580001_1260590000"
GOLD = 110_003  # 100000 + 10000 * 1 (xyz) + 3 (GOLD in xyz's live meta)


@pytest.fixture(scope="module")
def rates():
    return hyperghost.read_replica(str(BASE) + "_replica_cmds.jsonl.gz", GOLD)


@pytest.fixture(scope="module")
def replay():
    return hyperghost.NodeReplay(
        str(BASE) + "_node_raw_book_diffs.jsonl.gz",
        str(BASE) + "_node_fills.jsonl.gz",
        [FIX / "xyzGOLD_1260580000_l4_checkpoint.json.gz", FIX / "xyzGOLD_1260590000_l4_checkpoint.json.gz"],
        "xyz:GOLD",
        4,
        statuses=str(BASE) + "_node_order_statuses.jsonl.gz",
    )


def test_rates_are_read(rates):
    info = rates.info()
    assert info["orders"] > 1_000 and info["paid"] > 0
    assert all(r >= 0 for r in rates.rates().values())


def test_every_priority_placement_paid_more_than_what_it_jumped(replay, rates):
    rep = replay.priority_fees(rates)
    assert rep["insert_before_adds"] > 100
    assert rep["insert_before_unpaid"] == 0
    assert rep["insert_before_unjoined"] == 0
    assert rep["insert_before_not_outbid"] == 0
    assert 0 < rep["all"]["paid_share"] < 1
    assert {d["distance"] for d in rep["by_distance"]} >= {"at best"}


class Probe(hyperghost.Strategy):
    """0.01 GOLD at the best bid every 200 blocks."""

    def on_start(self, ctx):
        ctx.submit("bid", ctx.best_bid, 0.01, "alo")

    def on_block(self, ctx):
        if ctx.block % 200 == 0 and ctx.best_bid is not None:
            ctx.submit("bid", ctx.best_bid, 0.01, "alo")


def test_a_paid_rate_outbids_and_is_charged(replay, rates):
    free = replay.simulate(Probe(), alo_rates=rates)
    paid = replay.simulate(Probe(), alo_rate_bps=1.0, alo_rates=rates)
    assert free.alo_priority_fees == 0
    assert paid.alo_priority_fees > 0
    assert paid.orders["priority_passed"].sum() == 0
    assert free.orders["priority_passed"].sum() > 0
    assert paid.orders["priority_jumped"].sum() > 0
    # The fee is a cost whether or not the orders fill: in pnl fees and net.
    assert paid.pnl["alo_priority_fees"] == pytest.approx(paid.alo_priority_fees)
    trading = paid.pnl["fees"] - paid.pnl["alo_priority_fees"]
    assert trading == pytest.approx(0.0, abs=1e-12)  # maker_fee 0 by default
    if paid.pnl["net"] is not None:
        assert paid.pnl["net"] == pytest.approx(paid.pnl["gross"] - paid.pnl["fees"])


def test_a_rate_needs_the_rates_of_others(replay):
    with pytest.raises(ValueError):
        replay.simulate(Probe(), alo_rate_bps=1.0)
