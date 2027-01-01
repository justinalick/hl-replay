"""An additive split can still assign PnL to the wrong component."""

import pytest

import hyperghost
from hyperghost import kit


def test_decompose_checks_the_source_and_clock():
    sol = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    gold = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    sim = gold.simulate(kit.PassiveThenCross("buy", 1, 4000, patience=1))
    assert sim.fills.height
    assert abs(kit.decompose(gold, sim)["check"]) < 1e-8
    with pytest.raises(ValueError, match="market"):
        kit.decompose(sol, sim)

    mids = kit._mids(gold)
    assert kit.decompose(None, sim, mids=mids) == kit.decompose(gold, sim)
    for wrong in (mids[:-1], mids + [mids[-1]]):
        with pytest.raises(ValueError, match="blocks"):
            kit.decompose(None, sim, mids=wrong)
    sim.assumptions["window"]["last_ts_ns"] += 1
    with pytest.raises(ValueError, match="window"):
        kit.decompose(gold, sim, mids=mids)
