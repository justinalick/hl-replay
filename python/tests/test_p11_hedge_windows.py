from decimal import Decimal
from random import Random

import pytest

from hyperghost.hedged_ledger import Ledger, summary, walk_forward


@pytest.mark.parametrize("train,test", [(4, 2), (32, 1), (41, 19), (32, 36)])
def test_trailing_choice_matches_full_summary_with_missing_marks(train, test):
    rng = Random(137)
    paths = {}
    for k, gaps in [(None, {5, 58}), ("X", {4, 63}), ("Y", {5, 71})]:
        book = Ledger("USD", {("v", "EUR"): 100})
        for i in range(128):
            book.funding(str(i), i, ("v", "EUR"), Decimal(rng.randint(-1, 2)))
            book.snapshot(i, {}, {} if i in gaps else {"EUR": 1})
        paths[k] = book.series
    expected = []
    for i in range(train, 128 - test, test):
        totals = {k: summary(rows[i - train:i + 1]) for k, rows in paths.items()}
        eligible = [k for k in totals if not totals[k]["unmarked"]]
        choice = max(eligible, key=lambda k: totals[k]["net"]) if eligible else None
        sample = summary(paths[choice][i:i + test + 1]) if eligible else None
        expected.append({"cut": i, "choice": choice, "test": sample})
    assert walk_forward(paths, train, test) == expected


@pytest.mark.parametrize("signal,peak,trough", [("Overflow", "900", "-900"),
                                               ("Subnormal", "1.001", "1")])
def test_hidden_drawdown_traps_are_preserved(signal, peak, trough):
    import decimal

    ledger = Ledger("USD", {})
    balance = Decimal(0)
    for i in range(34):
        value = Decimal(peak if i == 5 else trough if i == 6 else "0")
        ledger.funding(str(i), i, ("X", "USD"), value - balance)
        ledger.snapshot(i, {}, {})
        balance = value
    trap = getattr(decimal, signal)
    with decimal.localcontext() as ctx:
        ctx.Emax, ctx.Emin = 2, -2
        ctx.traps[trap] = True
        with pytest.raises(trap):
            walk_forward({"A": ledger.series}, 32, 1)
