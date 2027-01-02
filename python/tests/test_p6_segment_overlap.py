"""Distinguish reversing the checkpoint range from missing blocks."""

import json

import hyperghost as hg
import pytest


def quiet_window(root, height):
    cp = root / "empty.json"
    cp.write_text(json.dumps([["X", [[], []]]]))
    stream = root / str(height)
    row = dict(block_number=height, events=[], block_time="2026-02-03T01:22:10.0")
    stream.write_text(json.dumps(row) + "\n")
    return hg.NodeReplay(stream, stream, [cp, cp], "X", 2, heights=[height - 1, height])


@pytest.mark.parametrize("height", [5, 2**64 - 1])
def test_overlap_is_not_a_gap(tmp_path, height):
    window = quiet_window(tmp_path, height)
    with pytest.raises(ValueError, match="ended at .*overlap"):
        hg.simulate_segments([window, window], hg.Strategy())


def test_gap_still_names_the_missing_blocks(tmp_path):
    windows = [quiet_window(tmp_path, h) for h in (5, 8)]
    with pytest.raises(ValueError, match=r"blocks 6\.\.=7 are missing"):
        hg.simulate_segments(windows, hg.Strategy())
