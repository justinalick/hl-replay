"""Unchecked events must not inflate a verified window's retained storage."""

import json

import hyperghost as hg


def test_unchecked_tail_does_not_reserve_event_storage(tmp_path):
    checkpoints = [tmp_path / n for n in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"

    def window(count):
        with diffs.open("w") as d, fills.open("w") as f:
            for i in range(1, count + 1):
                row = dict(block_number=i, block_time=f"2026-01-01T00:00:00.{i:06}", local_time="x")
                change = {"new": {"sz": "1"}} if i % 2 else "remove"
                event = dict(user="u", coin="X", side="B", oid=i // 2 + i % 2, px="10",
                             raw_book_diff=change)
                print(json.dumps(dict(row, events=[event])), file=d)
                print(json.dumps(dict(row, events=[])), file=f)
        return hg.NodeReplay(diffs, fills, checkpoints, "X", 2, heights=[0, 2])

    small, large = window(2), window(1024)
    assert small.top_of_book().equals(large.top_of_book())
    assert large.top_of_book().height == 2
    assert large._session.node_buffer_bytes() <= small._session.node_buffer_bytes()
