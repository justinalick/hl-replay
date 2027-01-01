import json

import polars as pl

import hyperghost as hg


def test_checkpoint_read_once_with_requested_order_and_fifo(tmp_path, monkeypatch):
    path = tmp_path / "snapshot.parquet"
    pl.DataFrame(dict(block_number=[7] * 4, coin=["X", "Y", "X", "X"], side=["B", "A", "B", "B"],
                      px=["10", "11", "12", "12"], sz=["1"] * 4, oid=[1, 2, 4, 3])).write_parquet(path)
    read = pl.read_parquet
    calls = []

    def counted(*args, **kwargs):
        calls.append(args[0])
        return read(*args, **kwargs)

    monkeypatch.setattr(pl, "read_parquet", counted)
    coins = ["Y", "X", "Z"]
    batch = hg._parquet_checkpoint_many(path, coins, tmp_path)
    assert calls == [path]
    assert batch.name == "7_l4_checkpoint.json"
    parts = json.loads(batch.read_text())
    assert len(parts) == len(coins)
    for coin, book in zip(coins, parts):
        single, height = hg._parquet_checkpoint(path, coin, tmp_path / coin)
        assert height == 7 and [book] == json.loads(single.read_text())
    assert [o["oid"] for o in parts[1][1][0]] == [4, 3, 1]
    assert parts[2] == ["Z", [[], []]]
