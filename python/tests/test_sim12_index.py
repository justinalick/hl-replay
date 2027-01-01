"""Use the same integer for reporting and running delays."""
import hyperghost as hg
import pytest


class Blocks:
    def __index__(self):
        return 2

    def __int__(self):
        return 77


@pytest.mark.parametrize("segmented", [False, True])
def test_block_count_and_seed_use_execution_values(segmented):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class Rest(hg.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", 2000, 1)

    run = replay.simulate if not segmented else lambda s, **kw: hg.simulate_segments([replay], s, **kw)
    result = run(Rest(), latency=Blocks())
    assert result.assumptions["options"]["latency"] == 2
    assert result.orders.equals(run(Rest(), latency=2).orders)
    delays = hg.Delays([(0, "alo", 1), (10, "alo", 3)], cancel=2, taker=2)
    sampled = run(Rest(), latency=delays, seed=Blocks())
    assert sampled.assumptions["options"]["delays"]["seed"] == 2
    assert sampled.orders.equals(run(Rest(), latency=delays, seed=2).orders)
    for key in ("latency", "seed"):
        with pytest.raises(TypeError, match=key):
            run(Rest(), **{key: True})
