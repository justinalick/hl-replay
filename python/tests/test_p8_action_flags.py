"""A signal flag is neither an order price nor a size."""

import pytest

import hyperghost as hg


def test_order_flags_leave_no_pending_actions():
    np = pytest.importorskip("numpy")

    class Signals(hg.Strategy):
        def on_start(self, ctx):
            first = ctx.submit("bid", np.float64(100), np.int64(1))
            for flag in (True, np.bool_(True), np.array(True)):
                with pytest.raises(TypeError, match="bool"):
                    ctx.cancel(flag)
                with pytest.raises(TypeError, match="bool"):
                    ctx.modify(flag, 100, 1)
                for price, size in ((flag, 1), (100, flag)):
                    with pytest.raises(TypeError, match="bool"):
                        ctx.submit("bid", price, size)
                    with pytest.raises(TypeError, match="bool"):
                        ctx.modify(first, price, size)
            assert ctx.modify(np.int64(first), 101, 1) == first + 1

    result = hg.OxfordReplay(*hg.fixture_paths()).simulate(Signals())
    assert result.orders.height == 2
