from dataclasses import replace
from decimal import Decimal

import hyperghost as hg
import pytest
from hyperghost.queue_decision import Path, compare, locate

orders = [("bid", 100, 1, 3), ("bid", 100, 2, 3)]
path = Path("a", 0, 0, 2, 99, 2, 101, priority_ahead=0)


def test_existing_queue_and_sunk_priority():
    front = compare(orders, 1, [path], tick=1, priority_ppm=100)
    back = compare(orders, 2, [path], tick=1, priority_ppm=100)
    assert front["outcomes"]["keep"][0].net == 2
    assert back["outcomes"]["keep"][0].filled == 0
    assert front["outcomes"]["repost"][0].filled == 0
    assert back["outcomes"]["priority"][0].net == Decimal("1.97")
    noflow = compare(orders, 1, [replace(path, later_flow=0)], tick=1, priority_ppm=100)
    assert noflow["outcomes"]["priority"][0].net == Decimal("-0.03")
    assert noflow["preferred"] is None and not noflow["estimates"]


def test_cancel_race_partial_hedge_and_rejection():
    p = replace(path, race_flow=2, gap_flow=1, later_flow=0, hedge_size=1)
    report = compare(
        orders,
        1,
        [p, replace(p, episode="b", cancel_ok=False)],
        tick=1,
        terminal_per_unit=1,
    )
    canceled, failed = report["outcomes"]["cancel"]
    assert (canceled.filled, canceled.residual, canceled.net) == (2, 1, -1)
    assert failed == report["outcomes"]["keep"][1]
    with pytest.raises(ValueError):
        compare(orders, 1, [p, p], tick=1)
    with pytest.raises(ValueError):
        compare(orders, 1, [replace(p, priority_ahead=None)], tick=1, priority_ppm=10)


def test_paired_ticks_and_ask_sign():
    ask = [("ask", 100, 1, 3), ("ask", 100, 2, 3)]
    paths = [replace(path, episode=str(i), hedge_price=98) for i in range(30)]
    result = compare(ask, 1, paths, tick="0.5", draws=100)
    assert result["preferred"] == "keep"
    assert result["estimates"]["cancel"]["interval"] == (-4, -4)
    assert result["estimates"]["repost"]["ticks"] == -4 / Decimal("1.5")
    assert compare(ask, 1, paths, tick=1, draws=100) == compare(
        ask, 1, paths, tick=1, draws=100
    )


def test_fixture_place():
    frame = hg.NodeReplay(**hg.node_fixture_paths()).book_at(block=1260150001)
    row = frame.filter(frame["place"] > 0).row(0, named=True)
    assert float(locate(frame, row["oid"]).ahead) == pytest.approx(row["size_ahead"])


def test_small_queue_lots_and_paired_deltas_survive_rounding():
    from decimal import localcontext

    rows = [("bid", 100, 1, 1000), ("bid", 100, 2, "0.1"), ("bid", 100, 3, 1)]
    paths = [replace(path, episode=str(i), later_flow=1001) for i in range(2)]
    with localcontext() as ctx:
        ctx.prec = 4
        report = compare(rows, 3, paths, tick=1, minimum=2, draws=100)
        assert report["place"].ahead == Decimal("1000.1")
        assert report["place"].behind == 0
        assert report["outcomes"]["keep"][0].filled == Decimal("0.9")
        assert report["estimates"]["cancel"]["delta"] == Decimal("-0.9")
        assert ctx.prec == 4


def test_bootstrap_preserves_small_priority_cost_against_large_cashflows():
    paths = [
        replace(path, episode=str(i), hedge_price="1000000000000000000000000100")
        for i in range(2)
    ]
    result = compare(orders[:1], 1, paths, tick=1, priority_ppm=1, minimum=2, draws=100)
    cost = Decimal("-0.0003")
    assert result["estimates"]["priority"]["interval"] == (cost, cost)
    assert result["estimates"]["priority"]["delta"] == cost
