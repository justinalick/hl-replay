"""Skipping a stretch should release each window before loading the next."""

import weakref

import pytest
from test_july_2026_hours import FIRST, pieces, write  # noqa: F401

import hyperghost
from hyperghost import data


@pytest.mark.parametrize("skip", [False, True])
def test_replay_lifetime(tmp_path, pieces, monkeypatch, skip):  # noqa: F811
    dest = write(tmp_path, pieces, 3)
    refs, overlaps = [], []

    class Tracked(hyperghost.OxfordReplay):
        def __new__(cls):
            overlaps.append(sum(ref() is not None for ref in refs))
            obj = super().__new__(cls)
            refs.append(weakref.ref(obj))
            return obj

    monkeypatch.setattr(hyperghost, "OxfordReplay", Tracked)
    source = data.july_2026_stretches("BTC", FIRST, 3, dest=dest)
    for stretch in source:
        if not skip:
            for window in stretch:
                del window
    assert source.runs == [{"from": FIRST, "hours": 3, "ended": None}]
    assert source.left_out == []
    assert overlaps == [0, 0, 0]
