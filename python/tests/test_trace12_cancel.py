"""A terminal state can be followed by a distinct late cancel response."""

import hyperghost as hg
import pytest
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("tif,price,status,reason", [
    ("ioc", 500_000, "expired", "ioc_residual"),
    ("alo", 2_000_000, "rejected", "post_only_cross"),
    ("ioc", 2_000_000, "filled", "execution"),
])
def test_late_miss_reports_the_new_information(tif, price, status, reason):
    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], latency=2, hooks=[trace])
    assert desk.step()
    key = desk.submit("BTC", "bid", price, 100, tif)
    assert desk.step()
    desk.cancel(key)
    assert desk.step() and desk.states[key].status == status
    assert trace.rows[-1]["reason"] == reason
    assert desk.step() and desk.states[key].cancel_missed
    miss = trace.rows[-1]
    assert miss["before"]["status"] == miss["after"]["status"] == status
    assert miss["before"]["cancel_missed"] is False
    assert miss["after"]["cancel_missed"] is True
    assert miss["reason"] == "cancel_missed"
    assert miss["fills"] == []


@pytest.mark.parametrize("tif,price,reason", [
    ("alo", 2_000_000, "post_only_cross"),
    ("ioc", 500_000, "ioc_residual"),
    ("ioc", 2_000_000, "execution"),
])
def test_same_cut_miss_preserves_the_terminal_transition(tif, price, reason):
    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], latency=2, hooks=[trace])
    assert desk.step()
    key = desk.submit("BTC", "bid", price, 100, tif)
    desk.cancel(key)
    assert desk.step() and desk.step()
    row = trace.rows[-1]
    assert row["before"]["status"] == "pending"
    assert row["after"]["cancel_missed"] is True
    assert row["reason"] == reason
