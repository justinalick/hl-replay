"""Do not label a one-block result with a longer requested horizon."""
import pytest
import hyperghost as hg
from hyperghost import kit


@pytest.mark.parametrize("value", [True, 1.9, "2"])
def test_duration_is_a_block_count_in_both_entry_points(value):
    config = dict(strategy="join_touch", grid={"size": [0.3]}, horizon_blocks=value,
                  train=[{"fixture": "SOL"}], test=[{"fixture": "xyz:GOLD"}])
    with pytest.raises(ValueError, match="horizon_blocks"):
        kit.sweep(config, workers=1)
    with pytest.raises(ValueError, match="horizon_blocks"):
        kit.decompose(None, None, horizon_blocks=value)


def test_whole_block_count_is_preserved():
    r = hg.NodeReplay(**hg.node_fixture_paths())
    sim = r.simulate(kit.JoinTouch(0.3))
    assert kit.decompose(r, sim, horizon_blocks=2)["horizon_blocks"] == 2
