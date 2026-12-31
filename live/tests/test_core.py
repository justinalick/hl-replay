"""Exercise the installed Hyperghost core, when installed."""

import pytest

from hg_live.strategy import Frame, Intent, Replay, State, decide, units


def test_node_replay_parity():
    hg = pytest.importorskip("hyperghost")

    class Policy:
        def decide(self, f, s):
            if f.height == 1:
                return (
                    Intent("0x" + "a" * 32, 100, f.bid, f.received_ns + 1, "maker"),
                )
            return ()

    def observe(ctx):
        return Frame(
            "SOL",
            1,
            ctx.block + 1,
            ctx.ts_ns,
            ctx.ts_ns,
            1,
            units(ctx.best_bid, 4),
            units(ctx.best_ask, 4),
            0,
        ), State(0, (), ctx.block)

    r = hg.NodeReplay(**hg.node_fixture_paths())
    replay = Replay(Policy(), observe, 2)
    result = r.simulate(replay, latency=1, risk=True)
    assert len(replay.trace) == result.risk["blocks"] > 0 and len(result.orders) == 1
    assert all(a == decide(Policy(), f, s) for f, s, a in replay.trace)
