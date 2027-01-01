from copy import deepcopy

import hyperghost as hg
import pytest
from hyperghost.competition import Competition, Quote
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("fork", [False, True])
def test_interrupted_round_only_retains_fills_for_unvisited_players(fork):
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    start = desk.ts_ns
    views = {"early": [], "late": []}

    def trader(name):
        def play(view):
            views[name].append(view)
            if view.ts_ns == start:
                return [Quote("BTC", "bid", 2_000_000, 100, "ioc")]
            return []
        return play

    def interrupt(view):
        if view.ts_ns == failure:
            raise ValueError("interrupted")
        return []

    failure = None
    game = Competition(
        {"early": trader("early"), "middle": interrupt, "late": trader("late")},
        rotate=False,
    )
    game(desk)
    assert desk.step()
    failure = desk.ts_ns
    with pytest.raises(ValueError, match="interrupted"):
        game(desk)
    assert not desk.stopped
    assert len(views["late"]) == 1
    assert sum(f.signed for f in views["early"][-1].fills) == 100

    if fork:
        desk, game = desk.fork(), deepcopy(game)
    assert desk.step()
    game(desk)
    assert not views["early"][-1].fills
    assert sum(f.signed for f in views["late"][-1].fills) == 100
    assert desk.step()
    game(desk)
    for calls in views.values():
        assert not calls[-1].fills
        assert calls[-1].positions == (("BTC", 100),)
