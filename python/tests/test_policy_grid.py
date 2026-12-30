"""Policy accounting must agree with the simulator's accepted lot count."""

from decimal import localcontext
from types import SimpleNamespace

import hyperghost as h
import polars as pl
import pytest
from hyperghost.policies import compare


@pytest.fixture(scope="module")
def btc():
    return h.OxfordReplay(*h.fixture_paths())


def _run(btc, size):
    return compare(
        btc, side="buy", size=size, limit=90500, start=30, deadline=60, taker_bps=3
    )["rows"]


@pytest.fixture(scope="module")
def exact(btc):
    rows = _run(btc, 0.002)
    assert rows[0]["filled"] == 0.002
    assert rows[0]["residual"] == 0
    assert rows[0]["completion_block"] == 31
    return rows


@pytest.mark.parametrize("size", [0.0019999999999, 0.0020000000001])
def test_near_grid_size_matches_accepted_lots(btc, exact, size):
    # Compare every arm, including the fee and normalized shortfall fields.
    assert _run(btc, size) == exact


def test_off_grid_size_rejected(btc):
    with pytest.raises(ValueError, match="size .*not a positive multiple"):
        _run(btc, 0.002005)


def test_extra_lot_is_still_an_overfill(btc, monkeypatch):
    # BTC has 5 size decimals. Inject 201 lots for a 200-lot parent.
    def overfill(strategy, **kwargs):
        strategy.on_block(SimpleNamespace(block=31, _filled_lots=201))

    monkeypatch.setattr(btc, "simulate", overfill)
    with pytest.raises(ValueError, match="overfill"):
        _run(btc, 0.002)


def test_indivisible_slices_rejected_before_simulation(btc, monkeypatch):
    def unexpected(*args, **kwargs):
        pytest.fail("an invalid split should never reach simulation")

    monkeypatch.setattr(btc, "simulate", unexpected)
    with pytest.raises(ValueError, match="divisible"):
        compare(btc, side="buy", size=0.002, limit=90500, start=30, deadline=60, slices=3)


def test_decimal_context_cannot_resize_order(btc):
    with localcontext() as context:
        context.prec = 2
        report = compare(
            btc, side="buy", size=0.00202, limit=90500, start=30, deadline=60, slices=1
        )
    assert report["size"] == report["rows"][0]["filled"] == 0.00202
    assert report["rows"][0]["completion_block"] == 31


def test_sell_near_grid_and_strict_buy_limit(btc):
    options = dict(side="sell", limit=90000, start=30, deadline=60)
    assert compare(btc, size=0.0020000000001, **options) == compare(
        btc, size=0.002, **options
    )
    with pytest.raises(ValueError, match="price protection"):
        compare(btc, side="buy", size=0.002, limit=90293.99999999, start=30, deadline=60)


def test_large_full_fill_uses_exact_callback_lots(btc, monkeypatch):
    # The displayed float loses a lot when interpreted via its decimal string.
    size = 70110534714.4555
    lots = 7011053471445551
    assert btc._session.size_units(size) == (lots, 5)

    def full_fill(strategy, **kwargs):
        strategy.on_block(SimpleNamespace(block=31, _filled_lots=lots))
        return SimpleNamespace(
            fills=pl.DataFrame(
                {"block": [31], "px": [90294.0], "sz": [size], "liquidity": ["taker"]}
            ),
            orders=pl.DataFrame(
                {"priority_jumped": [0], "priority_passed": [0], "status": ["filled"]}
            ),
            alo_priority_fees=0,
        )

    monkeypatch.setattr(btc, "simulate", full_fill)
    result = compare(
        btc, side="buy", size=size, limit=90500, start=30, deadline=60, slices=1
    )
    for row in result["rows"]:
        assert row["filled"] == size
        assert row["residual"] == 0
        assert row["completion_block"] == 31


def test_priority_contrasts_preserve_duplicate_rates():
    from pathlib import Path

    from hyperghost.policies import paired

    args = h.node_fixture_paths("xyz:GOLD")
    rates = h.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    report = paired(
        h.NodeReplay(**args),
        [(20, 60)],
        side="buy",
        size=0.02,
        limit=6000,
        rates=rates,
        priority_bps=[1, 1],
        contrasts=True,
    )
    a, b = report["contrasts"][-2:]
    assert (a["arm_index"], b["arm_index"]) == (5, 6)
    assert a["rate_bps"] == b["rate_bps"] == 1
    assert a["deltas_bps"] == b["deltas_bps"]
    assert report["runs"][0]["rows"][5]["placement"] > 0


def test_last_block_fill_counts_toward_deadline(btc):
    class TwoSlices:
        def __index__(self):
            return 2

    last = len(btc.top_of_book()) - 1
    report = compare(
        btc, side="buy", size=0.002, limit=90500,
        start=last - 30, deadline=last, slices=TwoSlices(),
    )
    slices = report["rows"][1]
    assert slices["policy"] == "slices"
    assert slices["completion_block"] == last
    assert slices["filled"] == 0.002
    assert slices["residual"] == 0


@pytest.mark.parametrize("slices", [True, 1.5, "2"])
def test_non_integer_slices_rejected(slices):
    with pytest.raises(ValueError, match="positive integer"):
        compare(None, side="buy", size=0.002, limit=90500, start=30, deadline=60, slices=slices)


def test_paired_reuses_the_same_priority_iterable_on_every_window():
    from pathlib import Path

    from hyperghost.policies import paired

    args = h.node_fixture_paths("xyz:GOLD")
    rates = h.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    result = paired(
        h.NodeReplay(**args),
        iter([(20, 60), (70, 110)]),
        side="buy",
        size=0.02,
        limit=6000,
        rates=rates,
        priority_bps=iter([0.1, 1, 1]),
    )
    labels = [(r["policy"], r["rate_bps"]) for r in result["summary"]]
    assert labels[5:] == [("passive", 0.1), ("passive", 1), ("passive", 1)]
    assert len(result["runs"]) == 2
    for run in result["runs"]:
        assert [(r["policy"], r["rate_bps"]) for r in run["rows"]] == labels


def test_paired_rejects_an_empty_window_iterator():
    from hyperghost.policies import paired

    with pytest.raises(ValueError, match="no windows"):
        paired(None, iter(()))
