import pytest

from hyperghost import Delays


@pytest.mark.parametrize("action", ["alo", "cancel", "taker"])
def test_flags_are_not_fixed_delays(action):
    constants = dict(alo=1, cancel=2, taker=3)
    assert Delays.from_dict(constants).to_dict() == constants
    constants[action] = True
    with pytest.raises(TypeError, match=action):
        Delays.from_dict(constants)
