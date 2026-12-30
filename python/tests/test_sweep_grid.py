"""Repeated grid entries must not weight variant selection."""

import pytest

from hyperghost import kit


def test_repeating_a_losing_variant_cannot_make_it_win(monkeypatch):
    def results(jobs, workers):
        return [{"params": j["params"], "net": {1: 6, 2: 10}[j["params"]["size"]]} for j in jobs]

    monkeypatch.setattr(kit, "_map", results)
    monkeypatch.setattr(kit, "_bounds", lambda w: ("SOL", w["start"], w["start"] + 1))
    cfg = {"strategy": "join_touch", "train": [{"start": 0}], "test": [{"start": 1}],
           "grid": {"size": [1, 2, 1]}}
    result = kit.sweep(cfg, workers=1)
    assert result["chosen"] == {"size": 2}
    assert result["variants_tried"] == 2
    assert [row["net"] for row in result["train"]] == [6, 10]
    assert result["config"] == cfg


def test_grid_keeps_first_occurrence_and_json_types():
    assert list(kit._grid({"x": [{"a": 1, "b": 2}, {"b": 2, "a": 1}, True, 1]})) == [
        {"x": {"a": 1, "b": 2}}, {"x": True}, {"x": 1}]
    assert list(kit._grid({})) == [{}]


def test_same_market_windows_cannot_repeat_blocks_within_a_split(monkeypatch):
    monkeypatch.setattr(kit, "_bounds", lambda w: (w["market"], w["lo"], w["hi"]))
    monkeypatch.setattr(kit, "_map", lambda *args: pytest.fail("started a run before checking overlaps"))
    first = dict(label="a", market="SOL", lo=0, hi=100)
    last = dict(label="b", market="SOL", lo=200, hi=300)
    cfg = {"strategy": "join_touch", "grid": {"size": [1]}, "train": [first], "test": [last]}
    # Different labels, same blocks. A second copy of a profitable window
    # would change the relative weight of this market in variant selection.
    duplicate = {**first, "label": "another name"}
    other = {**first, "market": "ETH"}
    with pytest.raises(ValueError, match="train.*overlap"):
        kit.sweep({**cfg, "train": [first, other, duplicate]}, workers=1)
    with pytest.raises(ValueError, match="test.*overlap"):
        kit.sweep({**cfg, "test": [last, {**last, "lo": 150, "hi": 201}]}, workers=1)


def test_sweep_accepts_adjacent_windows_and_parallel_markets(monkeypatch):
    monkeypatch.setattr(kit, "_bounds", lambda w: (w["market"], w["lo"], w["hi"]))
    monkeypatch.setattr(kit, "_map", lambda jobs, workers: [{"params": j["params"], "net": 1} for j in jobs])
    first = dict(market="SOL", lo=0, hi=100)
    next_one = dict(market="SOL", lo=100, hi=200)
    cfg = {"strategy": "join_touch", "grid": {"size": [1]},
           "train": [next_one, {**first, "market": "ETH"}, first],
           "test": [dict(market="SOL", lo=200, hi=300)]}
    got = kit.sweep(cfg, workers=1)
    assert [w["seed_block"] for w in got["windows"]] == [100, 0, 0, 200]
