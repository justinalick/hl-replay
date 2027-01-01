"""Validating a shared price feed should scale with the ledger's size."""

import pytest

from hyperghost import hedged_ledger


@pytest.mark.parametrize("feed", ["marks", "fx"])
def test_sparse_feed_checks_only_a_bounded_number_of_prices(monkeypatch, feed):
    ledger = hedged_ledger.Ledger("USD", {})
    marks = {}
    fx = {}
    for i in range(3):
        key = (f"V{i}", f"C{i}", "BTC")
        ledger.trade(key, 1, key, 1, 100)
        marks[key] = 101
        fx[key[1]] = 2

    unused = 1.2345
    for i in range(500):
        if feed == "marks":
            marks[("V", "USD", f"M{i}")] = unused
        else:
            fx[f"FX{i}"] = unused

    checked = 0

    def count_types(value):
        nonlocal checked
        if value is unused:
            checked += 1
        return type(value)

    monkeypatch.setattr(hedged_ledger, "type", count_types, raising=False)
    assert ledger.snapshot(1, marks, fx).equity == 6
    assert checked == 0


@pytest.mark.parametrize("feed", ["marks", "fx"])
def test_sparse_feed_still_respects_active_price_callbacks(feed):
    x, z = ("X", "EUR", "BTC"), ("Z", "USD", "BTC")
    ledger = hedged_ledger.Ledger("USD", {x[:2]: 0, ("Y", "USD"): 0, z[:2]: 0})
    ledger.trade("x", 1, x, 1, 100)
    ledger.trade("z", 1, z, 1, 100)

    class Price:
        def __str__(self):
            ledger.trade("close", 2, z, -1, 101)
            return "100" if feed == "marks" else "1"

    marks = {("V", "USD", f"M{i}"): 10 for i in range(100)}
    fx = {f"FX{i}": 2 for i in range(100)}
    marks[x] = Price() if feed == "marks" else 100
    marks[z] = 101
    fx["EUR"] = Price() if feed == "fx" else 1
    point = ledger.snapshot(2, marks, fx)
    assert point.equity == 1
    assert not point.accounts[z[:2]]["positions"]
