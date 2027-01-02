import pytest

from hyperghost.hedged_ledger import Ledger


BTC = ("X", "USD", "BTC")
SOL = ("Y", "USD", "SOL")


def test_price_callback_cannot_put_a_future_close_in_an_earlier_snapshot():
    ledger = Ledger("USD", {("A", "EUR"): 0})
    ledger.trade("open", 1, BTC, 1, 100)

    class Rates(dict):
        def get(self, currency):
            ledger.trade("close", 3, BTC, -1, 110)
            return 1

    with pytest.raises(ValueError, match="snapshot"):
        ledger.snapshot(2, {BTC: 101}, Rates())
    assert not ledger.series
    assert ledger.snapshot(2, {BTC: 101}, {"EUR": 1}).equity == 1
    assert ledger.trade("close", 3, BTC, -1, 110)
    assert ledger.snapshot(3, {}, {"EUR": 1}).equity == 10


@pytest.mark.parametrize("target", [BTC, SOL])
def test_mark_callback_cannot_change_the_current_or_an_already_valued_position(target):
    ledger = Ledger("USD", {})
    ledger.trade("btc", 1, BTC, 1, 100)
    ledger.trade("sol", 1, SOL, 1, 50)

    class Marks(dict):
        def get(self, instrument):
            if instrument == SOL:
                ledger.trade("close", 2, target, -1, self[target])
            return super().get(instrument)

    prices = Marks({BTC: 101, SOL: 52})
    with pytest.raises(ValueError, match="snapshot"):
        ledger.snapshot(2, prices, {})
    assert not ledger.series
    assert ledger.trade("close", 2, target, -1, prices[target])
    assert ledger.snapshot(2, dict(prices), {}).equity == 3


def test_later_account_close_and_exact_duplicate_during_snapshot_are_allowed():
    ledger = Ledger("USD", {})
    ledger.trade("btc", 1, BTC, 1, 100)
    ledger.trade("sol", 1, SOL, 1, 50)

    class Marks(dict):
        def get(self, instrument):
            assert not ledger.trade("btc", 1, BTC, 1, 100)
            assert ledger.trade("close", 2, SOL, -1, 52)
            return 101

    point = ledger.snapshot(2, Marks(), {})
    assert point.equity == 3
    assert point.accounts[SOL[:2]]["positions"] == {}


def test_nested_snapshot_cannot_publish_a_point_out_of_order():
    ledger = Ledger("USD", {})
    ledger.trade("btc", 1, BTC, 1, 100)

    class Marks(dict):
        def get(self, instrument):
            ledger.snapshot(3, {BTC: 110}, {})
            return 101

    with pytest.raises(ValueError, match="snapshot"):
        ledger.snapshot(2, Marks(), {})
    assert not ledger.series
    assert ledger.snapshot(2, {BTC: 101}, {}).equity == 1


@pytest.mark.parametrize("new_key", ["account", "position"])
def test_callbacks_cannot_invalidate_live_iterators_after_posting_cash(new_key):
    ledger = Ledger("USD", {SOL[:2]: 0})
    ledger.trade("btc", 1, BTC, 1, 100)

    def post():
        if new_key == "account":
            return ledger.transfer("move", 2, "X", "Z", "USD", 1)
        return ledger.trade("buy", 2, SOL, 1, 50)

    class Marks(dict):
        def get(self, instrument):
            post()
            return 101

    with pytest.raises(ValueError, match="snapshot"):
        ledger.snapshot(2, Marks(), {})
    assert not ledger.series
    assert post()
    assert ledger.snapshot(2, {BTC: 101, SOL: 52}, {}).equity == (
        1 if new_key == "account" else 3
    )
