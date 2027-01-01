"""Holdout fees, sample counts and seeds cannot be flags."""
import pytest

from hyperghost.selection import audit


@pytest.mark.parametrize("field", ["fee_bps", "count", "seed"])
@pytest.mark.parametrize("flag", [True, False])
def test_holdout_rejects_boolean_scalars_before_sampling(field, flag):
    np = pytest.importorskip("numpy")
    with pytest.raises(ValueError, match="fee|count|seed"):
        audit(None, **{field: np.bool_(flag)})
