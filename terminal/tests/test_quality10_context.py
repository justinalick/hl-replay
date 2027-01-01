"""A caller's low working precision must not change observatory categories."""

from decimal import Inexact, localcontext

import pytest

from hl_market.quality import Market


def observe():
    m = Market("toxicity", (1,), 100, 0, 100, bootstrap_reps=0)
    trade = dict(side="A", px="100", sz="9.99999")
    book = dict(bids=[["99", 1]], asks=[["101.01", 1]])
    m.step(dict(kind="trade", recv=0, seq=1, data=trade), "recv")
    m.step(dict(kind="book", recv=1, seq=2, data=book), "recv")
    return next(m.results())


def test_narrow_context_preserves_size_bucket_and_fee_sign():
    expected = observe()
    with localcontext() as context:
        context.prec = 5
        row = observe()
        assert context.prec == 5
    assert row["coverage_by_group"]["lt_1k"]["prints"] == 1
    assert row["weighted_net_bps"] == 0.5
    assert row["positive_fraction"] == 1
    assert row == expected


def test_explicit_decimal_traps_remain_enabled():
    with localcontext() as context:
        context.traps[Inexact] = True
        with pytest.raises(Inexact):
            m = Market("toxicity", (1,), 100, 0, 100)
            m.step(dict(kind="trade", recv=0, seq=1,
                        data=dict(side="A", px=3, sz=1)), "recv")
            m.step(dict(kind="book", recv=1, seq=2,
                        data=dict(bids=[[3, 1]], asks=[[5, 1]])), "recv")
