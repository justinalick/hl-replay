from pathlib import Path

import hyperghost as hg
import polars as pl
import pytest
from hyperghost.policies import compare


def test_empty_priority_iterator_allows_three_latency_window():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    options = dict(side="buy", size=0.002, limit=90500, start=30, deadline=33)
    assert compare(replay, priority_bps=iter(()), **options) == compare(replay, **options)


@pytest.mark.parametrize("values", [[], [0.1, 1, 1]])
def test_direct_comparison_uses_rates_in_the_iterable(values):
    args = hg.node_fixture_paths("xyz:GOLD")
    rates = hg.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    replay = hg.NodeReplay(**args)
    options = dict(side="buy", size=0.02, limit=6000, start=20, deadline=60, rates=rates)
    expected = compare(replay, priority_bps=values, **options)
    assert compare(replay, priority_bps=iter(values), **options) == expected
    assert compare(replay, priority_bps=pl.Series(values), **options) == expected
