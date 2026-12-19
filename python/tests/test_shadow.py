import json
import os

import hl_replay as h
import pytest
from hl_replay.shadow import Journal, parity


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD"])
def test_journal(tmp_path, market):
    r = h.NodeReplay(**h.node_fixture_paths(market))
    heights = r.events()["height"].unique().sort().to_list()
    first = next(x for x, y in zip(heights, heights[1:]) if y > x + 1)  # noqa: RUF007 - Python 3.9

    class Reader:
        height = first

        def head(self):
            return self.height, 1

        def health(self):
            return {"serving": True}

        def l2(self, coin, depth):
            return r.l2_at(depth, block=self.height).rows()

        def place(self, **kw):
            return 0

        def virtual_order(self, id):
            return {"state": "pending", "fills": [], "taker_fills": []}

    path = tmp_path / "private.jsonl"
    reader = Reader()
    with Journal(reader, path, coin=market, side="bid", px=10, sz=1) as j:
        reader.height += 1
        j.capture()
    if os.name == "posix":
        assert path.stat().st_mode & 0o777 == 0o600
    report = parity(r, path)
    assert (
        report["state"] == "inactive_arrival"
        and report["active_arrival"] > report["chain_arrival"]
    )
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    rows[1]["valid"] = False
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    assert parity(r, path) == {"state": "invalid", "row": 1}
