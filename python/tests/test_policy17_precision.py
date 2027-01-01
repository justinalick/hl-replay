from decimal import Decimal, Inexact, Rounded, localcontext
from pathlib import Path

import pytest

import hyperghost as hg
from hyperghost.policies import compare


def test_priority_grid_is_independent_of_decimal_context():
    paths = hg.node_fixture_paths("xyz:GOLD")
    rates = hg.read_replica(next(Path(paths["diffs"]).parent.glob("*replica*")), 110003)
    replay = hg.NodeReplay(**paths)
    args = dict(side="buy", size=0.02, limit=6000, start=20, deadline=60, rates=rates)
    expected = compare(replay, priority_bps=[1.2345], **args)
    with localcontext() as ctx:
        ctx.prec = 3
        ctx.traps[Inexact] = ctx.traps[Rounded] = True
        ctx.clear_flags()
        assert compare(replay, priority_bps=[Decimal("1.234500")], **args) == expected
        with pytest.raises(ValueError, match="invalid priority rate"):
            compare(replay, priority_bps=[Decimal("1.234501")], **args)
        assert not any(ctx.flags.values())
