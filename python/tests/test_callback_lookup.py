"""A descriptor may produce a different callable at every lookup."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("segmented", [True, False])
def test_each_callback_is_looked_up_once(segmented):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class Strategy:
        reads = calls = 0

        @property
        def on_block(self):
            self.reads += 1
            expected = self.reads

            def call(ctx):
                self.calls += 1
                assert self.calls == expected

            return call

    strategy = Strategy()
    if segmented:
        result = hg.simulate_segments([replay], strategy)
    else:
        result = replay.simulate(strategy)
    assert result.blocks == strategy.calls == strategy.reads > 0
