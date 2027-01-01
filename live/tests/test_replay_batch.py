from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.strategy import Frame, Intent, Replay, State


def order(client, lots, price):
    return Intent("0x" + client * 32, lots, price, 100, "maker")


@pytest.mark.parametrize("lots,price", [
    (9_000_000_000_000_000, 1000000),
    (10, 9_000_000_000_000_000),
    (7_200_000_000_000_004, 1000000),
])
def test_late_unrepresentable_order_does_not_stage_a_batch(lots, price):
    actions = (order("a", 10, 1000000), order("b", lots, price))
    assert len(Instrument("SOL", 2, 2, 1).batch(actions)["orders"]) == 2
    frame = Frame("SOL", 1, 8, 70, 80, 1, 1000000, 1010000, 7)
    replay = Replay(SimpleNamespace(decide=lambda f, s: actions),
                    lambda ctx: (frame, State(0, (), 1)), 2)
    calls = []
    ctx = SimpleNamespace(
        best_bid=100, best_ask=101, ts_ns=70, submit=lambda *args: calls.append(args)
    )
    with pytest.raises(ValueError, match="replay units"):
        replay.on_block(ctx)
    assert not calls and not replay.ids


@pytest.mark.parametrize(
    "last,reason",
    [
        (order("b", 9, 1000000), "minimum perp notional"),
        (order("b", -10, 1000010), "price precision"),
        (Intent("0x" + "b" * 32, 0, 0, 100, "maker", "cancel"), "minimum perp notional"),
        (order("b", -10, 1000000), None),
    ],
)
def test_replay_checks_the_entire_rehearsal_batch_before_submission(last, reason):
    actions = (order("a", 10, 1000000), last)
    instrument = Instrument("SOL", 2, 2, 1)
    frame = Frame("SOL", 1, 8, 70, 80, 1, 1000000, 1010000, 7)
    policy = SimpleNamespace(decide=lambda f, s: actions)
    replay = Replay(policy, lambda ctx: (frame, State(0, (), 1)), 2)
    calls = []
    ctx = SimpleNamespace(
        best_bid=100, best_ask=101, ts_ns=70, submit=lambda *args: calls.append(args)
    )
    if reason:
        with pytest.raises(ValueError, match=reason):
            instrument.batch(actions)
        with pytest.raises(ValueError, match=reason):
            replay.on_block(ctx)
        assert not calls and not replay.ids
    else:
        assert len(instrument.batch(actions)["orders"]) == 2
        replay.on_block(ctx)
        assert calls == [("bid", 100, 0.1, "alo"), ("ask", 100, 0.1, "alo")]
