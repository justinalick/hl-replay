import pytest

import hyperghost as hg


def test_fixed_width_rates_match_python_scalars():
    np = pytest.importorskip("numpy")
    for rate in (np.uint16(7), np.int16(7), np.uint8(1), np.float16(0.4), np.float32(0.12345)):
        assert hg._rate_units("rate", rate) == hg._rate_units("rate", rate.item())


def test_crossing_ioc_pays_the_requested_rate():
    np = pytest.importorskip("numpy")
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class Cross(hg.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", 9999, 1, "ioc")

    expected = replay.simulate(Cross(), taker_rate_bps=7)
    actual = replay.simulate(Cross(), taker_rate_bps=np.uint16(7))
    assert expected.taker_priority_fees > 0
    assert expected.taker_priority_fees == actual.taker_priority_fees
    assert actual.assumptions["priority"]["own_taker_rate_units"] == 70000
