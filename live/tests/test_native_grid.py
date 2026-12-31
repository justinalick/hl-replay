from types import SimpleNamespace

import pytest

from hg_live.strategy import Replay, State, from_poll, units


def test_small_native_quotes_survive_poll_and_replay():
    poll = dict(
        health=dict(serving=True, verified_at=7),
        reset=False,
        block=8,
        block_time_ns=70,
        markets={"SMALL": {"l2": [("bid", 0.000009, 1, 1), ("ask", 0.00001, 1, 1)]}},
    )
    frame = from_poll(poll, "SMALL", 0, 1, 1, 80, 7)
    assert (frame.bid, frame.ask) == (9, 10)
    policy = SimpleNamespace(decide=lambda f, s: ())
    replay = Replay(policy, lambda ctx: (frame, State(0, (), 1)), 0)
    replay.on_block(SimpleNamespace(best_bid=9e-6, best_ask=1e-5, ts_ns=70))
    assert replay.trace[0][0] == frame
    with pytest.raises(ValueError):
        units("1e-5", 6)
    with pytest.raises(ValueError):
        units(9.1e-6, 6)
