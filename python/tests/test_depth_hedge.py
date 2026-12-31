from decimal import Decimal
from types import SimpleNamespace

import pytest
from hyperghost.depth_hedge import Depth, Exchange, Venue, exposure, route
from hyperghost.event_replay import run

v = {"A": Venue(1, 100, 1, 10, 100)}


def test_two_strategies_and_repeated_snapshot():
    book = Depth({99: 2}, {100: 5})
    update, tick = book.events("A", 1, 2)
    exchange = Exchange(v)
    exchange(update)

    def send(client, t):
        orders, _ = route(client, t, 4, 100, 99, v, {"A": tick})
        return exchange(orders[0])[0]

    first = send("first", 2)
    exchange(book.events("A", 4, 4)[0])
    second = send("second", 4)
    assert first.data.remaining == 0 and second.data.remaining == 3
    assert sum(f.units for f in exchange.executions) == 5
    exchange(Depth({}, {100: 7}).events("A", 6, 6)[0])
    assert send("third", 6).data.remaining == 2
    pre = exposure([(1, -8)], exchange.replies, 5)
    assert pre["residual"] == -3 and pre["confirmed"] == -8 and pre["peak"] == 8
    assert pre["fees"] == Decimal("0.05") and pre["slippage"] == 5
    assert pre["unit_ns"] == 24
    assert exposure([(1, -8)], exchange.replies, 20)["confirmed"] == -1


def test_multi_venue_rounding_and_fee_priority():
    venues = {"A": Venue(2, 20000, 2, 1, 5), "B": Venue(3, 0, 1, 1, 5)}
    a = Depth({}, {100: 2, 101: 3, 103: 1}).events("A", 1, 2)
    b = Depth({}, {101: 2}).events("B", 1, 2)
    e = Exchange(venues)
    orders, left = route("x", 2, 13, 101, 100, venues, {"A": a[1], "B": b[1]})
    assert [o.data.units for o in orders] == [6, 6] and left == 1
    run([*a, *b, *orders], object(), exchange=e)
    assert [(f.venue, f.price, f.units) for f in e.executions] == [
        ("B", 101, 6),
        ("A", 100, 4),
        ("A", 101, 2),
    ]
    with pytest.raises(ValueError):
        route("early", 1, 1, 101, 100, venues, {"A": a[1]})
    assert route("stale", 10, 1, 101, 100, venues, {"A": a[1]}) == ([], 1)


def test_arrival_change_retry_only_after_ack():
    venue = {"A": Venue(1, 0, 2, 5, 50)}
    old = Depth({101: 5}, {})
    thin = Depth({101: 2, 99: 4}, {}, False)
    new = Depth({101: 6}, {})
    tape = [*old.events("A", 1, 2), *thin.events("A", 3, 6), *new.events("A", 7, 8)]

    class Strategy:
        def on_tick(self, t):
            self.last = t
            if t.recv_ns == 2:
                return route("a", 2, -5, 100, 101, venue, {"A": t})[0]

        def on_ack(self, a):
            if a.data.remaining:
                return route(
                    "b", a.recv_ns, a.data.remaining, 100, 101, venue, {"A": self.last}
                )[0]

    engine = Exchange(venue)
    log = run(tape, Strategy(), exchange=engine)
    assert [d.trigger.recv_ns for d in log] == [2, 6, 8, 9, 16]
    assert [(f.at, f.units) for f in engine.executions] == [(4, -2), (11, -3)]
    assert engine.replies[0].data.limited_depth


def test_rejection_and_expiry_in_transit():
    update, tick = Depth({100: 2}, {}).events("A", 0, 1)
    e = Exchange(v)
    e(update)
    scenario = SimpleNamespace(hedge=1, hedge_ack=2, hedge_status="rejected")
    orders, _ = route("x", 1, -1, 100, 100, v, {"A": tick}, episode=scenario)
    assert e(orders[0])[0].data.status == "rejected"
    orders, _ = route("y", 100, -1, 100, 100, v, {"A": tick})
    assert e(orders[0])[0].data.status == "stale"
    with pytest.raises(ValueError):
        e(orders[0])


def test_reusing_capture_buffers_cannot_change_a_past_fill():
    bids, asks = {99: 2}, {100: 1}
    tape = list(Depth(bids, asks).events("A", 1, 2))
    bids.clear()
    asks[100] = 5
    tape.extend(Depth(bids, asks).events("A", 8, 9))

    class Buyer:
        def on_tick(self, tick):
            if tick.recv_ns == 2:
                return route("one", 2, 5, 100, 100, v, {"A": tick})[0]

    exchange = Exchange(v)
    run(tape, Buyer(), exchange=exchange)
    assert [(f.at, f.units) for f in exchange.executions] == [(3, 1)]
    assert tape[0].data.bids == {99: 2}


@pytest.mark.parametrize("ppm", [125, -125])
def test_execution_and_exposure_keep_exact_ppm_fees(ppm):
    from decimal import Inexact, localcontext

    venues = {"A": Venue(1, ppm, 1, 1, 100)}
    update, tick = Depth({}, {12345: 1, 12346: 1}).events("A", 1, 2)
    engine = Exchange(venues)
    engine(update)
    orders, _ = route("sweep", 2, 2, 12346, 12345, venues, {"A": tick})
    with localcontext() as context:
        context.prec = 4
        context.traps[Inexact] = True
        engine(orders[0])
        result = exposure([], engine.replies, 4)
    assert [f.fee for f in engine.executions] == [
        Decimal(px * ppm) / 1_000_000 for px in (12345, 12346)
    ]
    assert result["fees"] == Decimal(24691 * ppm) / 1_000_000


def test_ambiguous_snapshot_cannot_replenish_consumed_depth():
    def traded(complete):
        venues = {"A": Venue(1, 0, 0, 0, 100)}
        engine = Exchange(venues)
        for t, book in enumerate(
            (Depth({}, {100: 1}), Depth({}, {}, complete), Depth({}, {100: 1}))
        ):
            update, tick = book.events("A", t, t)
            engine(update)
            for arrival in route(str(t), t, 1, 100, 100, venues, {"A": tick})[0]:
                engine(arrival)
        return sum(f.units for f in engine.executions)

    assert traded(False) == 1
    assert traded(True) == 2
    with pytest.raises(ValueError, match="complete"):
        traded("false")
