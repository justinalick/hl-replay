import pytest

from hg_live.gateway import Instrument, outcomes, submit
from hg_live.strategy import Intent

sol = Instrument("SOL", 2, 2, 1)
c = "0x" + "f" * 32
order = Intent(c, -101, 1234500, 20, "desk")


def test_wire_and_disable(monkeypatch):
    monkeypatch.setenv("LIVE_TRADING", "true")
    w = sol.batch([order])["orders"][0]
    assert list(w) == list("abpsrtc")
    assert (w["p"], w["s"], w["b"]) == ("123.45", "1.01", False)
    assert sol.batch([order], replace_oids=[3])["modifies"][0]["oid"] == 3
    assert sol.cancel([3])["f"]
    assert sol.batch([Intent(c, 0, 0, 9, "desk", "cancel")])["type"] == "cancelByCloid"
    with pytest.raises(PermissionError):
        submit(w)
    with pytest.raises(ValueError):
        sol.batch([Intent(c, 100, 1234560, 9, "desk")])


def test_batch_outcomes():
    r = {
        "status": "ok",
        "response": {
            "data": {"statuses": [{"resting": {"oid": 4}}, {"error": "margin"}]}
        },
    }
    assert outcomes(r, 2) == (("resting", 4), ("error", "margin"))
    assert outcomes(r, 1) == (("unknown", None),)
    assert outcomes(None, 1) == (("unknown", None),)


@pytest.mark.parametrize("other", ["resting", "filled"])
def test_one_venue_order_cannot_confirm_two_batch_slots(other):
    rows = [{"resting": {"oid": 4}}, {other: {"oid": 4}}]
    reply = {"status": "ok", "response": {"data": {"statuses": rows}}}
    assert outcomes(reply, 2) == (("unknown", None),) * 2
    rows[1][other]["oid"] = 5
    assert outcomes(reply, 2) == (("resting", 4), (other, 5))
