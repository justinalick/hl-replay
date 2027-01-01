"""A delay log must always serialize the model used for draws."""

import json

import pytest

from hyperghost import Delays


def test_configuration_cannot_drift_from_native_draws():
    d = Delays([(100, "alo", 3), (200, "alo", 5)], cancel=2, taker=4)
    saved = d.describe()
    with pytest.raises(TypeError):
        d.constant["cancel"] = 9
    with pytest.raises(TypeError):
        d.samples[0] = (100, "alo", 17)
    for name in ("samples", "run_ms", "constant"):
        with pytest.raises(AttributeError):
            setattr(d, name, None)

    restored = Delays.from_dict(json.loads(json.dumps(d.to_dict())))
    assert restored.describe() == saved == d.describe()
    for seed in range(20):
        for action in ("cancel", "alo", "taker"):
            assert restored.draw(seed, 123, action) == d.draw(seed, 123, action)
