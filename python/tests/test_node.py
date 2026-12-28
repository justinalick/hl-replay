import gzip
from pathlib import Path
import json
from decimal import Decimal

import polars as pl
import pytest

import hyperghost


@pytest.fixture(scope="module")
def paths():
    return hyperghost.node_fixture_paths()


@pytest.fixture(scope="module")
def replay(paths):
    return hyperghost.NodeReplay(**paths)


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
    r = hyperghost.NodeReplay(**{**paths, "diffs": halves, "checkpoints": cks})
    assert r.report == replay.report
    assert r.top_of_book(depth=3).equals(replay.top_of_book(depth=3))


def test_a_wrong_parquet_checkpoint_fails(paths, tmp_path):
    first, last = paths["checkpoints"]
    t = _flat_table(last, 1260160000)
    t = t.with_columns(pl.col("sz").str.replace(r"^", "1"))  # every size off
    t.write_parquet(tmp_path / "1260160000.parquet")
    with pytest.raises(RuntimeError, match="checkpoint"):
        hyperghost.NodeReplay(
            **{**paths, "checkpoints": [first, tmp_path / "1260160000.parquet"]}
        )


def _orders(checkpoint):
    with gzip.open(checkpoint, "rt") as f:
        [[_coin, [bids, asks]]] = json.load(f)
    return {(o["oid"], Decimal(o["limitPx"]), Decimal(o["sz"])) for o in bids + asks}


def test_book_at_the_end_block_is_the_nodes_checkpoint(paths, replay):
    end = paths["checkpoints"][-1]
    height = int(str(end).split("_")[-3])
    book = replay.book_at(block=height)
    got = {(o, Decimal(str(p)), Decimal(str(s))) for o, p, s in book.select("oid", "px", "sz").iter_rows()}
    assert got == _orders(end)
    best = book.filter((pl.col("level") == 0) & (pl.col("place") == 0))
    assert sorted(best["side"]) == ["ask", "bid"]
    assert (book.filter(pl.col("place") == 0)["size_ahead"] == 0).all()


def test_l2_and_saved_l4_read_back(paths, replay, tmp_path):
    end = paths["checkpoints"][-1]
    height = int(str(end).split("_")[-3])
    l2 = replay.l2_at(5, block=height)
    assert l2.height == 10 and set(l2["side"]) == {"bid", "ask"}
    out = tmp_path / f"sol_{height}.json.gz"
    assert replay.save_l4(out, "SOL", block=height) == height
    assert _orders(out) == _orders(end)
    with pytest.raises(ValueError):
        replay.book_at()


def test_from_node_dir(paths, tmp_path):
    import shutil
    first = int(str(paths["checkpoints"][0]).split("_")[-3])
    data, cks = tmp_path / "data", tmp_path / "cks"
    for stream, src in (("raw_book_diffs", paths["diffs"]), ("fills", paths["fills"])):
        d = data / f"node_{stream}_by_block" / "hourly" / "20261216"
        d.mkdir(parents=True)
        shutil.copy(src, d / "19.gz")
    cks.mkdir()
    for c in paths["checkpoints"]:
        shutil.copy(c, cks / Path(c).name)
    r = hyperghost.NodeReplay.from_node_dir(data, cks, "SOL", 2, from_block=first + 1)
    assert r.report["checkpoints_checked"] == 1
    with pytest.raises(ValueError):
        hyperghost.NodeReplay.from_node_dir(data, cks, "SOL", 2, from_block=first)


def test_from_node_dir_reads_a_restarted_nodes_repeated_blocks(paths, tmp_path):
    """A node that restarts rewrites recent blocks (node issue 136): the
    hour file then holds some blocks twice. Loading by range reads each once."""
    import shutil
    first = int(str(paths["checkpoints"][0]).split("_")[-3])
    data, cks = tmp_path / "data", tmp_path / "cks"
    for stream, src in (("raw_book_diffs", paths["diffs"]), ("fills", paths["fills"])):
        with gzip.open(src, "rt") as f:
            lines = f.readlines()
        d = data / f"node_{stream}_by_block" / "hourly" / "20261216"
        d.mkdir(parents=True)
        (d / "19").write_text("".join(lines[:5000] + lines[4990:]))
    cks.mkdir()
    for c in paths["checkpoints"]:
        shutil.copy(c, cks / Path(c).name)
    r = hyperghost.NodeReplay.from_node_dir(data, cks, "SOL", 2, from_block=first + 1)
    assert r.report["blocks"] == 10_000 and r.report["checkpoints_checked"] == 1


def test_segments_from_node_dir(paths, replay, tmp_path):
    import shutil
    first = int(str(paths["checkpoints"][0]).split("_")[-3])
    mid = first + 5_000
    data, cks = tmp_path / "data", tmp_path / "cks"
    for stream, src in (("raw_book_diffs", paths["diffs"]), ("fills", paths["fills"])):
        d = data / f"node_{stream}_by_block" / "hourly" / "20261216"
        d.mkdir(parents=True)
        shutil.copy(src, d / "19.gz")
    cks.mkdir()
    for c in paths["checkpoints"]:
        shutil.copy(c, cks / Path(c).name)
    replay.save_l4(cks / f"sol_{mid}.json", "SOL", block=mid)
    parts = list(hyperghost.NodeReplay.segments_from_node_dir(data, cks, "SOL", 2))
    assert [p.report["checkpoints_checked"] for p in parts] == [1, 1]
    assert sum(p.report["events"] for p in parts) == replay.report["events"]


def test_bundled_hip3_fixture_rebuilds_its_end_checkpoint():
    p = hyperghost.node_fixture_paths("xyz:GOLD")
    assert p["coin"] == "xyz:GOLD" and p["sz_decimals"] == 4 and "statuses" in p
    r = hyperghost.NodeReplay(**p)
    rep = r.report
    assert (rep["blocks"], rep["events"], rep["insert_before"]) == (10_000, 30_590, 372)
    assert (rep["checkpoints_checked"], rep["verified_to"], rep["fills_unmatched"]) == (1, 1_260_590_000, 0)
    with pytest.raises(ValueError, match="xyz:GOLD"):
        hyperghost.node_fixture_paths("GOLD")
