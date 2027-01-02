from decimal import Decimal, Inexact, Rounded, localcontext
from types import SimpleNamespace

import pytest

from hyperghost.hedged_ledger import Ledger, from_simulation, summary


SOL = ("X", "USD", "SOL")


@pytest.mark.parametrize("precision", [4, 28])
def test_partial_close_and_small_charges_survive_a_round_trip(precision):
    ledger = Ledger("USD", {SOL[:2]: 1000})
    ledger.snapshot(0, {}, {})
    with localcontext() as context:
        context.prec = precision
        ledger.trade("open", 1, SOL, "10.001", 125, fee=1)
        ledger.trade("resize", 2, SOL, -10, 125, fee="0.0001", priority="0.01")
        point = ledger.snapshot(2, {SOL: 125}, {})
        ledger.trade("close", 3, SOL, "-0.001", 125)
        flat = ledger.snapshot(3, {}, {})
        report = summary(ledger.series)
        assert context.prec == precision
    assert point.accounts[SOL[:2]]["positions"] == {"SOL": Decimal("0.001")}
    assert flat.missing == ()
    assert point.equity == flat.equity == Decimal("998.9899")
    assert report["net"] == sum(report["bridge"].values()) == Decimal("-1.0101")
    assert report["drawdown"] == Decimal("1.0101")


def test_exact_journal_retries_and_conflicts_across_contexts():
    ledger = Ledger("USD", {})
    with localcontext() as context:
        context.prec = 4
        assert ledger.trade("buy", 1, SOL, 1, "123.45", fee="-0.12345")
        with pytest.raises(ValueError, match="conflicting"):
            ledger.trade("buy", 1, SOL, 1, "123.45", fee="-0.12344")
    assert not ledger.trade("buy", 1, SOL, 1, "123.45", fee="-0.12345")


@pytest.mark.parametrize("signal", [Inexact, Rounded])
def test_opt_in_decimal_errors_still_leave_the_posting_retryable(signal):
    ledger = Ledger("USD", {})
    ledger.funding("a", 1, SOL[:2], 1)
    with localcontext() as context:
        context.prec = 4
        context.traps[signal] = True
        with pytest.raises(signal):
            ledger.funding("b", 2, SOL[:2], "0.0001")
    assert ledger.funding("b", 2, SOL[:2], "0.0001")
    assert ledger.snapshot(2, {}, {}).equity == Decimal("1.0001")


def test_balanced_transfers_and_signed_funding_at_default_precision():
    ledger = Ledger("USD", {SOL[:2]: 10_000_000_000})
    ledger.snapshot(0, {}, {})
    ledger.transfer("move", 1, "X", "Y", "USD", "0.000000000000000001")
    ledger.funding("credit", 2, SOL[:2], "0.000000000000000002")
    ledger.funding("charge", 3, SOL[:2], "-0.000000000000000001")
    ledger.snapshot(3, {}, {})
    report = summary(ledger.series)
    assert report["bridge"]["transfer"] == 0
    assert report["net"] == report["bridge"]["funding"] == Decimal("1e-18")


def test_terminal_import_splits_priority_without_losing_small_fees():
    sim = SimpleNamespace(
        pnl=dict(position=1, cash=-100, fees="1.0003", alo_priority_fees=1,
                 taker_priority_fees="0.0001", mark=100),
        hedge_pnl={},
    )
    with localcontext() as context:
        context.prec = 4
        ledger = from_simulation(sim, {"HL": "USD"}, "SOL", "USD", {}, end_ns=1)
        report = summary(ledger.series)
    assert report["bridge"]["fees"] == Decimal("-0.0002")
    assert report["bridge"]["priority"] == Decimal("-1.0001")
    assert report["net"] == Decimal("-1.0003")


def test_price_lookup_keeps_ambient_precision_but_fx_bridge_keeps_small_terms():
    ledger = Ledger("USD", {("X", "EUR"): 1000})
    ledger.snapshot(0, {}, {"EUR": 1})
    ledger.convert("fx", 1, "X", "EUR", "USD", "10.001", "10.002")

    class Rates(dict):
        def get(self, currency):
            # The adapter can do its own arithmetic before returning a price.
            assert Decimal(1) / 3 == Decimal("0.3333")
            return super().get(currency)

    with localcontext() as context:
        context.prec = 4
        ledger.snapshot(1, {}, Rates(EUR="1.00001"))
        report = summary(ledger.series)
    assert report["bridge"]["fx"] == Decimal("0.01")
    assert report["bridge"]["conversion"] == Decimal("0.00089999")
    assert report["net"] == Decimal("0.01089999")
