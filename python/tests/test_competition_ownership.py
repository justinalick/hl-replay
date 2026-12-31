import pytest
import hyperghost as hg
from hyperghost.competition import Cancel, Competition, Quote
from hyperghost.portfolio import Portfolio
from hyperghost.twap import Twap


def test_twap_child_and_fill_do_not_belong_to_same_named_player():
    twap = Twap("BTC", "bid", 1000, 300)
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[twap])
    assert desk.step()
    twap.start(desk)
    child = twap.children[0]
    assert child in desk.open
    views = []
    game = Competition({"twap": lambda view: views.append(view) or []})
    game(desk)
    assert not views[-1].orders
    with pytest.raises(ValueError, match="foreign"):
        Competition({"twap": lambda view: [Cancel(child)]})(desk)
    assert desk.step() and desk.new_fills
    game(desk)
    assert not views[-1].fills and not views[-1].positions


def test_only_keys_issued_by_this_competition_can_be_canceled():
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    other = desk.submit("BTC", "bid", 500000, 100, owner="a")

    def play(view):
        if not view.orders:
            return [Quote("BTC", "bid", 500000, 100)]
        assert len(view.orders) == 1 and view.orders[0][0] != other
        return [Cancel(view.orders[0][0])]

    game = Competition({"a": play})
    game(desk)
    own = game.results[-1][-1]
    assert desk.step()
    game(desk)
    assert desk.step()
    assert desk.states[own].status == "canceled" and other in desk.open


def test_keys_cannot_be_reused_on_another_desk():
    tape = hg.OxfordReplay(*hg.fixture_paths())
    a, b = Portfolio([tape]), Portfolio([tape])
    assert a.step() and b.step() and b.step()
    game = Competition({"a": lambda view: [Quote("BTC", "bid", 500000, 100)]})
    game(a)
    assert b.submit("BTC", "bid", 500000, 100) == game.results[-1][-1]
    with pytest.raises(ValueError, match="another portfolio"):
        game(b)


@pytest.mark.parametrize("early_fork", [False, True])
def test_copied_game_cannot_cancel_a_colliding_order(early_fork):
    from copy import deepcopy

    tape = hg.OxfordReplay(*hg.fixture_paths())
    original = Portfolio([tape])
    assert original.step()
    other = original.fork() if early_fork else Portfolio([tape])
    if not early_fork:
        assert other.step()

    def player(view):
        if view.orders:
            return [Cancel(view.orders[0][0])]
        return [Quote("BTC", "bid", 500000, 100)]

    game = Competition({"a": player})
    game(original)
    foreign = other.submit("BTC", "bid", 500000, 100, owner="a")
    assert foreign == game.results[-1][-1]
    assert other.step()
    with pytest.raises(ValueError, match="another portfolio"):
        deepcopy(game)(other)
    assert other.step() and foreign in other.open
