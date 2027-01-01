"""A former live order cannot leave depletion on a replacement after removal."""

import pytest

from hl_market import execution, l4


@pytest.mark.parametrize("side", ["buy", "sell"])
@pytest.mark.parametrize("visible", [True, False])
def test_live_identity_reappears_after_absence(tmp_path, side, visible):
    maker = "ask" if side == "buy" else "bid"
    sign = 1 if side == "buy" else -1
    with l4.destination(tmp_path / "tape", "node-live") as db:
        queues = l4.Queues()
        for time in range(3):
            # A worse price at the second close proves the first order is
            # gone. A better price alone hides it outside the recorded depth.
            px = 100 + sign * (2 if time != 1 else 3 if visible else 1)
            book = {"source": "node-live", "bids": [[98, 1]], "asks": [[102, 1]]}
            book[maker + "s"] = [[px, 1]]
            orders = [dict(side=maker, px=px, oid="b" if time == 1 else "a", sz=1)]
            l4.write(db, "BTC", "book", time, time, book, orders, queues)
        result = execution.execute(
            db, "BTC", "exchange_ms", 3, side, 3, at_seq=1, slices=3, interval_ms=1
        )
        assert result["scenarios"]["optimistic"]["filled"] == 3
        assert result["scenarios"]["replenishment"]["filled"] == 2 + visible
        assert result["filled"] == 2 + visible
