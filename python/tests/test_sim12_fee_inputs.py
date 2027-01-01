"""Record the numeric rates converted before starting the strategy."""
import hyperghost as hg
import pytest


class Rate:
    def __init__(self, value):
        self.value = value

    def __float__(self):
        return self.value


@pytest.mark.parametrize("segmented", [False, True])
def test_fill_evidence_uses_the_actual_fee_and_rank_inputs(segmented):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    maker, taker, hype = Rate(-0.0001), Rate(0.002), Rate(25.0)

    class Cross(hg.Strategy):
        def on_start(self, ctx):
            maker.value, taker.value, hype.value = 0.01, 0.001, 30.0
            ctx.submit("bid", 9999, 1, "ioc")

    run = replay.simulate if not segmented else lambda s, **kw: hg.simulate_segments([replay], s, **kw)
    result = run(Cross(), maker_fee=maker, taker_fee=taker, hype_px=hype, risk=True)
    options = result.assumptions["options"]
    assert result.pnl["taker_notional"] > 0
    assert result.pnl["fees"] == pytest.approx(result.pnl["taker_notional"] * options["taker_fee"])
    assert options["maker_fee"] == -0.0001
    assert result.assumptions["priority"]["hype_px"] == 25.0
    for key in ("maker_fee", "taker_fee", "hype_px", "alo_rate_bps", "taker_rate_bps"):
        with pytest.raises(TypeError, match=key):
            run(Cross(), **{key: True})
