"""Boolean and non-finite JSON values cannot certify a numeric rerun."""
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import m9_check


@pytest.mark.parametrize("old,new", [(False, 0), (1.0, True), (float("inf"), float("inf")),
                                     (True, 1), (None, 1.0), (1.0, "1")])
def test_invalid_result_types(old, new):
    with pytest.raises(SystemExit, match=r"\$\.results\[0\]"):
        m9_check.same({"results": [old]}, {"results": [new]})


def test_numeric_tolerance_and_valid_booleans():
    m9_check.same([True, False, 1, 0.2, None], [True, False, 1.0, 0.20000000001, None])
    with pytest.raises(SystemExit):
        m9_check.same(0.2, 0.21)
