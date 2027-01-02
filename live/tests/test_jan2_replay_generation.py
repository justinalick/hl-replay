"""One simulation cannot carry orders into a different rehearsal generation."""

from dataclasses import replace
from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Intent, Replay, State, units


@pytest.fixture(scope="module")
def node():
    hg = pytest.importorskip("hyperghost")
    return hg.NodeReplay(**hg.node_fixture_paths())


@pytest.mark.parametrize("change", [{"market": "ETH"}, {"revision": 2}, {"epoch": 2}])
def test_generation_change_cannot_cancel_previous_order(node, change):
    client = "0x" + "a" * 32
    seen = []
    start = 1

    def observe(ctx):
        f = Frame(
            "SOL", 1, ctx.block + 1, ctx.ts_ns, ctx.ts_ns, 1,
            units(ctx.best_bid, 4), units(ctx.best_ask, 4), 0,
        )
        if ctx.block >= start:
            f = replace(f, **change)
        return f, State(0, (client,) if ctx.open else (), ctx.block)

    def decide(frame, state):
        seen.append(frame.height)
        if frame.height == 1:
            return (Intent(client, 100, 500000, frame.received_ns + 1, "mm"),)
        if frame.height == 2:
            assert state.working == (client,)
            return (Intent(client, 0, 0, frame.received_ns + 1, "mm", "cancel"),)
        return ()

    replay = Replay(SimpleNamespace(decide=decide), observe, 2)
    with pytest.raises(ValueError, match="replay frame"):
        node.simulate(replay, latency=1)
    assert seen == [1]
    assert len(replay.trace) == 1
    # Fresh simulation starts a new generation with its own client map.
    start = 0
    result = node.simulate(replay, latency=1)
    assert result.orders["status"].to_list() == ["canceled"]
