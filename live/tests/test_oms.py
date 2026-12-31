import pytest
from hg_live._oms import transition


def test_account_cannot_release_without_fills():
    with pytest.raises(ValueError):
        transition("open", 10, 0, "filled", 0)
    assert transition("cancel_pending", 10, 3, "fill", 1) == ("cancel_pending", 4, 6)
