import pytest

from hyperghost.policies import compare


@pytest.mark.parametrize("field", ["size", "limit"])
@pytest.mark.parametrize("flag", [True, False])
def test_boolean_is_not_an_order_quantity_or_limit(field, flag):
    options = dict(side="buy", size=0.02, limit=6000, start=20, deadline=60)
    options[field] = flag
    with pytest.raises(ValueError, match=field):
        compare(None, **options)


@pytest.mark.parametrize("field", ["size", "limit"])
def test_numpy_boolean_is_not_an_order_quantity_or_limit(field):
    np = pytest.importorskip("numpy")
    test_boolean_is_not_an_order_quantity_or_limit(field, np.bool_(True))
