from fractions import Fraction as F
from hyperghost.queue_survival import Sample, Survival
import pytest


def test_censoring_competing_risk_and_age():
    data = [
        Sample(i, 10, 2, 4, "fast", t, out)
        for i, (t, out) in enumerate(
            [(11, "fill"), (11, "censored"), (12, "cancel"), (20, "fill")]
        )
    ]
    s = Survival(data, [5])
    k = dict(age=2, ahead=3, regime="fast", min_samples=2)
    p = s.estimate(asof=15, horizon=5, **k)
    assert (p.count, p.filled, p.canceled, p.surviving) == (
        4,
        F(1, 4),
        F(3, 8),
        F(3, 8),
    )
    assert p.median_exit_ns == 2 and p.restricted_mean_ns == F(23, 8)
    assert s.estimate(asof=15, horizon=6, **k) is None
    assert s.estimate(asof=25, horizon=10, **k).filled == F(5, 8)
    with pytest.raises(ValueError):
        Survival(data * 2)
