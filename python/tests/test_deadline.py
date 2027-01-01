import threading
import time

import pytest

from hyperghost.deadline import DecisionGate


class Clock:
    now = 100
    mono = 10

    def time_ns(self):
        return self.now

    def monotonic_ns(self):
        return self.mono


def snapshot(height=1):
    return dict(channel="l4Book", data={"Snapshot": dict(coin="SOL", height=height)})


def end(h=1, g=1, seq=1, t=99, distance=1, reset=True):
    return dict(channel="blockEnd", data=dict(
        height=h, generation=g, sequence=seq, timeNs=str(t),
        blocksSinceVerified=distance, reset=reset))


def make(sink=lambda event: True):
    log = []
    gate = DecisionGate(["SOL"], sink, log.append, clock=Clock(), max_age_ns=10,
                        max_silence_ns=5, max_unverified=3, interval_ns=1)
    gate.observe(snapshot())
    gate.observe(end())
    return gate, log


@pytest.mark.parametrize("message", [
    end(1, 1, 2, reset=False), end(2, 1, 1, reset=False),
    end(2, 0, 2, reset=False), end(2, 2, 2), end(2, 1, 2, 101, reset=False),
    end(2, 1, 2, 90, reset=False), end(2, 1, 2, distance=4, reset=False),
    end(2, 1, 2, t="x", reset=False), dict(channel="error", data="STOPPED"),
    dict(channel="status", data={"serving": False}), snapshot(1), {},
])
def test_invalid_frames(message):
    gate, log = make()
    assert gate.eligible() == (1, 1, 1)
    gate.observe(message)
    assert gate.eligible() is None
    assert log[-2]["kind"] == "inhibit" and log[-1]["ok"]


def test_quiet_block_partial_and_reset():
    gate, _ = make()
    gate.observe(end(2, 1, 2, reset=False))
    assert gate.eligible() == (1, 2, 2)
    gate.observe(dict(channel="l4Book", data={"Updates": dict(coin="SOL", height=3)}))
    assert gate.eligible() is None
    gate.observe(end(3, 1, 3, reset=False))
    assert gate.eligible() == (1, 3, 3)
    gate.observe(dict(channel="error", data="STOPPED"))
    gate.observe(end(4, 2, 0))
    assert gate.eligible() is None
    gate.observe(snapshot(1))
    gate.observe(end(5, 2, 0))
    assert gate.eligible() is None
    gate.observe(snapshot(5))
    gate.observe(end(5, 2, 0))
    assert gate.eligible() == (2, 0, 5)


@pytest.mark.parametrize("height", [4, 5])
def test_startup_updates_must_follow_their_market_snapshot(height):
    requests = []
    gate = DecisionGate(["SOL"], lambda event: requests.append(event) is None, [].append,
                        clock=Clock(), max_age_ns=10, max_silence_ns=5,
                        max_unverified=3, interval_ns=1)
    gate.observe(snapshot(5))
    gate.observe(dict(channel="l4Book", data={"Updates": dict(coin="SOL", height=height)}))
    gate.observe(end(6, 1, 9))
    assert gate.eligible() is None
    assert requests[-1]["reason"] == "invalid_stream"
    assert all(entry["kind"] != "recover" for entry in requests)


def test_blocks_pass_while_subscribing():
    def update(height):
        return dict(channel="l4Book", data={"Updates": dict(coin="SOL", height=height)})

    def fresh():
        return DecisionGate(["SOL"], lambda event: True, [].append, clock=Clock(), max_age_ns=10,
                            max_silence_ns=5, max_unverified=3, interval_ns=1)

    gate = fresh()
    for message in (snapshot(1), update(3), update(4), end(6, 1, 9)):
        gate.observe(message)
    assert gate.eligible() == (1, 9, 6)
    # From the first marker on, two updates of one market need a marker between.
    gate.observe(update(7))
    gate.observe(update(8))
    assert gate.eligible() is None

    for messages in ((snapshot(1), update(4), update(4), end(6)),
                     (snapshot(1), update(7), end(6)), (snapshot(7), end(6))):
        gate = fresh()
        for message in messages:
            gate.observe(message)
        assert gate.eligible() is None


def test_wall_step():
    gate, _ = make()
    gate.clock.now = 80
    assert gate.eligible() is None
    gate.clock.now = 100
    assert gate.eligible() is None


@pytest.mark.parametrize("failure", ["recover", "ack", "expired"])
def test_recording_failure_stops_recovery_and_inhibits_supervisor(failure):
    sent = []

    def record(entry):
        if ((failure == "recover" and entry["kind"] == "recover")
                or (failure == "ack" and entry["kind"] == "ack" and sent[-1]["kind"] == "recover")
                or (failure == "expired" and entry.get("reason") == "expired")):
            raise OSError("journal full")

    gate = DecisionGate(["SOL"], lambda e: sent.append(e) is None, record, clock=Clock(),
                        max_age_ns=10, max_silence_ns=5, max_unverified=3, interval_ns=1)
    gate.observe(snapshot())
    gate.observe(end())
    if failure == "expired":
        assert gate.eligible() is not None
        gate.clock.mono += 5
    assert gate.eligible() is None
    assert sent[-1]["kind"] == "inhibit" and sent[-1]["reason"] == "record_failed"
    assert gate.failed
    if failure == "recover":
        assert all(e["kind"] != "recover" for e in sent)
    count = len(sent)
    gate.observe(end(2, 1, 2, reset=False))
    assert len(sent) == count and gate.eligible() is None


def test_closing_after_a_recording_failure_inhibits_again():
    sent = []

    def sink(event):
        sent.append((event["id"], event["kind"], event["reason"]))
        return event["reason"] != "record_failed"

    def record(entry):
        if entry["kind"] == "recover":
            raise OSError("journal full")

    # The supervisor misses the emergency inhibit too.
    with DecisionGate(["SOL"], sink, record, clock=Clock(), max_age_ns=10,
                      max_silence_ns=5, max_unverified=3, interval_ns=1) as gate:
        gate.observe(snapshot())
        gate.observe(end())
        assert sent[-1][1:] == ("inhibit", "record_failed")
    assert sent[-1][1:] == ("inhibit", "closed")
    assert gate.eligible() is None and gate.reason == "record_failed"
    assert [i for i, _, _ in sent] == sorted({i for i, _, _ in sent})


def test_no_ack_latches():
    gate, log = make(lambda event: event["kind"] != "recover")
    assert gate.eligible() is None
    assert any(e["kind"] == "ack" and not e["ok"] for e in log)
    gate.observe(end(2, 1, 2, reset=False))
    assert gate.eligible() is None


def test_reader_stall_expires_without_reader_calls():
    expired = threading.Event()
    log = []

    def risk(event):
        if event["reason"] == "expired":
            expired.set()
        return True

    with DecisionGate(["SOL"], risk, log.append, max_age_ns=2_000_000_000,
                      max_silence_ns=50_000_000, interval_ns=1_000_000,
                      max_unverified=10) as gate:
        gate.observe(snapshot())
        gate.observe(end(t=time.time_ns()))
        assert expired.wait(3)
        assert gate.eligible() is None
    assert [x["kind"] for x in log[::2]] == ["inhibit", "inhibit", "recover", "inhibit", "inhibit"]
    assert all(x["kind"] == "ack" for x in log[1::2])


@pytest.mark.parametrize("raises", [False, True])
def test_expiry_without_ack_cannot_recover_in_same_observation(raises):
    requests = []

    def sink(event):
        requests.append(event["kind"])
        if event["reason"] == "expired":
            if raises:
                raise TimeoutError
            return False
        return True

    gate, log = make(sink)
    assert gate.eligible() == (1, 1, 1)
    # The reader, rather than the watchdog, notices expiry just as a fresh
    # marker arrives. The risk supervisor has not acknowledged the stop.
    gate.clock.mono += 5
    gate.observe(end(2, 1, 2, reset=False))
    gate.observe(end(3, 1, 3, reset=False))
    assert gate.eligible() is None
    assert requests == ["inhibit", "inhibit", "recover", "inhibit"]
    assert log[-2]["reason"] == "expired" and not log[-1]["ok"]
    assert gate.reason == "unacknowledged"


@pytest.mark.parametrize("field,delta", [("mono", 5), ("now", 9), ("mono", -1), ("now", -2)])
def test_recovery_rechecks_clock_after_record(field, delta):
    sent, log = [], []
    clock = Clock()

    def record(event):
        log.append(event)
        if event["kind"] == "recover":
            setattr(clock, field, getattr(clock, field) + delta)

    gate = DecisionGate(["SOL"], lambda e: sent.append(e) is None, record, clock=clock,
                        max_age_ns=10, max_silence_ns=5, max_unverified=3, interval_ns=1)
    gate.observe(snapshot())
    gate.observe(end())
    assert all(e["kind"] == "inhibit" for e in sent)
    assert gate.eligible() is None and not gate.failed
    assert log[-3]["skipped"] == sent[-1]["reason"]
    assert log[-4]["deadline_ns"] == 15 and log[-4]["expires_wall_ns"] == 109


def test_reversed_chain_time_invalidates_a_fresh_marker_sequence():
    gate, log = make()
    # Equal timestamps on consecutive heights are valid.
    gate.observe(end(2, 1, 2, t=99, reset=False))
    assert gate.eligible() == (1, 2, 2)
    # Both timestamps fit the age budget, but the source clock went back.
    gate.observe(end(3, 1, 3, t=98, reset=False))
    assert gate.eligible() is None
    assert log[-2]["reason"] == "invalid_stream"
    gate.observe(end(4, 1, 4, t=100, reset=False))
    assert gate.eligible() is None
    gate.observe(snapshot(4))
    gate.observe(end(4, 2, 0, t=100))
    assert gate.eligible() == (2, 0, 4)


def test_wall_rollback_cannot_restore_time_spent_on_a_marker():
    gate, log = make()
    gate.clock.now, gate.clock.mono = 108, 11
    assert gate.eligible() == (1, 1, 1)  # 9 ns old with a 10 ns limit.
    gate.clock.now, gate.clock.mono = 103, 12
    assert gate.eligible() is None
    assert log[-2]["reason"] == "expired"


def test_next_marker_cannot_renew_an_old_stamp_after_a_clock_step():
    gate, _ = make()
    gate.clock.now, gate.clock.mono = 108, 11
    assert gate.eligible() == (1, 1, 1)
    gate.clock.now, gate.clock.mono = 103, 13
    gate.observe(end(2, 1, 2, t=100, reset=False))
    assert gate.eligible() is None
    gate.observe(end(3, 1, 3, t=103, reset=False))
    assert gate.eligible() == (1, 3, 3)


def test_corrected_clock_allows_fresh_markers_after_one_age_budget():
    gate, _ = make()
    gate.clock.now, gate.clock.mono = 150, 11
    assert gate.eligible() is None
    gate.clock.now, gate.clock.mono = 102, 12
    gate.observe(end(2, 1, 2, t=102, reset=False))
    assert gate.eligible() is None
    gate.clock.now, gate.clock.mono = 112, 22
    gate.observe(end(3, 1, 3, t=112, reset=False))
    assert gate.eligible() == (1, 3, 3)


def test_monotonic_check_cannot_run_backward_during_wall_rollback():
    gate, _ = make()
    gate.clock.mono = 13
    assert gate.eligible() == (1, 1, 1)
    gate.clock.mono = 12
    assert gate.eligible() is None
    assert gate.reason == "clock"
