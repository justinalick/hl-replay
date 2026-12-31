from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Replay, State


@pytest.mark.parametrize("exchange_ns", [69, 71])
def test_matching_quotes_cannot_disguise_a_different_replay_cut(exchange_ns):
    class Policy:
        def decide(self, frame, state):
            pytest.fail("decision consumed a different exchange timestamp")

    current = SimpleNamespace(best_bid=100, best_ask=101, ts_ns=70)
    observed = Frame("SOL", 1, 8, exchange_ns, 80, 1, 1000000, 1010000, 7)
    replay = Replay(Policy(), lambda ctx: (observed, State(0, (), 1)), 2)
    with pytest.raises(ValueError, match="wrong replay frame"):
        replay.on_block(current)
    assert not replay.trace
