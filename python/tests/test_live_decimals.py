import pytest

import hyperghost as hg


def live(tmp_path, decimals=2, **options):
    for name in ("node_raw_book_diffs_by_block", "node_fills_by_block"):
        (tmp_path / name / "hourly").mkdir(parents=True, exist_ok=True)
    return hg.Live(tmp_path, tmp_path, {"SOL": decimals}, watch=False, **options)


def test_live_checks_market_scale_like_node_replay(tmp_path):
    for decimals in (0, 6):
        assert live(tmp_path, decimals).head() is None
    with pytest.raises(ValueError, match="0 to 6"):
        live(tmp_path, 7)
