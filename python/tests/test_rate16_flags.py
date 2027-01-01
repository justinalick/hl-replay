import pytest

import hyperghost as hg


def test_numeric_fee_guards_include_boolean_scalars():
    np = pytest.importorskip("numpy")
    assert hg._fee_inputs(np.float32(0.5), np.int32(0), None) == (0.5, 0.0, None)
    for flag in (np.bool_(True), np.bool_(False), np.array(True)):
        for i, name in enumerate(("maker_fee", "taker_fee", "hype_px")):
            args = [0, 0, None]
            args[i] = flag
            with pytest.raises(TypeError, match=name):
                hg._fee_inputs(*args)
        with pytest.raises(TypeError, match="rate"):
            hg._rate_units("rate", flag)
