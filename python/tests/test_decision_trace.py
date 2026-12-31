from pathlib import Path

import pytest


@pytest.fixture
def trace(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import decision_trace
    return decision_trace


def frame(t, delay):
    return dict(scheduled=t, chain=t-10, write=t, receipt=t+1, applied=t+2,
                decode=t+3, decision=t+delay, uncrossed=True)


def test_backlog_and_rejections(trace):
    rows = [frame(100, 25), frame(110, 16), frame(120, 7)]
    r = trace.score(rows, 30, 30)
    assert r["high_water_blocks"] == 3
    assert r["longest_drain"] == 27
    assert r["longest_blackout"] == 25
    assert r["accepted_uncrossed"] == 2
    assert r["rejected_fraction"] == pytest.approx(1/3)
    assert r["stages"]["schedule_to_decision"]["p50"] == 16


def test_loss_and_reversal(trace):
    rows = [frame(100, 4), frame(110, 2), {"scheduled": 120}]
    r = trace.score(rows, 50, 50)
    assert r["missing"] == r["clock_reversals"] == r["undrained"] == 1
    assert r["accepted"] == 1 and r["opportunities"] == 3
    assert r["longest_drain"] is None
    assert r["stages"]["apply"]["n"] == 1


def test_tails(trace):
    assert trace.distribution([])["max"] is None
    assert trace.distribution(range(99999))["p99.9_provisional"]
    d = trace.distribution(range(100000))
    assert not d["p99.9_provisional"] and d["p99.9"] == 99899


def test_calibration(trace):
    plan = dict(strategy="fixture", coin="SOL", end_height=90, clear_to=2,
                horizon_ns={"2": [120, 100, 170]}, receipt_gaps_ns=[10, 30], outbound_ns=20)
    assert trace.calibrate(plan, "SOL", 100) == (80, 30)
    for bad in (dict(end_height=100), dict(coin="BTC"), dict(clear_to=None),
                dict(outbound_ns=101), dict(receipt_gaps_ns=[0])):
        with pytest.raises(ValueError):
            trace.calibrate({**plan, **bad}, "SOL", 100)


def test_trace_keeps_last_reliable_decision_across_clock_reversals(trace):
    rows = [frame(100, 40), frame(110, 10), frame(120, 10), frame(130, 15)]
    report = trace.score(rows, 100, 100)
    assert [r["accepted"] for r in rows] == [True, False, False, True]
    assert report["clock_reversals"] == 2
