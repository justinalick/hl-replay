"""JSON numbers cannot silently change private account quantities."""

import json

import pytest

from test_feed import capture_one, msg


@pytest.mark.parametrize(
    "field,value",
    [("sz", "1.2500000000000000001"), ("fee", "90071992.54740991"),
     ("closedPnl", "-1e-400"), ("fee", "NaN"), ("fee", "1e400")],
)
def test_inexact_wire_number_stays_raw(field, value):
    original = msg["data"]["fills"][0][field]
    wire = json.dumps(msg).replace(json.dumps(original), value, 1)
    trace = []
    with pytest.raises(ValueError):
        capture_one(wire, trace)
    assert [kind for kind, _ in trace] == ["connecting", "raw", "disconnected"]
    assert trace[1][1]["wire"] == wire


def test_ordinary_numeric_amount_matches_wire_string():
    wire = json.dumps(msg).replace('"1.25"', "1.25").replace('"-0.01"', "-1e-2")
    trace = []
    with pytest.raises(ConnectionError):
        capture_one(wire, trace)
    assert trace[2][0] == "private"
    assert (trace[2][1]["qty"], trace[2][1]["fee"]) == (-125, -1000000)


@pytest.mark.parametrize("channel", ["pong", "subscriptionResponse", "userFills"])
def test_unconsumed_precision_does_not_end_capture(channel):
    value = "90071992.54740991"
    if channel == "userFills":
        wire = json.dumps(msg).replace('"sz":', f'"extra": {value}, "sz":')
    else:
        wire = '{"channel":"' + channel + '","data":{"extra":' + value + '}}'
    trace = []
    with pytest.raises(ConnectionError):
        capture_one(wire, trace)
    private = [event for kind, event in trace if kind == "private"]
    assert [event["qty"] for event in private] == ([-125] if channel == "userFills" else [])


def test_inexact_amount_in_a_nested_ledger_delta_is_not_projected():
    data = dict(
        user=msg["data"]["user"],
        nonFundingLedgerUpdates=[
            dict(hash="abc", time=1, delta=dict(type="deposit", usdc="marker"))
        ],
    )
    raw = json.dumps(dict(channel="userNonFundingLedgerUpdates", data=data))
    trace = []
    with pytest.raises(ValueError):
        capture_one(raw.replace('"marker"', '90071992.54740991'), trace)
    assert [kind for kind, _ in trace] == ["connecting", "raw", "disconnected"]
