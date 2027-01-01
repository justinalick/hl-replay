"""Signed USD should not depend on how an execution was split."""

from contextlib import closing
from decimal import localcontext

import pytest
from hl_market import investigation, store


@pytest.mark.parametrize("buy", [True, False])
@pytest.mark.parametrize("residual", ["0", "0.00000001"])
def test_opposite_prints_cancel_before_float_conversion(tmp_path, buy, residual):
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        side, contra = ("B", "A") if buy else ("A", "B")
        trades = [(side, "0.1"), (side, "0.2"), (contra, "0.3")]
        if residual != "0":
            trades.insert(1, (side, residual))
        store.append(db, [
            ("X", "trade", i, i, dict(px="99999", sz=q, tid=i, side=s))
            for i, (s, q) in enumerate(trades)
        ])
        with localcontext() as ctx:
            ctx.prec = 5
            view = investigation.investigate(db, 2, len(trades), 5, "public", "recv")
        assert view["signed_usd"] == (1 if buy else -1) * (0.00099999 if residual != "0" else 0)
