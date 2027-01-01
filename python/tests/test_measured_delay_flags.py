import pytest

from hyperghost import Delays


@pytest.mark.parametrize("field", ["sent_ns", "blocks"])
def test_boolean_scalars_cannot_become_measured_delays(field):
    np = pytest.importorskip("numpy")
    row = dict(sent_ns=np.uint64(2**63 + 1), action="alo", blocks=np.int64(2))
    assert Delays([row], cancel=1, taker=1).samples[0] == (2**63 + 1, "alo", 2)
    row[field] = np.bool_(True)
    with pytest.raises(ValueError, match=field):
        Delays([row], cancel=1, taker=1)
