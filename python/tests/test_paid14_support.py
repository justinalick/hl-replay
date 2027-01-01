"""Printed intervals need two units with fill volume."""
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import fidelity_paid as paid


@pytest.mark.parametrize("draw", [paid.boot, paid.clock_boot])
def test_sparse_paid_bucket(draw):
    cells = [dict(label="a", bucket=1, twin=2, real=4), dict(label="a", bucket=2, twin=0, real=0)]
    assert draw(cells, "twin", "real", reps=100) is None
    assert draw(cells + [dict(label="a", bucket=3, twin=1, real=2)], "twin", "real", reps=100) == [0.5, 0.5]
