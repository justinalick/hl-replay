import json

import pytest

import hyperghost as hg


def window(root, height, decimals=2):
    checkpoint = root / "empty.json"
    checkpoint.write_text(json.dumps([["X", [[], []]]]))
    stream = root / f"block-{height}"
    stream.write_text(json.dumps(dict(block_number=height, local_time="x", events=[],
                                      block_time=f"2026-01-01T00:00:0{height}.0")) + "\n")
    return hg.NodeReplay(stream, stream, [checkpoint, checkpoint], "X", decimals,
                         heights=[height - 1, height])


@pytest.mark.parametrize("quiet", [True, False])
def test_terminal_exception_stops_before_next_window(tmp_path, quiet):
    replay = window(tmp_path, 1) if quiet else hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    last = replay._first_last()[-1]
    error = RuntimeError("callback failed")

    class Broken(hg.Strategy):
        def on_start(self, ctx):
            if quiet:
                raise error

        def on_block(self, ctx):
            if ctx.ts_ns == last:
                raise error

    def windows():
        yield replay
        pytest.fail("read past the failed callback")

    with pytest.raises(RuntimeError) as single:
        replay.simulate(Broken())
    with pytest.raises(RuntimeError) as batch:
        hg.simulate_segments(windows(), Broken())
    assert single.value is batch.value is error
