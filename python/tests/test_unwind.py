from dataclasses import replace
from decimal import Decimal

import pytest
from hyperghost.depth_hedge import Depth, Venue
from hyperghost.unwind import Snapshot, stress, tails

venues = {"A": Venue(1, 100, 2, 8, 100), "B": Venue(2, 0, 6, 1, 100)}
primary = Snapshot("A", 0, 1, Depth({99: 10}, {}), Depth({99: 2}, {}), 750000)
backup = Snapshot("B", 0, 1, Depth({98: 2}, {}), Depth({}, {}))
params = {"start_ns": 1, "deadlines": [1, 2, 6, 10], "limit": 98, "benchmark": 100}


def test_one_offline_name_cannot_disable_its_component_letters():
    mixed = {**venues, "AB": venues["A"]}
    tape = [primary, backup, replace(primary, venue="AB")]
    rows = stress(10, mixed, tape, offline="AB", **params)
    assert rows == stress(10, mixed, tape, offline=["AB"], **params)
    assert rows[-1].filled == 10


def test_six_of_ten_and_outage():
    before, partial, done, known = stress(
        10, venues, [primary, backup], retries=[3, 4], **params
    )
    assert before.filled == 0 and before.cost == 0
    assert (partial.filled, partial.residual, partial.flat_ns) == (6, 4, None)
    assert partial.slippage == 6 and partial.fees == Decimal("0.0594")
    assert done.flat_ns == 6 and done.confirmed == 10 and known.confirmed == 0
    assert done.unit_ns == 10 * 2 + 4 * 4
    out = stress(10, venues, [primary, backup], offline=["A"], **params)[-1]
    assert out.filled == 4 and out.cost == 8 and out.flat_ns is None
    slow = stress(10, venues, [primary, backup], extra_delay_ns=5, **params)
    assert slow[2].filled == 0


def test_retry_short_exit_no_reuse_and_tail_abstention():
    ask = replace(
        primary,
        public=Depth({}, {101: 4}, False),
        own=Depth({}, {}),
        survival_ppm=1000000,
    )
    more = replace(ask, exch_ns=14, recv_ns=15, public=Depth({}, {101: 6}))
    rows = stress(
        -6,
        venues,
        [ask, more],
        start_ns=1,
        deadlines=[12, 22],
        limit=102,
        benchmark=100,
        retries=[10, 15, 20],
    )
    assert rows[0].residual == -2 and rows[0].limited_depth
    assert rows[1].flat_ns == 22 and rows[1].slippage == 6
    incomplete = replace(rows[0], deadline_ns=22)
    assert (
        tails([(1, rows[1]), (2, incomplete)])[-6, 22]["completed_cost_quantile"]
        is None
    )
    data = [(i, replace(rows[1], slippage=i)) for i in range(100)] + [(100, incomplete)]
    report = tails(data)[-6, 22]
    assert (
        report["completed_cost_quantile"] == 94 + rows[1].fees
        and report["censored"] == 1
    )
    with pytest.raises(ValueError):
        tails(data + data)


def test_impossible_ownership():
    with pytest.raises(ValueError):
        stress(10, venues, [replace(primary, own=Depth({99: 11}, {}))], **params)


def test_cost_and_tail_keep_fees_at_low_decimal_precision():
    from decimal import localcontext

    done = stress(10, venues, [primary, backup], **params)[-1]
    with localcontext() as context:
        context.prec = 3
        assert done.cost == Decimal("14.0594")
        report = tails([(1, done), (2, done)], quantile=0.5, minimum=2)
        assert report[10, 10]["completed_cost_quantile"] == done.cost


def test_completed_cost_rank_at_decimal_boundary():
    done = stress(10, venues, [primary, backup], retries=[3, 4], **params)[-1]
    data = [(i, replace(done, slippage=i, fees=Decimal(0))) for i in range(1, 301)]
    assert tails(data, quantile=0.81)[10, 10]["completed_cost_quantile"] == 243
    assert tails(data, quantile=0.810001)[10, 10]["completed_cost_quantile"] == 244
