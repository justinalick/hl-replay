from types import SimpleNamespace

from hyperghost.deadline import DecisionGate


def marker(height, stamp):
    return dict(channel="blockEnd", data=dict(
        generation=1, sequence=height, height=height, timeNs=str(stamp),
        blocksSinceVerified=0, reset=height == 1))


def silent_gate():
    clock = SimpleNamespace(wall=100, mono=10)
    clock.time_ns = lambda: clock.wall
    clock.monotonic_ns = lambda: clock.mono
    sent = []
    gate = DecisionGate(["SOL"], lambda e: sent.append(e) is None, [].append,
                        clock=clock, max_age_ns=10, max_silence_ns=5,
                        max_unverified=0, interval_ns=1)
    gate.observe(dict(channel="l4Book", data={"Snapshot": dict(coin="SOL", height=1)}))
    gate.observe(marker(1, 100))
    assert gate.eligible() == (1, 1, 1)
    clock.wall, clock.mono = 105, 15
    assert gate.eligible() is None and gate.reason == "expired"
    return gate, clock, sent


def test_watchdog_after_silence_keeps_age_evidence_for_recovery():
    gate, clock, sent = silent_gate()
    clock.wall, clock.mono = 112, 17
    assert gate.eligible() is None
    clock.wall, clock.mono = 106, 18
    # At least 113 on the clock seen by the watchdog. Age 10 is expired.
    gate.observe(marker(2, 103))
    assert gate.eligible() is None
    assert [e["key"] for e in sent if e["kind"] == "recover"] == [(1, 1, 1)]
    gate.observe(marker(3, 104))
    assert gate.eligible() == (1, 3, 3)


def test_watchdog_after_silence_keeps_monotonic_high_water_mark():
    gate, clock, _ = silent_gate()
    clock.wall, clock.mono = 107, 17
    assert gate.eligible() is None
    clock.mono = 16
    gate.observe(marker(2, 107))
    assert gate.eligible() is None
    clock.mono = 17
    gate.observe(marker(3, 107))
    assert gate.eligible() == (1, 3, 3)
