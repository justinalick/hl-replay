from dataclasses import replace
from fractions import Fraction

from hyperghost.admission import RiskCut, check, requirements
from hyperghost.market_history import Definition, History

rule = Definition(
    "dex:ES", "a", 1, 10, 100, 1, 1, "USD", 0, 10, 5000, ((0, 10), (1000, 5))
)
cut = RiskCut(rule.key, "USD", "cross", 0, 100, 10, 100, 30, 0, 0)


def test_continuous_margin_and_fill_recheck():
    assert requirements(rule, 999, 10) == (0, Fraction(999, 10), Fraction(999, 20))
    assert requirements(rule, 1000, 10) == (1000, 200, 50)
    assert requirements(rule, 1200, 10) == (1000, 240, 70)
    h = History(":memory:")
    h.record(rule)
    assert check(h, rule, 10, 100, cut, 9, 100).free == 10
    assert (
        check(h, rule, 10, 100, replace(cut, mode="isolated"), 9, 100).reason
        == "margin"
    )
    assert (
        check(h, rule, 11, 101, replace(cut, mark=80), 9, 100, phase="fill").reason
        == "margin"
    )
    assert check(h, rule, 10, 99, cut, 1, 100).reason == "unknown"
    # The same rule read again after a restart must not block orders.
    assert check(h, replace(rule, seen_ns=900), 10, 900, cut, 9, 100).allowed
    h.close()


def test_competing_reductions_cap_and_missing_state():
    h = History(":memory:")
    h.record(rule)
    long = replace(cut, position=4, open_interest=5000)
    assert check(h, rule, 10, 100, long, 1, 100).reason == "open_interest"
    assert check(h, rule, 10, 100, long, -5, 100).reason == "open_interest"
    a = check(h, rule, 10, 100, long, -3, 100, reduce_only=True)
    b = check(
        h,
        rule,
        10,
        100,
        replace(long, reducing_reserved=abs(a.lots)),
        -3,
        100,
        reduce_only=True,
    )
    assert (a.lots, b.lots) == (-3, -1)
    assert (
        check(h, rule, 10, 100, replace(cut, open_interest=None), 1, 100).reason
        == "unknown"
    )
    h.record(replace(rule, height=11, state="paused"))
    assert (
        check(h, rule, 11, 100, cut, 1, 100, phase="fill").reason
        == "definition_changed"
    )
    h.close()


def test_plain_order_cannot_close_lots_already_reserved():
    h = History(":memory:")
    h.record(rule)
    long = replace(cut, position=4, open_interest=5000)
    assert check(h, rule, 10, 100, long, -4, 100).allowed
    taken = replace(long, reducing_reserved=3)
    assert check(h, rule, 10, 100, taken, -1, 100).allowed
    assert check(h, rule, 10, 100, taken, -4, 100).reason == "open_interest"
    # Both fill: short 3 lots at 100, so 30 of margin at 10x.
    room = replace(taken, open_interest=0)
    assert check(h, rule, 10, 100, room, -4, 100).initial == 30
    poor = check(h, rule, 10, 100, replace(room, cross_equity=29), -4, 100)
    assert poor.reason == "margin"
    h.close()
