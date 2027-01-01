"""The replay cursor belongs to the session, not to the returned frame."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("size", [3, 8192])
def test_extending_a_delivered_chunk_does_not_skip_the_next_event(size):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    events = replay.event_chunks(size)
    first = next(events)
    expected = replay._session.events(size, size)["seq"]
    first.extend(first.tail(1))
    assert first.height == size + 1
    assert next(events)["seq"].to_list() == expected
