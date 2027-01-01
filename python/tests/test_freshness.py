from types import SimpleNamespace

import pytest

from hyperghost import freshness


@pytest.fixture
def clock(monkeypatch):
    c = SimpleNamespace(now=100, mono=10)
    monkeypatch.setattr(freshness, "time", SimpleNamespace(
        time_ns=lambda: c.now, monotonic_ns=lambda: c.mono))
    return c


@pytest.fixture
def guard(clock):
    return freshness.FrameGuard(max_age_ns=10, max_silence_ns=5, max_unverified=2)


def frame(h=1, stamp=95, distance=2, reset=False, serving=True):
    return dict(block=h, block_time_ns=stamp, reset=reset,
                health=dict(serving=serving, blocks_since_verified=distance))


def test_silence(clock, guard):
    assert guard.reason() == "no_frame"
    guard.observe(frame())
    clock.mono += 5
    guard.observe(frame(None))
    assert guard.reason() is None
    clock.mono += 1
    assert guard.reason() == "silent"
    # Receipt restarts silence. The unchanged timestamp is now 11 ns old.
    guard.observe(frame(2))
    assert guard.reason() == "stale"
    guard.observe(frame(3, stamp=100))
    assert guard.reason() is None


def test_rollback_does_not_extend_lifetime(clock, guard):
    guard.observe(frame(stamp=90))
    clock.now -= 2
    clock.mono += 1
    assert guard.reason() == "stale"
    guard.observe(frame(None))
    assert guard.reason() == "stale"


@pytest.mark.parametrize("bad,reason", [
    (frame(stamp=89), "stale"), (frame(stamp=101), "future"),
    (frame(distance=3), "unverified"), (frame(distance=None), "invalid_poll"),
    (frame(serving=False), "not_serving"), ({}, "invalid_poll"),
])
def test_refuse(guard, bad, reason):
    guard.observe(bad)
    assert guard.reason() == reason


@pytest.mark.parametrize("height", [0, 1, 3])
def test_gap_latches(guard, height):
    guard.observe(frame())
    guard.observe(frame(height))
    assert guard.reason() == "sequence"
    guard.observe(frame(2))
    assert guard.reason() == "needs_reset"
    guard.observe(frame(None, reset=True))
    assert guard.reason() == "no_frame"
    guard.observe(frame(20))
    assert guard.reason() is None


def test_resync(guard):
    guard.observe(frame())
    guard.observe(frame(None, serving=False, reset=True))
    guard.observe(frame(2))
    assert guard.reason() == "needs_reset"
    guard.observe(frame(50, reset=True))
    assert guard.reason() is None


@pytest.mark.parametrize("bad", [-1, True, float("nan"), 1.2])
def test_limits(bad):
    with pytest.raises(ValueError):
        freshness.FrameGuard(max_age_ns=bad, max_silence_ns=1, max_unverified=1)


def test_rollback_after_timer_check_does_not_extend_lifetime(clock, guard):
    guard.observe(frame(stamp=95))
    clock.now, clock.mono = 105, 11
    assert guard.reason() is None  # Age is exactly the allowed 10 ns.
    clock.now, clock.mono = 103, 12
    guard.observe(frame(None))
    assert guard.reason() == "stale"
    guard.observe(frame(2, stamp=103))
    assert guard.reason() is None


def test_new_height_cannot_rejuvenate_old_exchange_time(clock, guard):
    guard.observe(frame(stamp=95))
    clock.now, clock.mono = 105, 11
    assert guard.reason() is None
    # Two more ns passed, but exchange time advanced by only one. A wall
    # rollback at the exact arrival of the new block cannot hide this.
    clock.now, clock.mono = 103, 13
    guard.observe(frame(2, stamp=96))
    assert guard.reason() == "stale"
    guard.observe(frame(3, stamp=103))
    assert guard.reason() is None
    # The conservative upper bound does not validate a future timestamp.
    guard.observe(frame(4, stamp=104))
    assert guard.reason() == "future"


def test_receipt_cannot_move_the_elapsed_time_anchor_backwards(clock, guard):
    guard.observe(frame())
    clock.mono = 9
    guard.observe(frame(2, stamp=99))
    assert guard.reason() == "clock"
    clock.mono = 11
    guard.observe(frame(3, stamp=99))
    assert guard.reason() is None


def test_a_corrected_clock_step_blocks_for_one_age_limit_only(clock, guard):
    guard.observe(frame(stamp=100))
    # The host clock runs 50 ns ahead for one check, then is set right.
    clock.now, clock.mono = 151, 11
    assert guard.reason() == "stale"
    for i in range(2, 30):
        clock.now, clock.mono = 100 + i, 10 + i
        guard.observe(frame(i, stamp=100 + i))
        assert guard.reason() == ("stale" if clock.mono <= 21 else None)
    # The new anchor still carries elapsed time across a later step back.
    clock.now, clock.mono = 125, 44
    guard.observe(frame(30, stamp=123))
    assert guard.reason() == "stale"


@pytest.mark.parametrize("already_silent", [False, True])
def test_silence_check_retains_the_wall_clock_for_the_next_block(clock, guard, already_silent):
    guard.observe(frame(stamp=100))
    if already_silent:
        clock.now, clock.mono = 106, 16
        assert guard.reason() == "silent"
    clock.now, clock.mono = 112, 17
    assert guard.reason() == "silent"
    # Only one ns passed after seeing 112. A newly delivered block
    # stamped 102 is too old even though the host wall clock went back.
    clock.now, clock.mono = 106, 18
    guard.observe(frame(2, stamp=102))
    assert guard.reason() == "stale"
    guard.observe(frame(3, stamp=103))
    assert guard.reason() is None
