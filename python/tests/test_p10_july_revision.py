"""The same July hour identity must drive preflight, replay and reporting."""

import json
from pathlib import Path

import pytest
from test_july_2026_hours import T0, pieces, window, write  # noqa: F401

from hyperghost import _july2026, backtest, kit


@pytest.mark.parametrize("change", ["before", "after", "stable"])
@pytest.mark.parametrize("sweep", [True, False])
def test_revision(tmp_path, pieces, monkeypatch, change, sweep):  # noqa: F811
    dest = write(tmp_path, pieces, 4)
    spec = window(dest)
    expected = kit._resolved(spec, "train" if sweep else "run")
    folder, names = _july2026._names("BTC", T0, 3600)
    path = Path(dest) / folder / names["manifest"]
    original = kit._map
    reads = []
    read = Path.read_text

    def track(p, *args, **kwargs):
        if p == path:
            reads.append(p)
        return read(p, *args, **kwargs)

    def replace():
        m = json.loads(read(path))
        # Change a seam without changing the overall bounds.
        m["last_block"] -= 1
        if change == "after":
            m["trades"]["sha256"] = "0" * 64
        path.write_text(json.dumps(m))

    def interleave(*args, **kwargs):
        if change == "before":
            replace()
        rows = original(*args, **kwargs)
        if change == "after":
            replace()
        return rows

    monkeypatch.setattr(Path, "read_text", track)
    monkeypatch.setattr(kit, "_map", interleave)
    output = tmp_path / "result.json"

    def run():
        if sweep:
            cfg = dict(strategy="join_touch", grid={"size": [0.01]}, train=[spec], test=[window(dest, 2)])
            return kit.sweep(cfg, workers=1, out=output)
        cfg = dict(strategy="join_touch", params={"size": 0.01}, windows=[spec], latencies=[1, 2])
        return backtest.break_even(cfg, workers=1, out=output)

    if change == "before":
        with pytest.raises(ValueError, match="changed after preflight"):
            run()
        assert not output.exists()
    else:
        assert run()["windows"][0] == expected
        assert json.loads(output.read_text())["windows"][0] == expected
        assert len(reads) == 2
