from copy import deepcopy

import hyperghost as hg
import pytest
from hyperghost.competition import Competition, Quote
from hyperghost.lifecycle import Change, Lifecycle
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("fork", [False, True])
def test_skipped_cut_delivers_only_owned_fills_once(fork):
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    start = desk.ts_ns
    views = []

    def player(view):
        views.append(view)
        return [Quote("BTC", "bid", 2_000_000, 100, "ioc")] if view.ts_ns == start else []

    game = Competition({"a": player})
    game(desk)
    key = game.results[0][-1]
    other = desk.submit("BTC", "ask", 500_000, 100, "ioc", owner="a")
    assert desk.step()
    assert desk.states[key].filled == desk.states[other].filled == 100
    assert desk.positions["BTC"] == 0
    if fork:
        desk, game = desk.fork(), deepcopy(game)
    assert desk.step() and not desk.new_fills
    game(desk)
    assert views[-1].fills == tuple(f for f in desk.fills if f.key == key)
    assert views[-1].positions == (("BTC", 100),)
    assert desk.step()
    game(desk)
    assert not views[-1].fills and views[-1].positions == (("BTC", 100),)


def test_skipped_fill_is_reported_but_settlement_still_flattens_positions():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    times = next(replay.blocks())["ts_ns"].unique().sort()
    desk = Portfolio([replay], hooks=[Lifecycle([Change(times[2], "BTC", "settle", 500_000)])])
    views = []

    def player(view):
        views.append(view)
        return [Quote("BTC", "bid", 2_000_000, 100, "ioc")] if view.ts_ns == times[0] else []

    game = Competition({"a": player})
    assert desk.step()
    game(desk)
    assert desk.step() and desk.positions["BTC"] == 100
    assert desk.step() and desk.positions["BTC"] == 0
    game(desk)
    assert views[-1].fills == tuple(desk.fills)
    assert views[-1].positions == (("BTC", 0),)
