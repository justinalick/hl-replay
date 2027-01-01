from hyperghost import Delays


def test_comparison_uses_settings_without_exporting_samples(monkeypatch):
    samples = [(100, "cancel", 3), (104, "alo", 5), (105, "taker", 1)]
    scenarios = [Delays(samples), Delays(samples), Delays(samples[::-1]),
                 Delays(samples, run_ms=10), Delays(samples, cancel=4),
                 Delays(cancel=1, alo=2, taker=3), Delays(cancel=1, alo=2, taker=3, run_ms=10)]
    settings = [s.to_dict() for s in scenarios]

    def no_copy(self):
        raise AssertionError("equality exported the full sample log")

    monkeypatch.setattr(Delays, "to_dict", no_copy)
    for a, x in zip(scenarios, settings):
        for b, y in zip(scenarios, settings):
            assert (a == b) == (x == y)
        assert a != x
