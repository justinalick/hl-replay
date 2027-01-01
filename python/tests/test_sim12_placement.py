"""The ALO and IOC priority caps agree across replay modes."""
from pathlib import Path

import hyperghost as hg
import pytest


def test_placement_rate_cap_precedes_callbacks():
    fx = hg.node_fixture_paths("xyz:GOLD")
    replay = hg.NodeReplay(**fx)
    replica = Path(fx["diffs"].replace("_node_raw_book_diffs", "_replica_cmds"))
    rates = hg.read_replica(replica, 110003)

    class Bid(hg.Strategy):
        calls = 0

        def on_start(self, ctx):
            self.calls += 1
            ctx.submit("bid", 2000, 1)

    for run in (replay.simulate, lambda s, **kw: hg.simulate_segments([replay], s, **kw)):
        strategy = Bid()
        for field in ("alo_rate_bps", "taker_rate_bps"):
            with pytest.raises(ValueError, match="100%"):
                run(strategy, alo_rates=rates, **{field: 10000.0001})
        assert strategy.calls == 0
        sim = run(strategy, alo_rates=rates, alo_rate_bps=10000, risk=True)
        assert sim.alo_priority_fees == sim.pnl["fees"] == 2000
        assert sim.risk["final_net"] == -2000
