import json

import polars as pl
import pytest

import hyperghost as hg


def test_explicit_heights_agree_with_every_parquet_checkpoint(tmp_path):
    stream = tmp_path / "stream"
    stream.write_text(json.dumps(dict(block_number=1, block_time="2026-01-01T00:00:01.0",
                                      local_time="x", events=[])) + "\n")
    paths = [tmp_path / f"{i}.parquet" for i in range(2)]
    for h, path in enumerate(paths):
        pl.DataFrame(dict(block_number=[h], coin=["X"], side=["B"], oid=[1],
                          px=["10"], sz=["1"])).write_parquet(path)

    def read(heights):
        return hg.NodeReplay(stream, stream, paths, "X", 2, heights=heights)

    assert read(None).report == read([0, 1]).report
    for heights in ([0, True], [0, 1.0], [0, 1, 2], [0], [0, 2], [1, 1]):
        with pytest.raises(ValueError, match="height"):
            read(heights)
