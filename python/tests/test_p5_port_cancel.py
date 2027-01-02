import hyperghost as hg
import pytest

from hyperghost.portfolio import Key, Portfolio


@pytest.mark.parametrize("kind", ["flag", "numpy_flag", "integer", "numpy_integer"])
def test_flags_cannot_cancel_portfolio_orders(kind):
    seen = []

    class Track:
        def on_cancel(self, desk, key):
            seen.append(key)

    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Track()])
    assert desk.step()
    keys = [desk.submit("BTC", "bid", 800_000, 100) for _ in range(2)]
    assert desk.step() and [key.id for key in keys] == [0, 1]
    if kind.startswith("numpy"):
        np = pytest.importorskip("numpy")
        scalar = np.bool_ if kind.endswith("flag") else np.int64
    else:
        scalar = bool if kind == "flag" else int
    for key in keys:
        request = Key("BTC", scalar(key.id))
        if kind.endswith("flag"):
            with pytest.raises(TypeError, match="bool"):
                desk.cancel(request)
        else:
            desk.cancel(request)
    assert desk.step()
    if kind.endswith("flag"):
        assert not seen and all(desk.states[k].status == "resting" for k in keys)
    else:
        assert seen == keys and all(desk.states[k].status == "canceled" for k in keys)
