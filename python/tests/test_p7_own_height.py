"""Own-order comparisons must use priority from the arrival height."""

import json

import pytest

import hyperghost as hg


def make_replay(tmp_path, paid, tie):
    # At height one the historical ask is taken before our bid rests.
    # Only if that taker paid does the twin also see the ask already gone.
    seed, end = tmp_path / "seed", tmp_path / "end"
    ask = dict(coin="SOL", oid=4, side="A", limitPx="100", sz="1")
    seed.write_text(json.dumps([["SOL", [[], [ask]]]]))
    end.write_text(json.dumps([["SOL", [[], []]]]))
    diffs, fills, statuses = (tmp_path / k for k in ("diffs", "fills", "statuses"))
    with diffs.open("w") as d, fills.open("w") as f, statuses.open("w") as s:
        for h in (1, 2):
            time = f"2026-12-16T00:00:0{0 if tie else h}.0"
            header = dict(block_time=time, block_number=h)
            side, other, oid = ("A", "B", 4) if h == 1 else ("B", "A", 7)
            order = dict(coin="SOL", oid=oid, side=side, px="100")
            maker = dict(order, sz="1", time=h, crossed=False, tid=h)
            taker = dict(maker, oid=10 + h, crossed=True, side=other)
            if h in paid:
                taker["priorityGas"] = "0.5"
            print(json.dumps(dict(header, events=[["v", maker], ["u", taker]])), file=f)
            change = dict(update=dict(origSz="1", newSz="0"))
            rows = [dict(order, raw_book_diff=change), dict(order, raw_book_diff="remove")]
            opens = []
            if h == 1:
                rows.append(dict(order, oid=7, side="B", raw_book_diff={"new": {"sz": "1"}}))
                opens.append(dict(status="open", order=dict(coin="SOL", oid=7, tif="Gtc")))
            print(json.dumps(dict(header, events=rows)), file=d)
            print(json.dumps(dict(header, events=opens)), file=s)
    return hg.NodeReplay(diffs, fills, [seed, end], "SOL", 2, statuses=statuses, heights=[0, 2])


@pytest.mark.parametrize("paid", [(), (1,), (2,), (1, 2)])
@pytest.mark.parametrize("tie", [True, False])
def test_own_taker_priority_does_not_cross_heights(tmp_path, paid, tie):
    replay = make_replay(tmp_path, paid, tie)
    report = replay.own_orders(oids=[7], max_k=1)
    assert report.excluded == ({} if 1 in paid else {"crossed on arrival": 1})
    assert report.compared == int(1 in paid)
