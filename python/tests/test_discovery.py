from hyperghost.discovery import Tape, Quote, windows, lead_lag
import pytest


def series(values, delay=0):
    return Tape(Quote(i + delay, px, px + 1, 2, 3) for i, px in enumerate(values))


def test_direct_queries_must_not_round_into_the_next_receipt():
    t = 1_800_000_000_000_000_000
    tape = series([100, 120, 115], t - 1)
    assert tape.at(t - 1, 0).bid == 100
    with pytest.raises(ValueError):
        tape.at(float(t - 1), 0)
    with pytest.raises(ValueError):
        tape.change(t, 1.0, 1)


def test_trailing_change_cannot_read_the_next_quote():
    tape = series([100, 120, 115])
    with pytest.raises(ValueError):
        tape.change(1, -1, 1)
    assert tape.change(0, 1, 1) is None
    assert tape.change(1, 1, 1) > 0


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


def test_constant_nonzero_returns_have_no_correlation():
    # Each mid is exactly three percent of the previous mid. The three
    # identical returns can differ from their floating-point mean.
    flat_returns = series([999999.5, 29999.5, 899.5, 26.5])
    other = series([100, 102, 101, 103])
    for a, b in ((flat_returns, flat_returns), (flat_returns, other), (other, flat_returns)):
        assert lead_lag(a, b, [0], step=1, max_age=0)[0] == (3, None)
