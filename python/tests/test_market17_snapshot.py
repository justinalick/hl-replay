from decimal import Decimal

import pytest

from hyperghost.hedged_ledger import Ledger


class Positions(dict):
    visits = 0

    def items(self):
        for item in super().items():
            self.visits += 1
            yield item


def test_snapshot_visits_inventory_once_and_keeps_account_order():
    ledger = Ledger("USD", {("X", "EUR"): 10, ("Y", "USD"): 0, ("Z", "CAD"): 0})
    x = ("X", "EUR", "BTC")
    y = ("Y", "USD", "SOL")
    z = ("Z", "CAD", "BTC")
    flat = ("X", "EUR", "SOL")
    ledger.trade("y", 1, y, -2, 80)
    ledger.trade("flat", 1, flat, 1, 20)
    ledger.trade("z", 1, z, -1, 70)
    ledger.trade("x", 1, x, 3, 90)
    ledger.trade("close", 2, flat, -1, 21)
    ledger.trade("partial", 2, x, -1, 94)
    ledger.positions = Positions(ledger.positions)
    first = ledger.snapshot(2, {}, {})
    assert first.equity is None
    assert first.missing == (
        ("fx", "EUR"), ("mark", x), ("mark", y), ("fx", "CAD"), ("mark", z)
    )
    assert ledger.positions.visits == len(ledger.positions)

    final = ledger.snapshot(3, {x: 95, y: 82, z: 71}, {"EUR": 2, "CAD": "0.5"})
    assert final.accounts[x[:2]]["positions"] == {"BTC": 2}
    # X earns 1 + 4 on closes and 2 * 5 on the remaining lots.
    assert final.equity == Decimal("45.5")
    assert ledger.positions.visits == 2 * len(ledger.positions)


@pytest.mark.parametrize("source", ["fx", "marks"])
def test_custom_lookup_can_post_a_close_before_valuing_a_later_account(source):
    x = ("X", "EUR", "BTC")
    z = ("Z", "USD", "BTC")
    ledger = Ledger("USD", {x[:2]: 0, ("Y", "USD"): 0, z[:2]: 0})
    ledger.trade("x", 1, x, 1, 100)
    ledger.trade("z", 1, z, 1, 100)

    class Prices(dict):
        def get(self, key):
            if key in ("EUR", x):
                ledger.trade("close", 2, z, -1, 101)
            return super().get(key)

    marks = {x: 100, z: 101}
    fx = {"EUR": 1}
    if source == "fx":
        fx = Prices(fx)
    else:
        marks = Prices(marks)
    point = ledger.snapshot(2, marks, fx)
    assert point.equity == 1
    assert not point.accounts[z[:2]]["positions"]


def test_plain_mapping_can_contain_a_price_that_posts_a_close():
    z = ("Z", "USD", "BTC")
    ledger = Ledger("USD", {("X", "EUR"): 0, ("Y", "USD"): 0, z[:2]: 0})
    ledger.trade("z", 1, z, 1, 100)

    class Price:
        def __str__(self):
            ledger.trade("close", 2, z, -1, 101)
            return "1"

    point = ledger.snapshot(2, {z: 101}, {"EUR": Price()})
    assert point.equity == 1
    assert not point.accounts[z[:2]]["positions"]
