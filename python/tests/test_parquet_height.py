import polars as pl
import pytest

import hyperghost as hg


@pytest.mark.parametrize("height", [7.5, True, -1, None, "18446744073709551616"])
def test_bad_height_cannot_relabel_a_snapshot(tmp_path, height):
    path = tmp_path / "snapshot.parquet"
    pl.DataFrame(dict(block_number=[height], coin=["X"], side=["B"], oid=[1],
                      px=["10"], sz=["1"])).write_parquet(path)
    with pytest.raises(ValueError, match="block_number"):
        hg._parquet_checkpoint(path, "X", tmp_path / "converted")
    assert not (tmp_path / "converted").exists()
