"""A block clock and chunked book replay see identical block boundaries."""

import pytest

import hyperghost
from hyperghost._hyperghost import block_clock


@pytest.mark.parametrize("source", ["node", "oxford"])
def test_block_clock_matches_replayed_blocks(source):
    if source == "node":
        replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    else:
        replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths(), "BTC")
    stamps, written = block_clock(replay._session)
    expected = [t for part in replay.blocks(chunk_blocks=137) for t in part["ts_ns"]]
    assert written is None
    assert len(expected) > 137
    assert stamps == expected
