from pathlib import Path

import hl_replay as h
from hl_replay.policies import compare


def test_priority():
    args = h.node_fixture_paths("xyz:GOLD")
    rate = h.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    r = h.NodeReplay(**args)
    rows = compare(
        r,
        side="buy",
        size=0.02,
        limit=6000,
        start=20,
        deadline=60,
        rates=rate,
        priority_bps=[1],
    )["rows"]
    assert rows[-1]["placement"] > 0 and rows[3]["placement"] == 0
