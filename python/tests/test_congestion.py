from dataclasses import replace

import pytest
from hyperghost.congestion import Conditions, Episode, Model


def episode(t, busy):
    delay = 80 if busy else 2
    return Episode(
        "alo",
        Conditions(t - 1, 20 if busy else 1, 9 if busy else 0),
        t,
        t + 200,
        delay,
        delay,
        delay,
        delay,
        delay,
        delay,
        cancel_status="lost_race" if busy else "ok",
        hedge_status="rejected" if busy else "ok",
    )


def model(rows):
    return Model(rows, cutoff_ns=1000, load=10, volatility=5, min_samples=2, run_ns=100)


def test_holdout_preserves_stress_and_shared_failures():
    m = model([episode(t, b) for b in (True, False) for t in (200, 600)])
    day = 86400 * 10**9
    report = m.evaluate(
        [episode(day + t, b) for t in range(1, 31) for b in (True, False)], seed=7
    )
    for busy, delay in [(True, 80), (False, 2)]:
        cell = report["alo", busy, busy]
        assert cell["observed"] == cell["sampled"]
        assert cell["sampled"]["cancel"]["p99_ns"] == delay
        assert cell["sampled"]["joint_cancel_hedge_failures"] == (30 if busy else 0)
    c = Conditions(1000, 11, 9)
    assert m.draw("alo", c, 1100, seed=2) == m.draw("alo", c, 1150, seed=2)
    assert m.draw("cancel", c, 1100, seed=2) is None


def test_censoring_and_lookahead():
    row = replace(
        episode(100, True),
        cancel=None,
        cancel_status="censored",
        hedge=None,
        hedge_status="missing",
        hedge_ack=None,
    )
    m = model([row])
    info = m.describe("alo", row.conditions, 1001)
    assert (
        info["abstain"] and info["attempts"] == info["cancel_status"]["censored"] == 1
    )
    assert info["hedge"]["p99_ns"] is None
    with pytest.raises(ValueError):
        model([episode(900, True)])
    with pytest.raises(ValueError):
        m.draw("alo", Conditions(1001, 11, 9), 1001, seed=1)
    with pytest.raises(ValueError):
        replace(row, conditions=Conditions(100, 1, 0))


def test_mixed_outcomes_are_sampled_as_one_unit():
    first = episode(100, False)
    second = replace(
        episode(400, False),
        cancel=55,
        hedge=60,
        cancel_status="lost_race",
        hedge_status="rejected",
    )
    m = model([first, second])
    draws = [m.draw("alo", first.conditions, 1100, seed=i) for i in range(40)]
    assert set(draws) == {first, second}
    assert draws == [m.draw("alo", first.conditions, 1199, seed=i) for i in range(40)]
    assert m.describe("alo", first.conditions, 1100)["joint_cancel_hedge_failures"] == 1
