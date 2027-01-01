"""Receipt and native alert cooldowns must ignore ambient decimal precision."""

from decimal import Inexact, localcontext

import pytest

from hl_market.scanner import Scanner


@pytest.mark.parametrize(("cooldown", "due"), [(2.49e-7, 249), (2.491e-7, 250)])
@pytest.mark.parametrize("trap", [False, True])
def test_fractional_cooldown(cooldown, due, trap):
    scanner = Scanner([
        {"name": "fill", "all": [["trade_usd", ">", 0]], "cooldown": cooldown}
    ])
    start = 1800000000000000000
    with localcontext() as ctx:
        ctx.prec = 2
        ctx.traps[Inexact] = trap
        emitted = []
        for delta in (0, due - 1, due):
            emitted += scanner.step({
                "coin": "X", "kind": "trade", "seq": delta + 1, "recv": 1,
                "exchange_ms": start // 1000000,
                "data": {"source": "node", "ns": str(start + delta),
                         "px": "1", "sz": "1", "side": "B"},
            })
    assert [a["seq"] for a in emitted] == [1, due + 1]
