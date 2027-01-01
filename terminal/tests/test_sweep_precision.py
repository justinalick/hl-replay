from contextlib import closing
from decimal import Decimal, localcontext

import pytest
from hl_market import execution, store


@pytest.mark.parametrize("precision", [5, 6])
def test_slice_totals_are_independent_of_low_display_precision(tmp_path, precision):
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        book = dict(bids=[["99999", "1"]], asks=[["100001", "1"]])
        store.append(db, [("X", "book", t, t, book) for t in range(3)])

        def run():
            return execution.execute(
                db, "X", "recv", 3, "buy", "0.777777", at_seq=1,
                slices=3, interval_ms=1, fee_bps=1,
            )

        reference = run()
        assert reference["cost_bps"] == 1.10001 and reference["unfilled"] == 0
        with localcontext() as ctx:
            ctx.prec = precision
            assert run() == reference
            ladder = dict(asks=[["1", "0.1"], ["2", "2"]])
            assert execution.walk(ladder, "buy", "0.777777")[-1][1] == Decimal("0.677777")
            assert ctx.prec == precision
