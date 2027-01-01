"""Event iteration can stop as soon as it sees a short final batch."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("length, expected", [(4, [0]), (5, [0, 5]), (6, [0, 5])])
def test_end_after_partial_batch(monkeypatch, length, expected):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    starts = []
    build = hg._events_table

    def bounded(session, offset, size, types):
        starts.append(offset)
        return build(session, offset, min(size, length - offset), types)

    monkeypatch.setattr(hg, "_events_table", bounded)
    chunks = list(replay.event_chunks(5))
    assert sum(c.height for c in chunks) == length
    assert starts == expected


def test_changing_size_after_delivery_does_not_look_like_a_short_slice():
    np = pytest.importorskip("numpy")
    replay = hg.OxfordReplay(*hg.fixture_paths())
    size = np.array(3)
    chunks = replay.event_chunks(size)
    first = next(chunks)
    size[...] = 4
    assert next(chunks)["seq"][0] == first["seq"][-1] + 1
