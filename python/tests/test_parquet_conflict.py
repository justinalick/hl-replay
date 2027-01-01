import polars as pl
import pytest

import hyperghost as hg


def test_conflicting_snapshot_cannot_replace_an_earlier_one(tmp_path):
    def write(i, price="10", size="1"):
        path = tmp_path / f"book-{i}.parquet"
        pl.DataFrame(dict(block_number=[7], coin=["X"], side=["B"], oid=[i],
                          px=[price], sz=[size])).write_parquet(path)
        return hg._parquet_checkpoint_many(path, ["X"], tmp_path)

    original = write(1)
    content = original.read_bytes()
    assert write(1) == original
    assert write(1, "10.0", "1.00") == original
    with pytest.raises(ValueError, match="7"):
        write(2)
    assert original.read_bytes() == content
