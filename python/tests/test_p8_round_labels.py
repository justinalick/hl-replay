"""Portfolio labels must be valid native strings before replacement hooks run."""

import hyperghost as hg
import pytest

from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("field", ["side", "tif"])
def test_array_label_cannot_cancel_resting_order(field):
    np = pytest.importorskip("numpy")

    class Replace:
        old = None

        def before_submit(self, desk, request):
            if self.old is not None:
                desk.cancel(self.old)

    hook = Replace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[hook])
    assert desk.step()
    hook.old = desk.submit("BTC", "bid", 800_000, 100)
    assert desk.step() and desk.states[hook.old].status == "resting"
    labels = {"side": "bid", "tif": "alo"}
    labels[field] = np.array([labels[field]])
    with pytest.raises(TypeError):
        desk.submit("BTC", price=800_000, lots=200, **labels)
    assert desk.step() and desk.states[hook.old].status == "resting"

    labels[field] = labels[field][0]
    replacement = desk.submit("BTC", price=800_000, lots=200, **labels)
    assert desk.step() and desk.states[hook.old].status == "canceled"
    assert desk.states[replacement].status == "resting"
