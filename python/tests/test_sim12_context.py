"""A boolean must never act on order zero or one."""
import hyperghost as hg
import pytest


def test_callback_rejects_boolean_order_inputs_atomically():
    class Orders(hg.Strategy):
        def on_start(self, ctx):
            assert ctx.submit("bid", 2000, 1) == 0
            assert ctx.submit("bid", 2001, 1) == 1
            for flag in (False, True):
                for f, args in (
                    (ctx.cancel, (flag,)),
                    (ctx.modify, (flag, 2002, 1)),
                    (ctx.modify, (1, flag, 1)),
                    (ctx.modify, (1, 2002, flag)),
                    (ctx.submit, ("bid", flag, 1)),
                    (ctx.submit, ("bid", 2003, flag)),
                ):
                    with pytest.raises(TypeError, match="bool"):
                        f(*args)
            assert ctx.modify(0, 2004, 1) == 2
            ctx.cancel(1)

    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    for run in (replay.simulate, lambda s: hg.simulate_segments([replay], s)):
        result = run(Orders())
        assert result.orders["replaces"].to_list() == [None, None, 0]
        assert result.orders["status"].to_list() == ["canceled", "canceled", "resting"]
