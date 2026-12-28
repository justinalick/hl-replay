"""Repeated grid entries must not weight variant selection."""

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
