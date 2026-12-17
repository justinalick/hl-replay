import gzip
import json
from decimal import Decimal

import polars as pl
import pytest

import hl_replay


@pytest.fixture(scope="module")
def paths():
    return hl_replay.node_fixture_paths()


@pytest.fixture(scope="module")
def replay(paths):
    return hl_replay.NodeReplay(**paths)


def test_report(replay):
    r = replay.report
    assert (r["blocks"], r["events"], r["insert_before"]) == (10_000, 264_238, 16_451)
    assert (r["checkpoints_checked"], r["fills_unmatched"]) == (1, 0)


def _flat_table(checkpoint, height):
    """A node checkpoint as a flat table, one row per order: asks and bids
    by ascending price, queue order within a level (the layout of
    Hydromancer's l4_snapshots files), plus a row of another coin."""
    with gzip.open(checkpoint, "rt") as f:
        [[coin, [bids, asks]]] = json.load(f)
    rows = []
    for side, orders in (("A", asks), ("B", bids)):
        levels = {}
        for o in orders:
            levels.setdefault(o["limitPx"], []).append(o)
        for px in sorted(levels, key=Decimal):
            for o in levels[px]:
                rows.append((height, 0, coin, side, o["oid"], "u", px, o["sz"]))
    rows.append((height, 0, "ETH", "B", 1, "u", "1.0", "1.0"))
    cols = ["block_number", "block_time_ms", "coin", "side", "oid", "user", "px", "sz"]
    schema = dict(zip(cols, [pl.UInt64, pl.Int64, pl.String, pl.String, pl.UInt64,
                             pl.String, pl.String, pl.String]))
    return pl.DataFrame(rows, schema=schema, orient="row")


def test_parquet_checkpoints_and_split_files(paths, replay, tmp_path):
    cks = []
    for ck in paths["checkpoints"]:
        height = int(ck.split("_")[-3])
        out = tmp_path / f"{height}.parquet"
        _flat_table(ck, height).write_parquet(out)
        cks.append(out)
    # The diffs as two files, like two hourly files.
    with gzip.open(paths["diffs"], "rt") as f:
        lines = f.readlines()
    halves = [tmp_path / "a.jsonl", tmp_path / "b.jsonl"]
    halves[0].write_text("".join(lines[:4000]))
    halves[1].write_text("".join(lines[4000:]))
    r = hl_replay.NodeReplay(**{**paths, "diffs": halves, "checkpoints": cks})
    assert r.report == replay.report
    assert r.top_of_book(depth=3).equals(replay.top_of_book(depth=3))


def test_a_wrong_parquet_checkpoint_fails(paths, tmp_path):
    first, last = paths["checkpoints"]
    t = _flat_table(last, 1260160000)
    t = t.with_columns(pl.col("sz").str.replace(r"^", "1"))  # every size off
    t.write_parquet(tmp_path / "1260160000.parquet")
    with pytest.raises(RuntimeError, match="checkpoint"):
        hl_replay.NodeReplay(
            **{**paths, "checkpoints": [first, tmp_path / "1260160000.parquet"]}
        )
