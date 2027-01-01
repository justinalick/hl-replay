"""Queue-ahead sizes must agree with the recorded order quantities."""

from decimal import Inexact, localcontext

import pytest

from hl_market import l4


@pytest.mark.parametrize("precision,trap", [(3, True), (3, False), (28, False)])
@pytest.mark.parametrize("path", ["snapshot", "compressed"])
def test_queue_ahead_keeps_native_lots(tmp_path, precision, trap, path):
    frame = dict(
        l2=[("ask", 100, 13.35, 3)],
        l4=[("ask", 100, i, sz) for i, sz in enumerate([12.34, 0.01, 1], 1)],
    )
    with localcontext() as ctx:
        ctx.prec = precision
        ctx.traps[Inexact] = trap
        if path == "snapshot":
            _, orders = l4.snapshot(frame)
        else:
            with l4.destination(tmp_path / "tape", "node-live") as db:
                queues = l4.Queues()
                book, levels = queues.prepare("SOL", frame)
                l4.write(db, "SOL", "book", 1, 1, book, queues=queues, levels=levels)
                orders = l4.unpack(db, 1)
        assert ctx.prec == precision
    assert [row["ahead"] for row in orders] == ["0", "12.34", "12.35"]
