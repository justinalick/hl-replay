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


def test_walk_forward_scores_a_winning_unhedged_path_named_none():
    def path(train, test):
        ledger = Ledger("USD", {})
        ledger.snapshot(0, {}, {})
        for i, amount in enumerate((train, test), 1):
            ledger.funding(i, i, ("X", "USD"), amount)
            ledger.snapshot(i, {}, {})
        return ledger.series

    paths = {None: path(5, -8), "hedge": path(1, 3)}
    (fold,) = walk_forward(paths, 1, 1)
    assert fold["choice"] is None
    assert fold["test"]["net"] == -8

    # Only a lack of eligible paths should leave the fold unscored.
    ledger = Ledger("USD", {("X", "EUR"): 1})
    for i in range(3):
        ledger.snapshot(i, {}, {})
    (fold,) = walk_forward({None: ledger.series}, 1, 1)
    assert fold["test"] is None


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


@pytest.mark.parametrize("late", [False, True])
def test_import_cannot_backdate_terminal_marks_or_answers(late):
    import hyperghost
    import polars as pl
    from hyperghost import outside

    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    stamps = replay.top_of_book()["ts_ns"]
    ms = 1_000_000
    end = stamps[-1]
    feed = outside.Feed(pl.DataFrame({
        "exch_ns": [stamps[0], end, end + ms],
        "bid": [100, 101, 102], "ask": [101, 102, 103],
    }), delay_ms=0)

    class Hedge:
        def on_block(self, ctx):
            if ctx.block == len(stamps) - (1 if late else 20):
                ctx.hedge("X", "buy", 1)

    sim = outside.simulate(
        replay, Hedge(), {"X": feed}, hedges={"X": outside.Hedge(1, 0, 200_000)},
        block_seen=1,
    )
    cutoff = max(end + ms, sim.hedges["known_ns"].max())
    args = (sim, {"HL": "USD", "X": "USD"}, "BTC", "USD", {})
    with pytest.raises(ValueError, match="end_ns"):
        from_simulation(*args, end_ns=cutoff - 1)
    ledger = from_simulation(*args, end_ns=cutoff)
    assert ledger.series[-1].equity == sim.total["net"]


def test_market_symbol_alone_cannot_post_cash_without_inventory():
    ledger = Ledger("T", {})
    # A three-character symbol unpacks, but its slice never equals ("B", "T").
    with pytest.raises(TypeError):
        ledger.trade("entry", 1, "BTC", 1, 100)
    assert not ledger.cash and not ledger.positions
    instrument = ("B", "T", "C")
    assert ledger.trade("entry", 1, instrument, 1, 100)
    assert ledger.snapshot(1, {instrument: 100}, {}).equity == 0


def test_accounts_must_be_venue_currency_pairs_before_posting():
    with pytest.raises(TypeError):
        Ledger("USD", {"AB": 100})
    ledger = Ledger("USD", {})
    with pytest.raises(TypeError):
        ledger.funding("fund", 1, "AB", 100)
    assert ledger.funding("fund", 1, ("A", "USD"), 100)
    assert ledger.snapshot(1, {}, {}).equity == 100
