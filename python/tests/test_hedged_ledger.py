from decimal import Decimal
from types import SimpleNamespace

import pytest
from hyperghost.hedged_ledger import (
    Ledger,
    break_even,
    from_simulation,
    summary,
    walk_forward,
)


def test_flat_delta_fees_funding_conversion_and_transfer():
    ledger = Ledger("USD", {("HL", "USDC"): 1000, ("X", "USDT"): 500})
    ledger.snapshot(0, {}, {"USDC": 1, "USDT": 1})
    primary = ("HL", "USDC", "SOL")
    hedge = ("X", "USDT", "SOL")
    ledger.trade("a", 1, primary, 2, 100, fee="-0.2", priority="0.3")
    ledger.trade("b", 2, hedge, -2, 100, fee="0.5")
    assert not ledger.trade("b", 2, hedge, -2, 100, fee="0.5")
    ledger.transfer("c", 3, "HL", "X", "USDC", 30)
    ledger.funding("d", 4, primary[:2], "-1")
    ledger.convert("e", 5, "X", "USDC", "USDT", 10, "9.9")
    final = ledger.snapshot(6, {primary: 110, hedge: 110}, {"USDC": 1, "USDT": "0.98"})
    # 1000 + 20 - .1 - 30 - 1 + 30 - 10 + (500 - 20 - .5 + 9.9)*.98
    assert final.equity == Decimal("1488.512")
    result = summary(ledger.series)
    assert result["net"] == sum(result["bridge"].values()) == Decimal("-11.488")
    assert result["bridge"]["transfer"] == 0 and result["bridge"]["fx"] == -10
    assert result["drawdown"] == Decimal("11.488")
    with pytest.raises(ValueError):
        ledger.trade("a", 7, primary, 4, 100)


def test_missing_valuation_stays_unknown():
    ledger = Ledger("USD", {})
    ledger.snapshot(0, {}, {})
    key = ("HL", "USDC", "SOL")
    ledger.trade("f", 1, key, 1, 1)
    assert ledger.snapshot(1, {}, {}).equity is None
    assert summary(ledger.series)["net"] is None
    assert ledger.snapshot(2, {key: 2}, {}).equity is None
    ledger.snapshot(3, {key: 2}, {"USDC": 1})
    result = summary(ledger.series)
    assert result["net"] == 1 and result["drawdown"] is None
    with pytest.raises(ValueError):
        ledger.funding("late", 2, key[:2], 4)


def test_native_priority_fees_charge_once():
    sim = SimpleNamespace(
        pnl={
            "position": 1,
            "cash": -100,
            "fees": 2,
            "alo_priority_fees": 1,
            "mark": 102,
        },
        hedge_pnl={"X": {"position": -1, "cash": 101, "fees": 1, "mark": 102}},
    )
    ledger = from_simulation(
        sim, {"HL": "USDC", "X": "USDC"}, "SOL", "USDC", {}, end_ns=10
    )
    result = summary(ledger.series)
    assert result["net"] == -2 and result["bridge"]["priority"] == -1
    assert result["bridge"]["fees"] == -2


def test_holdout_and_latency_prefix():
    def series(changes):
        l = Ledger("USD", {})
        l.snapshot(0, {}, {})
        for i, v in enumerate(changes, 1):
            l.funding(i, i, ("X", "USD"), v)
            l.snapshot(i, {}, {})
        return l.series

    paths = {1: series([3, -1, 1]), 2: series([1, 4, -7]), 3: series([2, 0, 4])}
    assert break_even(paths)["break_even"] == 1
    folds = walk_forward(paths, 1, 1)
    assert [r["choice"] for r in folds] == [1, 2]
    assert [r["test"]["net"] for r in folds] == [-1, -7]
    paths[2] = series([1, 80, 50])
    assert walk_forward(paths, 1, 1)[0] == folds[0]
    with pytest.raises(ValueError):
        walk_forward({1: paths[1], 2: paths[2][:-1]}, 1, 1)


def test_failed_execution_does_not_post_cash_or_consume_key():
    instrument = ("X", "USD", "SOL")
    ledger = Ledger("USD", {instrument[:2]: 1000})
    # A JSON array passed through without conversion fails as a position key.
    with pytest.raises(TypeError):
        ledger.trade("entry", 1, list(instrument), 5, 100, fee=2)
    assert ledger.trade("entry", 1, instrument, 5, 100, fee=2)
    assert not ledger.trade("entry", 1, instrument, 5, 100, fee=2)
    assert ledger.snapshot(1, {instrument: 100}, {}).equity == 998


def test_decimal_failure_on_fee_rolls_back_all_trade_legs():
    from decimal import Inexact, localcontext

    instrument = ("X", "USD", "SOL")
    ledger = Ledger("USD", {instrument[:2]: 1000})
    ledger.trade("first", 1, instrument, 1, 100, fee=1)
    with localcontext() as context:
        context.prec = 4
        context.traps[Inexact] = True
        with pytest.raises(Inexact):
            ledger.trade("next", 2, instrument, 1, 100, fee="0.0001")
    assert ledger.trade("next", 2, instrument, 1, 100, fee="0.0001")
    assert ledger.snapshot(2, {instrument: 100}, {}).equity == Decimal("998.9999")


def test_failed_transfer_cannot_debit_source_and_same_account_nets_to_zero():
    ledger = Ledger("USD", {("X", "USD"): 1000})
    with pytest.raises(TypeError):
        ledger.transfer("move", 1, "X", ["Y"], "USD", 50)
    assert ledger.transfer("move", 1, "X", "X", "USD", 50)
    assert ledger.snapshot(1, {}, {}).equity == 1000
