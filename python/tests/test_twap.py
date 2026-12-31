from types import SimpleNamespace as NS
import pytest
from hyperghost.twap import Twap


def test_late_slice_cap_and_cancel_reconciles_last_execution():
    orders = []

    def submit(*args, **kwargs):
        orders.append(args)
        return len(orders)

    d = NS(
        ts_ns=0,
        depth=lambda m: ([(99, 10)], [(101, 10)]),
        decimals=lambda m: (0, 0),
        states={},
        updated=("M",),
        open={},
        submit=submit,
    )
    s = Twap("M", "bid", 110, 300, limit=102)
    s.start(d)
    assert orders == [("M", "bid", 102, 10, "ioc")]
    d.states[1] = NS(filled=2)
    d.ts_ns = 150 * 10**9
    s.on_clock(d)
    assert orders[-1][3] == 30
    s.cancel()
    d.states[2] = NS(filled=15)
    d.ts_ns *= 2
    s.on_clock(d)
    assert len(orders) == 2 and s.remaining == 93
    with pytest.raises(ValueError):
        Twap("M", "bid", 1, 299)


def test_limit_and_later_price_drop_keep_children_above_minimum():
    orders = []
    d = NS(ts_ns=0, depth=lambda m: ([(900000, 1)], [(900010, 1)]),
           decimals=lambda m: (1, 5), states={}, updated=("BTC",), open={},
           submit=lambda *args, **kw: orders.append(args) or len(orders))
    s = Twap("BTC", "bid", 115, 300, limit=800000)
    s.start(d)
    assert orders == [("BTC", "bid", 800000, 14, "ioc")]
    d.states[1] = NS(filled=14)
    d.depth = lambda m: ([(600000, 1)], [(600010, 1)])
    d.ts_ns = 45 * 10**9
    s.on_clock(d)
    assert len(orders) == 1
    d.ts_ns *= 2
    s.on_clock(d)
    assert len(orders) == 2 and orders[-1][3] == 29
