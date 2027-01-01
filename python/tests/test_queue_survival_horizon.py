from fractions import Fraction as F

from hyperghost import queue_survival as qs


def estimate(model, horizon, asof=100):
    return model.estimate(
        asof=asof, age=0, ahead=0, regime="quiet", horizon=horizon, min_samples=1
    )


def test_future_exits_stay_at_risk_without_sorting_their_timestamps(monkeypatch):
    samples = [
        qs.Sample(i, 0, 0, 0, "quiet", i, "cancel" if i else "fill")
        for i in range(1000)
    ]
    model = qs.Survival(samples)
    lengths = []

    def observe(items):
        result = sorted(items)
        lengths.append(len(result))
        return result

    monkeypatch.setattr(qs, "sorted", observe, raising=False)
    assert estimate(model, 1, asof=1000) == qs.Estimate(
        1000, F(1, 1000), F(1, 1000), F(998, 1000), F(999, 1000), None
    )
    assert all(n <= 2 for n in lengths)


def test_censors_change_the_next_risk_set_but_not_the_survival_area():
    model = qs.Survival([
        qs.Sample(i, 0, 0, 0, "quiet", t, outcome)
        for i, (t, outcome) in enumerate([
            (1, "fill"), (2, "censored"), (3, "cancel"), (3, "censored"), (8, "fill")
        ])
    ])
    assert estimate(model, 3) == qs.Estimate(5, F(1, 5), F(4, 15), F(8, 15), F(13, 5), None)
    # As of 5 the last order is censored exactly at the horizon.
    assert estimate(model, 5, asof=5).restricted_mean_ns == F(11, 3)
    assert estimate(model, 6, asof=5) is None
    # A final fill exhausts the risk set with no remaining survival mass.
    assert estimate(model, 10).median_exit_ns == 8
