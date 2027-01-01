from decimal import Decimal

import hyperghost as hg
import pytest
from hyperghost.own_book import OwnBook, Owner

maker = Owner("a", "quote")
hedge = Owner("a", "hedge")
sibling = Owner("b", "arb")
outside = Owner("external", "other")
rows = [("ask", 10, 1, 3), ("ask", 10, 2, 5)]


def test_self_cancel_no_fee_and_no_depth_reuse():
    book = OwnBook(rows, {1: maker, 2: outside}, {"a"})
    assert book.levels("public")[("ask", 10)] == 8
    assert book.levels()[("ask", 10)] == 5
    sweep = book.sweep(hedge, "bid", 10, 4, taker_ppm=100)
    assert [o.oid for o in sweep.canceled] == [1]
    assert [(m.size, m.fee) for m in sweep.fills] == [(4, Decimal("0.004"))]
    assert book.sweep(hedge, "bid", 10, 2).remaining == 1
    assert not book.orders()


def test_different_desk_account_and_unknown():
    book = OwnBook(rows, {1: sibling}, {"a", "b"})
    assert not book.levels()
    assert book.sweep(hedge, "bid", 9, 4).remaining == 4
    sweep = book.sweep(hedge, "bid", 10, 4)
    assert sweep.fills[0].internal and sweep.fills[0].maker.owner == sibling
    assert sweep.unknown_oid == 2 and sweep.remaining == 1
    assert book.orders("unknown") == book.orders()
    with pytest.raises(ValueError):
        OwnBook(rows + rows, {}, {"a"})


def test_real_book_copy():
    frame = hg.NodeReplay(**hg.node_fixture_paths()).book_at(block=1260150001)
    first = frame.filter(frame["side"] == "bid").row(0, named=True)
    book = OwnBook.from_frame(frame, {first["oid"]: maker}, {"a"})
    sweep = book.sweep(hedge, "ask", first["px"], 1)
    assert sweep.canceled[0].oid == first["oid"]
    assert len(frame) == len(book.orders()) + 1


def test_one_account_name_is_not_a_set_of_letters():
    # frozenset("desk") is the accounts d, e, s and k. The desk's own order
    # then counted as outside size in levels("external"), with no error.
    with pytest.raises(ValueError):
        OwnBook(rows, {1: Owner("desk", "quote"), 2: outside}, "desk")
    book = OwnBook(rows, {1: Owner("desk", "quote"), 2: outside}, ["desk"])
    assert book.levels()[("ask", 10)] == 5


def test_partial_sweep_and_fee_ignore_ambient_decimal_rounding():
    from decimal import localcontext

    book = OwnBook([("ask", "12.345", 1, "123.456"), ("ask", "12.345", 2, 1)],
                   {1: outside, 2: outside}, {"a"})
    with localcontext() as ctx:
        ctx.prec = 4
        initial = book.levels()
        first = book.sweep(hedge, "bid", "12.345", "0.001", taker_ppm=123)
        second = book.sweep(hedge, "bid", "12.345", "124.455")
    assert initial[("ask", Decimal("12.345"))] == Decimal("124.456")
    assert first.fills[0].fee == Decimal("0.000001518435")
    assert [m.size for m in second.fills] == [Decimal("123.455"), 1]
    assert second.remaining == 0 and not book.orders()


def test_bid_priority_validation_does_not_round_prices():
    from decimal import localcontext

    with localcontext() as ctx:
        ctx.prec = 3
        with pytest.raises(ValueError, match="best first"):
            OwnBook([("bid", "10.01", 1, 1), ("bid", "10.02", 2, 1)], {}, {"a"})
