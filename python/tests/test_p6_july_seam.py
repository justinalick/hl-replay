"""Ordinal window indices and matching books alone cannot prove continuity."""

from datetime import timedelta

import pytest
from test_data import RECORD
from test_july_2026_hours import FIRST, T0, pieces, write  # noqa: F401

import hyperghost
from hyperghost import _july2026, data, kit, outside


@pytest.fixture(scope="module")
def groups(tmp_path_factory, pieces):  # noqa: F811
    # The same two-hour pattern repeats after an unavailable hour.
    # Shift all clocks in the second recording to keep time monotone.
    dest = tmp_path_factory.mktemp("gaps")
    write(dest, pieces, 2)
    delta = 3 * 3600 * 10**9
    later = dict(pieces)
    later["order_statuses"] = [
        (t, RECORD.pack(t + delta, *RECORD.unpack(row)[1:]))
        for t, row in pieces["order_statuses"]
    ]
    later["trades"] = [
        (t, row.replace(b"2025-12-01T00", b"2025-12-01T03")
               .replace(b"2025-11-30T23", b"2025-12-01T02"))
        for t, row in pieces["trades"]
    ]
    write(dest / "later", later, 2)
    for i in range(2):
        def names(h):
            return _july2026._names("BTC", T0 + timedelta(hours=h), 3600)

        src, old = names(i)
        dst, new = names(i + 3)
        (dest / dst).mkdir()
        for k in old:
            (dest / "later" / src / old[k]).rename(dest / dst / new[k])
    _july2026._note(dest, "BTC", T0 + timedelta(hours=2)).write_text('{"reason":"unavailable"}')
    first, second = [list(s) for s in data.july_2026_stretches("BTC", FIRST, 5, dest=dest)]
    assert len(first) == len(second) == 2
    return first, second


def test_matching_books_cannot_hide_a_gap(groups):
    a, b = groups
    assert hyperghost.simulate_segments(a, kit.JoinTouch(0.01)).blocks > 0
    with pytest.raises(ValueError, match="does not continue"):
        hyperghost.simulate_segments([a[0], b[1]], kit.JoinTouch(0.01))


def test_outside_feed_must_not_bridge_a_gap(groups):
    a, b = groups
    assert outside.Feed.from_replay(b, block_seen=1)._by_recv.height > 0
    with pytest.raises(ValueError, match="consecutive"):
        outside.Feed.from_replay([a[0], b[1]], block_seen=1)
