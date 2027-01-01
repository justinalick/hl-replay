from copy import deepcopy

import hyperghost as hg
import pytest
from hyperghost.competition import Cancel, Competition, Quote
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("foreign_owner", ["a", "rival"])
def test_fork_during_intent_collection_cannot_inherit_later_orders(foreign_owner):
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    decisions = []
    branches = []

    def player(view):
        decisions.append(view.ts_ns)
        if view.orders:
            return [Cancel(view.orders[0][0])]
        return [Quote("BTC", "bid", 500_000, 100)]

    def scenario(view):
        # The first player's intent is known, but no order exists yet.
        branches.append(desk.fork())
        return []

    game = Competition({"a": player, "rival": scenario})
    game(desk)
    early = branches[0]
    foreign = early.submit("BTC", "bid", 500_000, 100, owner=foreign_owner)
    own = game.results[0][-1]
    assert foreign == own
    assert early.step()
    with pytest.raises(ValueError, match="another portfolio"):
        deepcopy(game)(early)
    assert decisions == [desk.ts_ns]
    assert early.step() and foreign in early.open

    # A fork taken after dispatch really does carry the claim.
    late = desk.fork()
    assert late.step()
    deepcopy(game)(late)
    assert late.step() and late.states[own].status == "canceled"


@pytest.mark.parametrize("fail", [False, True])
def test_earlier_round_cannot_authorize_an_incomplete_copy(fail):
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    active = []
    branches = []

    def player(view):
        if not view.orders:
            return [Quote("BTC", "bid", 500_000, 100)]
        if not branches:
            branches.append(desk.fork())
            active.append(deepcopy(game))
            if fail:
                raise ValueError("invalid intent")
        return []

    game = Competition({"a": player})
    game(desk)
    previous = desk.fork()
    assert desk.step()
    if fail:
        with pytest.raises(ValueError, match="invalid intent"):
            game(desk)
    else:
        game(desk)

    assert previous.step() and previous.step()
    assert branches[0].step()
    for early in (previous, branches[0]):
        for partial in (active[0], deepcopy(game)):
            with pytest.raises(ValueError, match="another portfolio"):
                deepcopy(partial)(early)

    # The previous round's order remains on the actual resulting desk.
    late = desk.fork()
    assert desk.step() and late.step()
    with pytest.raises(ValueError, match="another portfolio"):
        active[0](desk)
    deepcopy(game)(late)
    game(desk)
