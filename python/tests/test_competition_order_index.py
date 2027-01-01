import hyperghost as hg
from hyperghost.competition import Competition, Quote
from hyperghost.portfolio import Portfolio


def test_open_orders_are_partitioned_once_in_dispatch_order():
    class CountedOrders(dict):
        rows = 0

        def get(self, key, default=None):
            self.rows += 1
            return super().get(key, default)

        def items(self):
            for item in super().items():
                self.rows += 1
                yield item

    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    first = desk.ts_ns
    players = [str(i) for i in range(20)]
    seen = {}

    def strategy(name):
        def play(view):
            if view.ts_ns == first:
                return [Quote("BTC", "bid", price, 100) for price in (500_000, 510_000)]
            seen[name] = tuple(k for k, _, _ in view.orders)
            return []

        return play

    desk.submit("BTC", "bid", 500_000, 100, owner=players[0])
    game = Competition({name: strategy(name) for name in players})
    game(desk)
    expected = {p: tuple(key for _, owner, _, key in game.results if owner == p) for p in players}
    assert desk.step()
    desk.open = CountedOrders(desk.open)
    game(desk)
    assert seen == expected
    assert list(seen) == players[1:] + players[:1]
    assert desk.open.rows <= len(desk.open)


def test_intervention_before_view_removes_withdrawn_orders():
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    assert desk.step()
    start = desk.ts_ns
    seen = []

    def intervene(view):
        if view.ts_ns != start:
            desk.withdraw_all("BTC")
        return []

    def player(view):
        if view.ts_ns == start:
            return [Quote("BTC", "bid", 500_000, 100)]
        seen.append(view.orders)
        return []

    game = Competition({"a": intervene, "b": player}, rotate=False)
    game(desk)
    assert desk.step() and desk.open
    game(desk)
    assert not desk.open
    assert seen == [()]
