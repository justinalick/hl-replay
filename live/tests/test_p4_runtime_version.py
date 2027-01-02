"""A newer quote must not roll back the account observed by the policy."""

from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Intent, Replay, State, units


@pytest.mark.parametrize("next_version", [6, float("nan"), True, 7, 8])
def test_replay_account_version_progress(next_version):
    hg = pytest.importorskip("hyperghost")
    node = hg.NodeReplay(**hg.node_fixture_paths())
    seen = []
    initial = State(100, (), 7)

    def observe(ctx):
        frame = Frame(
            "SOL", 1, ctx.block + 1, ctx.ts_ns, ctx.ts_ns, 1,
            units(ctx.best_bid, 4), units(ctx.best_ask, 4), 0,
        )
        if not ctx.block:
            return frame, initial
        return frame, State(100 if next_version == 7 else 0, (), next_version)

    def decide(frame, state):
        seen.append(state.version)
        if frame.height != 2 or state.position:
            return ()
        return (Intent("0x" + "a" * 32, 100, 500000, frame.received_ns + 1, "mm"),)

    replay = Replay(SimpleNamespace(decide=decide), observe, 2)
    if next_version not in (7, 8):
        with pytest.raises(ValueError, match="replay account"):
            node.simulate(replay, latency=1)
        assert seen == [7]
        assert len(replay.trace) == 1 and not replay.ids
        return
    result = node.simulate(replay, latency=1)
    assert seen[:2] == [7, next_version]
    assert len(result.orders) == int(next_version == 8)
