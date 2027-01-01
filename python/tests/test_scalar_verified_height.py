import pytest
from test_cost_series import _recording


def test_scalar_query_uses_the_same_height_it_checked(tmp_path):
    replay = _recording(tmp_path, seed=0)

    class Height:
        def __init__(self):
            self.values = iter((0, 5))

        def __index__(self):
            return next(self.values)

    assert replay.cost("buy", block=Height(), size=1)["quote"] == "12"
    assert replay.book_at(block=Height()).equals(replay.book_at(block=0))
    assert replay.l2_at(block=Height()).equals(replay.l2_at(block=0))
    with pytest.raises(ValueError, match="outside the verified range"):
        replay.cost("buy", block=5, size=1)
