"""Boolean configuration must not become a price or clear one."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("kind", ["true", "false", "numpy"])
def test_live_conversion_price_rejects_flags(tmp_path, kind):
    flag = pytest.importorskip("numpy").bool_(True) if kind == "numpy" else kind == "true"
    ck = tmp_path / "ck"
    ck.mkdir()
    for kind in ("raw_book_diffs", "fills"):
        (tmp_path / f"node_{kind}_by_block" / "hourly").mkdir(parents=True)
    with pytest.raises(TypeError, match="hype_px"):
        hg.Live(tmp_path, ck, {"SOL": 2}, hype_px=flag, watch=False)
    reader = hg.Live(tmp_path, ck, {"SOL": 2}, hype_px=30, watch=False)
    with pytest.raises(TypeError, match="hype_px"):
        reader.set_hype_px(flag)
    reader.set_hype_px(31.5)
    reader.set_hype_px(None)
