"""A discarded replay input must not advance the accepted exchange cursor."""

from dataclasses import replace

import pytest

from hyperghost.depth_hedge import Depth, Exchange, Venue, route


@pytest.mark.parametrize("invalid", ["duplicate", "tick", "off_lot", "early"])
def test_rejected_input_preserves_last_accepted_time_and_remaining_depth(invalid):
    venues = {"A": Venue(2, 0, 0, 1, 100)}
    engine = Exchange(venues)
    update, tick = Depth({}, {100: 2}).events("A", 1, 2)
    engine(update)

    def arrival(client, now):
        orders, _ = route(client, now, 2, 100, 100, venues, {"A": tick})
        return orders[0]

    assert engine(arrival("first", 3))[0].data.status == "filled"
    bad = arrival("second", 8)
    if invalid == "duplicate":
        bad = arrival("first", 8)
    elif invalid == "tick":
        bad = replace(tick, recv_ns=8)
    elif invalid == "off_lot":
        bad = replace(bad, data=replace(bad.data, units=1))
    else:
        bad = replace(bad, data=replace(bad.data, sent_ns=9))
    with pytest.raises(ValueError, match="expected private|duplicate, early"):
        engine(bad)
    with pytest.raises(ValueError, match="clock reversal"):
        engine(arrival("second", 2))
    assert engine(arrival("second", 4))[0].data.status == "filled"
    assert engine(arrival("third", 4))[0].data.status == "missed"
    assert [fill.at for fill in engine.executions] == [3, 4]
