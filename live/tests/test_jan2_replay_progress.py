"""Tied quotes can legitimately repeat. Evidence behind them cannot go back."""

from dataclasses import replace
from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Intent, Replay, State


@pytest.mark.parametrize("change", [{"received_ns": 99}, {"verified": 6}, {}])
def test_replay_requires_monotonic_receipt_and_verification(change):
    first = Frame("SOL", 1, 8, 90, 100, 1, 1000000, 1010000, 7)
    frames = iter([first, replace(first, height=10, **change)])
    seen = []
    submitted = []

    def decide(frame, state):
        seen.append(frame.height)
        if frame.height == 8:
            return ()
        return (Intent("0x" + "a" * 32, 100, frame.bid, 101, "mm"),)

    ctx = SimpleNamespace(
        best_bid=100, best_ask=101, ts_ns=90,
        submit=lambda *args: submitted.append(args),
    )
    replay = Replay(
        SimpleNamespace(decide=decide),
        lambda ctx: (next(frames), State(0, (), 1)),
        2,
    )
    replay.on_block(ctx)
    if change:
        with pytest.raises(ValueError, match="replay frame"):
            replay.on_block(ctx)
        assert seen == [8]
        assert len(replay.trace) == 1
        assert not submitted and not replay.ids
    else:
        replay.on_block(ctx)
        assert seen == [8, 10]
        assert submitted == [("bid", 100, 1, "alo")]
