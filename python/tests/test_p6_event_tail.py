import gzip
import json

import hyperghost as hg
import pytest
from hyperghost import outside
from hyperghost.event_replay import ticks


@pytest.mark.parametrize("split", [(6, 7), (5, 6, 7)])
@pytest.mark.parametrize("delay", [False, True])
def test_late_quiet_tail_precedes_the_next_file(tmp_path, split, delay):
    fx = hg.node_fixture_paths()
    replay = hg.NodeReplay(**fx)
    checkpoints = {0: fx["checkpoints"][0]}
    for i in split:
        height = 1_260_150_000 + i
        path = tmp_path / f"sol_{height}_l4_checkpoint.json.gz"
        replay.save_l4(str(path), "SOL", block=height)
        checkpoints[i] = path
    inputs = {}
    for key in ("diffs", "fills"):
        with gzip.open(fx[key], "rt") as stream:
            inputs[key] = [json.loads(next(stream)) for _ in range(7)]
    # Height six never touches SOL. In the second partition it occupies
    # an entire intermediate file, and contributes no strategy callbacks.
    if delay:
        inputs["diffs"][5]["local_time"] = "2026-12-16T19:16:32.000000000"

    def window(lo, hi):
        paths = []
        for key, rows in inputs.items():
            path = tmp_path / f"{key}-{lo}-{hi}.jsonl"
            path.write_text("".join(json.dumps(row) + "\n" for row in rows[lo:hi]))
            paths.append(path)
        return hg.NodeReplay(*paths, [checkpoints[lo], checkpoints[hi]], "SOL", 2)

    whole = window(0, 7)
    parts = [window(lo, hi) for lo, hi in zip((0, *split), split)]
    def observe(windows):
        return list(ticks("X", outside.Feed.from_replay(windows)))

    def simulate(windows):
        return outside.simulate(windows, hg.Strategy(), {}).assumptions["outside"]["last_seen_ns"]

    assert simulate(parts) == simulate(whole)
    assert observe(parts) == observe(whole)
