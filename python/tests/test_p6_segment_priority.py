"""An equal timestamp must not transfer payment evidence between heights."""

import json

import hyperghost as hg
import pytest


class Take(hg.Strategy):
    def on_start(self, ctx):
        ctx.submit("bid", 100, 3, "ioc")

    def on_block(self, ctx):
        if ctx.block == 0:
            ctx.submit("bid", 100, 3, "ioc")


@pytest.mark.parametrize("paid", [(), (1,), (2,), (1, 2)])
@pytest.mark.parametrize("seconds", [0, 1])
@pytest.mark.parametrize("fee", [0, 1])
def test_one_payment_clock_two_heights(tmp_path, paid, seconds, fee):
    # Each block takes one lot from the historical ask. Our IOC sees it
    # before the historical fill unless the taker paid (unknown rate).
    checkpoints = []
    for height in range(3):
        path = tmp_path / f"{height}.json"
        ask = dict(coin="SOL", oid=4, side="A", limitPx="100", sz=str(3 - height))
        path.write_text(json.dumps([["SOL", [[], [ask]]]]))
        checkpoints.append(path)
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for h in (1, 2):
            time = f"2026-12-16T00:00:0{(h - 1) * seconds}.0"
            row = dict(block_number=h, block_time=time)
            update = dict(origSz=str(4 - h), newSz=str(3 - h))
            event = dict(coin="SOL", oid=4, side="A", px="100", raw_book_diff={"update": update})
            print(json.dumps(dict(row, events=[event])), file=d)
            maker = dict(coin="SOL", oid=4, side="A", px="100", sz="1", time=h, crossed=False, tid=h)
            taker = dict(maker, oid=5 + h, crossed=True, side="B")
            if h in paid:
                taker["priorityGas"] = "0.5"
            print(json.dumps(dict(row, events=[["v", maker], ["u", taker]])), file=f)

    def window(i, j, bound=True):
        return hg.NodeReplay(
            diffs, fills, checkpoints[i:j + 1], "SOL", 2,
            heights=list(range(i, j + 1)), to_block=j if bound else None,
        )

    opts = dict(taker_rate_bps=fee)
    expected = [4 - h - (h in paid) for h in (1, 2)]
    whole = window(0, 2).simulate(Take(), **opts)
    split = hg.simulate_segments([window(0, 1), window(1, 2)], Take(), **opts)
    prefix = window(0, 1, bound=False).simulate(Take(), **opts)
    assert whole.fills["sz"].to_list() == expected
    assert split.fills.equals(whole.fills)
    assert split.pnl == whole.pnl
    assert prefix.fills["sz"].to_list() == expected[:1]
