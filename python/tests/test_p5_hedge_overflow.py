from decimal import Decimal, Overflow, localcontext

import pytest

from hyperghost.hedged_ledger import Ledger, summary


SOL = ("X", "USD", "SOL")


@pytest.mark.parametrize("trap", [False, True])
def test_small_exponent_range_cannot_post_an_infinite_trade(trap):
    ledger = Ledger("USD", {})
    ledger.snapshot(0, {}, {})
    with localcontext() as context:
        context.prec = 4
        context.Emax = 2
        context.traps[Overflow] = trap
        if trap:
            with pytest.raises(Overflow):
                ledger.trade("buy", 1, SOL, 10, 125)
            assert not ledger.cash and not ledger.positions
        else:
            assert ledger.trade("buy", 1, SOL, 10, 125)
            assert ledger.snapshot(1, {SOL: 99}, {}).equity == -260
            assert summary(ledger.series)["net"] == -260
        assert context.Emax == 2
        assert context.traps[Overflow] == trap
    assert ledger.trade("buy", 1, SOL, 10, 125) == trap
    assert ledger.snapshot(2, {SOL: 125}, {}).equity == 0


def test_overflow_beyond_working_range_fails_before_publication():
    ledger = Ledger("USD", {})
    with localcontext() as context:
        context.traps[Overflow] = False
        with pytest.raises(Overflow):
            ledger.trade("buy", 1, SOL, 10, Decimal("1e999999"))
    assert not ledger.cash and not ledger.positions
    assert ledger.trade("buy", 1, SOL, 10, 125)
