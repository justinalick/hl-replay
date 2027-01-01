"""A malformed account snapshot cannot count as an empty update batch."""

import json

import pytest

from test_feed import acct, capture_one


@pytest.mark.parametrize(
    "channel,field",
    [
        ("orderUpdates", None),
        ("userFills", "fills"),
        ("userFundings", "fundings"),
        ("userNonFundingLedgerUpdates", "nonFundingLedgerUpdates"),
    ],
)
@pytest.mark.parametrize("rows", [{}, "", []])
def test_capture_requires_an_array_of_events(channel, field, rows):
    data = {"user": acct, field: rows} if field else rows
    wire = json.dumps({"channel": channel, "data": data})
    trace = []
    # The socket raises ConnectionError on its second read. Only an actual
    # empty array is a successful observation that may reach that read.
    with pytest.raises(ConnectionError if rows == [] else ValueError):
        capture_one(wire, trace)
    assert [kind for kind, _ in trace] == ["connecting", "raw", "disconnected"]
    assert trace[1][1]["wire"] == wire
