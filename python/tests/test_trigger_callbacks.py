import pytest

import hyperghost as hg
from hyperghost.conditional import Trigger, Triggers
from hyperghost.portfolio import Portfolio
from hyperghost.reference_tape import ReferenceTape, Update


def armed_desk(hook):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    times = next(replay.blocks())["ts_ns"].unique().sort()
    tape = ReferenceTape(
        [
            Update(times[1], times[1], "BTC", "mark", 910000),
            Update(times[2], times[2], "BTC", "mark", 890000),
        ]
    )
    triggers = Triggers(tape, 10**9)
    hook.triggers = triggers
    desk = Portfolio([replay], hooks=[tape, triggers, hook])
    assert desk.step()
    entry = triggers.arm(desk, Trigger("BTC", "bid", "stop", 910000, 100, group="g"))
    other = triggers.arm(desk, Trigger("BTC", "bid", "take", 890000, 100, group="g"))
    return desk, triggers, entry, other


def test_cancel_all_waiting_from_submit_does_not_cancel_the_firing_trigger():
    class CancelWaiting:
        def on_submit(self, desk, key):
            for i in list(self.triggers.waiting):
                self.triggers.cancel(i)

    desk, triggers, entry, other = armed_desk(CancelWaiting())
    assert desk.step()
    assert triggers.results[entry] in desk.open
    assert triggers.results[other] == "canceled"
    assert not triggers.waiting and not triggers.activation


def test_exit_armed_on_submit_survives_the_entry_group_crossing():
    class ArmExit:
        def on_submit(self, desk, key):
            if desk.orders[key].side == "bid":
                self.exit = self.triggers.arm(
                    desk,
                    Trigger("BTC", "ask", "stop", 890000, 100, group="g", parent=key),
                )

    hook = ArmExit()
    desk, triggers, entry, other = armed_desk(hook)
    assert desk.step()
    assert triggers.results[other] == "canceled"
    assert hook.exit in triggers.waiting
    assert desk.step()
    assert desk.states[triggers.results[entry]].status == "filled"
    assert desk.orders[triggers.results[hook.exit]].side == "ask"


def test_failed_submission_callback_stops_the_desk_after_the_order_is_placed():
    class BrokenCallback:
        def on_submit(self, desk, key):
            self.key = key
            raise RuntimeError("submission callback failed")

    hook = BrokenCallback()
    desk, triggers, entry, other = armed_desk(hook)
    with pytest.raises(RuntimeError, match="submission callback failed"):
        desk.step()
    assert desk.stopped and hook.key in desk.open
    assert not triggers.waiting and not triggers.activation
    assert triggers.results == {other: "canceled"}
    with pytest.raises(RuntimeError, match="stopped"):
        desk.step()
