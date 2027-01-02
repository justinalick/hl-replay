from decimal import MIN_EMIN, Decimal, Underflow, localcontext

import pytest

from hyperghost.hedged_ledger import Ledger


def test_inexact_underflow_cannot_erase_a_trade_leg():
    ledger = Ledger("USD", {})
    market = ("X", "USD", "SOL")
    tiny = Decimal(f"1e{MIN_EMIN}")
    with localcontext() as context:
        context.traps[Underflow] = False
        with pytest.raises(Underflow):
            ledger.trade("open", 1, market, tiny, tiny)
        assert not ledger.cash and not ledger.positions
        assert not context.traps[Underflow]
    assert ledger.trade("open", 1, market, 2, 3)
    assert ledger.snapshot(1, {market: 4}, {}).equity == 2
