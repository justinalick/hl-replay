"""An optional empty status stream supplies no cancellation evidence."""

import gzip
import json

import pytest
from hyperghost import NodeReplay, Strategy, selection
from hyperghost.spot import SpotReplay


@pytest.mark.parametrize("replay,coin", [(SpotReplay, "@1"), (NodeReplay, "SOL")])
def test_holdout_with_absent_and_empty_order_statuses(tmp_path, replay, coin):
    # One order rests through its add block and is removed in the next.
    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def block(i, events):
        return dict(
            local_time="x",
            block_time=f"2026-12-16T00:00:0{i}.5",
            block_number=i,
            events=events,
        )

    order = dict(user="u", oid=1, coin=coin, side="A", px="12")
    add = dict(order, raw_book_diff={"new": {"sz": "1"}})
    remove = dict(order, raw_book_diff="remove")
    diffs = write("diffs", [block(1, [add]), block(2, [remove])])
    fills = write("fills", [block(1, []), block(2, [])])
    checkpoints = [write(i, [[[coin, [[], []]]]]) for i in ("start", "end")]

    def evidence(statuses):
        recording = replay(
            diffs,
            fills,
            checkpoints,
            coin=coin,
            sz_decimals=2,
            heights=[0, 2],
            statuses=statuses,
        )
        verification = recording.simulate(Strategy()).assumptions["verification"]
        return (
            selection.audit(recording, count=1)["eligible"],
            verification["order_statuses"],
            recording.report["removes_unexplained"],
        )

    # Populated blocks without an explanation should still exclude this order.
    assert evidence(fills) == (0, True, 1)
    assert evidence(None) == (1, False, 0)
    assert evidence([]) == (1, False, 0)
    empty = tmp_path / "empty.gz"
    for payload in (b"", b" \n\t\n"):
        empty.write_bytes(gzip.compress(payload))
        assert evidence(empty) == (1, False, 0)
