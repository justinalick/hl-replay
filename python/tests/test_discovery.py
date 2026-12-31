from hyperghost.discovery import Tape, Quote, windows, lead_lag
import pytest


def series(values, delay=0):
    return Tape(Quote(i + delay, px, px + 1, 2, 3) for i, px in enumerate(values))


def test_recovers_one_tick_delay_without_future_quotes():
    x = [100, 103, 99, 101, 115]
    a, b = series(x), series(x, 1)
    assert b.at(0, 1) is None
    assert lead_lag(a, b, [0, 1], step=1, max_age=1)[1] == pytest.approx((4, 1))


def test_window_requires_size_and_survives_latency():
    a, b = series([100] * 6), series([101, 103, 103, 103, 102, 100])
    assert windows(a, b, size=2, cost=1, max_age=2, latency=1) == [(1, 3)]
    assert not windows(a, b, size=3, cost=1, max_age=2)


def test_decimal_break_even_is_not_an_executable_edge():
    buy = series([99] * 4)
    sell = series([100.2, 100.20000001, 100.2, 100.2])
    # Only the second quote clears the stated round-trip cost.
    assert windows(buy, sell, size=1, cost=0.2, max_age=1) == [(1, 2)]
    assert windows(buy, sell, size=1, cost=0.2, max_age=1, latency=1) == []
