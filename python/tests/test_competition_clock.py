import hyperghost as hg
import pytest
from hyperghost.competition import Competition, Quote
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("first", [True, False])
def test_advancing_the_shared_desk_during_intent_collection_aborts_dispatch(first):
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    start = desk.ts_ns
    seen = []

    def advance(view):
        yield Quote("BTC", "bid", 500_000, 100)
        assert desk.step()

    def observe(view):
        seen.append(view.ts_ns)
        return [Quote("BTC", "bid", 510_000, 100)]

    players = {"a": advance, "b": observe} if first else {"b": observe, "a": advance}
    game = Competition(players)
    with pytest.raises(RuntimeError, match="advanced"):
        game(desk)
    assert seen == ([] if first else [start])
    assert not game.results and not desk.orders


def test_a_strategy_can_step_a_separate_scenario():
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    start = desk.ts_ns

    def scenario(view):
        branch = desk.fork()
        assert branch.step()
        return [Quote("BTC", "bid", 500_000, 100)]

    game = Competition({"a": scenario})
    game(desk)
    assert desk.ts_ns == start and game.results[0][0] == start


def test_caught_cancel_failure_stops_intent_collection():
    class Broken:
        def on_cancel(self, desk, key):
            raise ValueError("failed to record cancel")

    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Broken()])
    assert desk.step()
    key = desk.submit("BTC", "bid", 500_000, 100)
    seen = []

    def stop(view):
        with pytest.raises(ValueError, match="failed to record"):
            desk.cancel(key)
        return []

    game = Competition({"a": stop, "b": lambda view: seen.append(view) or []})
    with pytest.raises(RuntimeError, match="stopped"):
        game(desk)
    assert desk.stopped and not seen and not game.results
