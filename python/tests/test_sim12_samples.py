"""An empirical delay must never land earlier by silent truncation."""
import pytest
from hyperghost import Delays


@pytest.mark.parametrize("sent,blocks", [(1, 1.99), (0.7, 2), (-0.5, 2), (True, 1), (0, True)])
def test_measured_delays_refuse_fractions_and_flags(sent, blocks):
    with pytest.raises((TypeError, ValueError)):
        Delays([(sent, "cancel", blocks)], alo=1, taker=2)


def test_delay_rows_roundtrip_as_integers():
    d = Delays([(2**60 + 1, "cancel", 3)], alo=1, taker=2)
    assert d.draw(0, 5, "cancel") == 3
    assert Delays.from_dict(d.to_dict()) == d
    assert d.to_dict()["samples"][0][0] == 2**60 + 1
