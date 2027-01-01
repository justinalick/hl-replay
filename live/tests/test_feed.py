import asyncio
import json

import pytest

from hg_live.feed import capture, normalize, subscriptions
from hg_live.gateway import Instrument

acct = "0x" + "1" * 40
m = Instrument("SOL", 2, 2, 1)
fill = dict(
    side="A",
    coin="SOL",
    sz="1.25",
    px="100",
    oid=9,
    tid=55,
    fee="-0.01",
    feeToken="USDC",
    crossed=False,
    closedPnl="1",
    time=100,
)
msg = {"channel": "userFills", "data": dict(user=acct, fills=[fill], isSnapshot=True)}


def test_normalize():
    (f,) = normalize(msg, acct, m)
    assert (f["qty"], f["fee"], f["pnl"]) == (-125, -1000000, 100000000)
    with pytest.raises(ValueError):
        list(normalize(msg, "0x" + "0" * 40, m))
    assert len(list(subscriptions(acct))) == 5


def capture_one(wire, trace):

    class Socket:
        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            pass

        async def send(self, payload):
            assert json.loads(payload)["method"] == "subscribe"

        async def recv(self):
            if any(k == "raw" for k, _ in trace):
                raise ConnectionError
            return wire

    asyncio.run(
        capture(
            acct,
            m,
            lambda k, v: trace.append((k, v)),
            lambda reason: trace.append((reason, None)),
            connect=lambda *a, **kw: Socket(),
        )
    )


def test_capture_order_and_disconnect():
    trace = []
    with pytest.raises(ConnectionError):
        capture_one(json.dumps(msg), trace)
    assert [k for k, _ in trace] == ["connecting", "raw", "private", "disconnected"]


@pytest.mark.parametrize(
    "wire",
    [
        json.dumps(msg).replace('"sz": "1.25"', '"sz": "1.25", "sz": "0.01"'),
        json.dumps(msg).replace('"user":', '"user": "other", "user":'),
    ],
)
def test_capture_retains_ambiguous_wire_without_projecting_it(wire):
    trace = []
    with pytest.raises(ValueError, match="duplicate"):
        capture_one(wire, trace)
    assert [k for k, _ in trace] == ["connecting", "raw", "disconnected"]
    assert trace[1][1]["wire"] == wire


def test_account_events():
    def read(channel, **data):
        return list(
            normalize(dict(channel=channel, data=dict(user=acct, **data)), acct, m)
        )[0]

    assert (
        read(
            "clearinghouseState",
            clearinghouseState=dict(
                assetPositions=[dict(position=dict(coin="SOL", szi="-1.2"))],
                marginSummary=dict(accountValue="100"),
                time=1,
            ),
        )["position"]
        == -120
    )
    assert (
        read(
            "userNonFundingLedgerUpdates",
            nonFundingLedgerUpdates=[
                dict(hash="abc", delta=dict(type="deposit", usdc="1.0"), time=1)
            ],
        )["tx"]
        == "abc"
    )
    assert (
        read("userFundings", fundings=[dict(time=1, coin="SOL", usdc="-0.01")])[
            "amount"
        ]
        == -1000000
    )


@pytest.mark.parametrize("coins", [("BTC",), ("SOL", "BTC"), ("SOL", "SOL")])
def test_balance_cannot_hide_another_position(coins):
    state = {
        "assetPositions": [
            {"position": {"coin": coin, "szi": str(i + 1)}}
            for i, coin in enumerate(coins)
        ],
        "marginSummary": {"accountValue": "100"},
        "time": 1,
    }
    message = {
        "channel": "clearinghouseState",
        "data": {"user": acct, "clearinghouseState": state},
    }
    with pytest.raises(ValueError, match="position"):
        list(normalize(message, acct, m))
    state["assetPositions"] = []
    assert next(normalize(message, acct, m))["position"] == 0


@pytest.mark.parametrize(
    "token",
    ["1.25000000000000001", "1e-400", "1e400", "NaN", "Infinity"],
)
def test_wire_fee_must_not_round_before_grid_validation(token):
    wire = json.dumps(msg).replace('"fee": "-0.01"', '"fee": ' + token)
    trace = []
    with pytest.raises(ValueError):
        capture_one(wire, trace)
    assert [k for k, _ in trace] == ["connecting", "raw", "disconnected"]
    assert trace[1][1]["wire"] == wire


@pytest.mark.parametrize("token", ["-0.01", "-1e-2"])
def test_exact_numeric_fee_matches_quoted_wire(token):
    trace = []
    with pytest.raises(ConnectionError):
        capture_one(json.dumps(msg).replace('"fee": "-0.01"', '"fee": ' + token), trace)
    assert trace[2] == ("private", next(normalize(msg, acct, m)))
