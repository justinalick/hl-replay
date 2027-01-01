import json

import polars as pl
import pytest

import hyperghost as hg


@pytest.mark.parametrize("side", ["invalid", "Bad", "", None])
def test_unknown_side_cannot_vanish_from_a_checkpoint(tmp_path, side):
    path = tmp_path / "snapshot.parquet"
    pl.DataFrame(dict(block_number=[7, 7], coin=["X", "Y"], side=[side, "A"], oid=[1, 2],
                      px=["10", "11"], sz=["1", "1"])).write_parquet(path)
    clean, _ = hg._parquet_checkpoint(path, "Y", tmp_path / "clean")
    assert json.loads(clean.read_text())[0][1][1][0]["oid"] == 2
    with pytest.raises(ValueError, match="side"):
        hg._parquet_checkpoint_many(path, ["Y", "X"], tmp_path)
