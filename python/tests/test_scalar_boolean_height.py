import pytest
from test_cost_series import _recording


def test_scalar_lookups_reject_boolean_heights_like_batch(tmp_path):
    replay = _recording(tmp_path, seed=0)
    path = tmp_path / "copy.json"
    for invalid in (True, False):
        with pytest.raises(ValueError):
            replay.cost("buy", block=invalid, size=1)
        with pytest.raises(ValueError):
            replay.book_at(block=invalid)
        with pytest.raises(ValueError):
            replay.l2_at(block=invalid)
        with pytest.raises(ValueError):
            replay.save_l4(path, "SOL", block=invalid)
        assert not path.exists()
    assert replay.cost("buy", block=0, size=1)["quote"] == "12"
    assert replay.cost("buy", block=1, size=1)["quote"] == "11.25"
