"""A Python request must fit the cursor before any admission hook runs."""

import pytest

import hyperghost
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("price,lots", [(1 << 63, 100), (800_000, 1 << 64)])
def test_out_of_range_request_does_not_trigger_replacement(price, lots):
    class Replace:
        old = None

        def before_submit(self, desk, request):
            if self.old is not None:
                desk.cancel(self.old)

    hook = Replace()
    desk = Portfolio([hyperghost.OxfordReplay(*hyperghost.fixture_paths())], hooks=[hook])
    assert desk.step()
    hook.old = desk.submit("BTC", "bid", 800_000, 100)
    assert desk.step() and desk.states[hook.old].status == "resting"
    with pytest.raises(OverflowError):
        desk.submit("BTC", "bid", price, lots)
    assert desk.step() and desk.states[hook.old].status == "resting"
    replacement = desk.submit("BTC", "bid", 800_000, 200)
    assert desk.step() and desk.states[hook.old].status == "canceled"
    assert desk.states[replacement].status == "resting"
