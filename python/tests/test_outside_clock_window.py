"""The clock belongs to the verified window, even in a longer file."""

import gzip
import json

import pytest

import hyperghost
from hyperghost import outside


def test_write_times_outside_verified_range_do_not_invalidate_clock(tmp_path):
    fx = hyperghost.node_fixture_paths()
    whole = hyperghost.NodeReplay(**fx)
    height = 1_260_150_007
    left = fx["checkpoints"][0]
    right = tmp_path / f"sol_{height}_l4_checkpoint.json.gz"
    whole.save_l4(str(right), "SOL", block=height)
    with gzip.open(fx["diffs"], "rt") as stream:
        lines = [json.loads(next(stream)) for _ in range(8)]

    def read(rows):
        path = tmp_path / "diffs.jsonl"
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        replay = hyperghost.NodeReplay(path, fx["fills"], [left, right], "SOL", 2, to_block=height)
        return outside._clock(replay, "node")

    expected = read(lines[:-1])
    assert len(expected[0]) >= 2
    lines[-1].pop("local_time")
    assert read(lines) == expected
    lines[-1]["local_time"] = 123
    assert read([*lines, lines[0]]) == expected
    lines[0].pop("local_time")
    with pytest.raises(ValueError, match="no node write time"):
        read(lines)


def test_delayed_quiet_predecessor_holds_back_next_window(tmp_path):
    fx = hyperghost.node_fixture_paths()
    whole = hyperghost.NodeReplay(**fx)
    checkpoints = [fx["checkpoints"][0]]
    for height in (1_260_150_006, 1_260_150_007):
        path = tmp_path / f"sol_{height}_l4_checkpoint.json.gz"
        whole.save_l4(str(path), "SOL", block=height)
        checkpoints.append(path)
    with gzip.open(fx["diffs"], "rt") as stream:
        lines = [json.loads(next(stream)) for _ in range(7)]
    # Height six is quiet for SOL. Its late write still precedes height seven.
    lines[5]["local_time"] = "2026-12-16T19:16:32.000000000"
    diffs = tmp_path / "diffs.jsonl"
    diffs.write_text("".join(json.dumps(row) + "\n" for row in lines))

    def last_write(start):
        replay = hyperghost.NodeReplay(diffs, fx["fills"], [checkpoints[start], checkpoints[-1]],
                                      "SOL", 2, to_block=1_260_150_007)
        return outside._clock(replay, "node")[1][-1]

    assert last_write(1) == last_write(0) == 1_797_448_592_000_000_000
