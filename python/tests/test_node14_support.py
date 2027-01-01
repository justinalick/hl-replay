"""Clock buckets containing no fills cannot support an interval on their own."""
import math
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import fidelity_node as node
import fidelity_node_days as days


def cell(day, clock, real):
    row = dict.fromkeys(node.SUM_KEYS, 0)
    row.update(day=day, bucket=clock, clock=clock, cluster=(day, clock), real=real, twin=real / 2)
    return row


@pytest.mark.parametrize("draw", [node.boot, node.clock_boot])
def test_one_denominator_bucket(draw):
    cells = [cell("a", 1, 4), cell("a", 2, 0)]
    assert all(math.isnan(v) for v in draw(cells, "twin", "real", reps=100))
    assert draw(cells + [cell("a", 3, 2)], "twin", "real", reps=100) == (0.5, 0.5)


def test_difference_requires_two_informative_buckets_at_both_ends(monkeypatch):
    monkeypatch.setattr(days, "REPS", 100)
    cells = [cell("a", 1, 4), cell("a", 2, 0), cell("b", 3, 4), cell("b", 4, 2)]
    assert days.clean(days.summary(cells[:2]))["recall_ci"] == [None, None]
    assert days.clean(days.difference(cells, "a", "b")) == {"points": 0, "ci": [None, None]}
    assert days.summary(cells[2:])["recall_ci"] == [0.5, 0.5]
