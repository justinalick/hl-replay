import pytest

import hyperghost as hg
from hyperghost.portfolio import Portfolio, Refused


def desk(*hooks):
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=hooks)
    assert p.step()
    return p


@pytest.mark.parametrize("fail", [True, False])
def test_cancel_during_admission_cannot_bypass_a_stopped_desk(fail):
    class Replace:
        def before_submit(self, p, request):
            if request.owner == "replacement":
                try:
                    p.cancel(self.prior)
                except ValueError:
                    # A stale key would be harmless. A failed callback
                    # after the cancel was sent has stopped the desk.
                    pass

        def on_cancel(self, p, key):
            if fail:
                raise ValueError("accounting failed")

    hook = Replace()
    p = desk(hook)
    hook.prior = p.submit("BTC", "bid", 800_000, 100)
    if fail:
        with pytest.raises(RuntimeError, match="stopped"):
            p.submit("BTC", "bid", 810_000, 100, owner="replacement")
        assert p.stopped and list(p.orders) == [hook.prior]
    else:
        p.submit("BTC", "bid", 810_000, 100, owner="replacement")
        assert not p.stopped and len(p.orders) == 2


@pytest.mark.parametrize("fatal", [True, False])
def test_clock_hook_can_handle_a_refusal_but_cannot_resume_a_stopped_cut(fatal):
    calls = []

    class Strategy:
        def on_clock(self, p):
            try:
                p.submit("BTC", "bid", 800_000, 100)
            except (Refused, RuntimeError):
                pass

        def before_submit(self, p, request):
            if not fatal:
                raise Refused("insufficient margin")

        def on_submit(self, p, key):
            raise RuntimeError("post-submit accounting failed")

    class Later:
        def on_clock(self, p):
            calls.append(p.ts_ns)

    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Strategy(), Later()])
    if fatal:
        with pytest.raises(RuntimeError, match="stopped"):
            p.step()
        assert p.stopped and len(p.orders) == 1 and not calls
    else:
        assert p.step() and not p.stopped
        assert calls == [p.ts_ns] and not p.orders
