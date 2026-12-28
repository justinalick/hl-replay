"""Error messages a stranger hit in the 0.10.1 cold-start test.

Each failed before the fix: the wrong coin on Oxford files failed
reconciliation on a taker's trades, and a directory that could not be read
was not named.
"""
import gzip

import pytest

import hyperghost


def test_oxford_files_of_another_coin_say_so():
    with pytest.raises(ValueError, match="no ETH rows in the book diffs or trades"):
        hyperghost.OxfordReplay(*hyperghost.fixture_paths(), coin="ETH")


def test_empty_oxford_files_are_refused(tmp_path):
    paths = []
    for name in ("diffs.jsonl.gz", "statuses.bin.gz", "trades.jsonl.gz"):
        p = tmp_path / name
        with gzip.open(p, "wb"):
            pass
        paths.append(str(p))
    with pytest.raises(ValueError, match="no BTC rows"):
        hyperghost.OxfordReplay(*paths, coin="BTC")


def test_a_missing_oxford_file_is_named(tmp_path):
    diffs, statuses, trades = hyperghost.fixture_paths()
    missing = tmp_path / "not_here_statuses.bin.gz"
    with pytest.raises(RuntimeError, match="not_here_statuses.bin.gz"):
        hyperghost.OxfordReplay(diffs, str(missing), trades, coin="BTC")


def test_a_missing_checkpoint_directory_is_named(tmp_path):
    missing = tmp_path / "no_such_checkpoints"
    with pytest.raises(RuntimeError, match="no_such_checkpoints"):
        hyperghost.NodeReplay.from_node_dir(hyperghost.node_fixture_dir(), str(missing), "SOL", 2)



def test_a_tilde_path_is_expanded(tmp_path, monkeypatch):
    """`~/hl/data` is what every guide writes; the native loaders took it literally."""
    import shutil

    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("USERPROFILE", str(tmp_path))
    shutil.copytree(hyperghost.node_fixture_dir(), tmp_path / "fx")
    direct = hyperghost.NodeReplay.from_node_dir(tmp_path / "fx", tmp_path / "fx", "SOL", 2)
    assert hyperghost.NodeReplay.from_node_dir("~/fx", "~/fx", "SOL", 2).report == direct.report
    (seg,) = list(hyperghost.NodeReplay.segments_from_node_dir("~/fx", "~/fx", "SOL", 2))
    assert seg.report == direct.report
    hyperghost.extract("~/fx", "~/arc", ["SOL"])
    assert hyperghost.NodeReplay.from_archive("~/arc", "SOL").report == direct.report
    assert len(list(hyperghost.NodeReplay.segments_from_archive("~/arc", "SOL"))) == 1
    assert hyperghost.check("~/fx", "~/fx")["problems"] == hyperghost.check(tmp_path / "fx")["problems"]
    out = hyperghost.export_hftbacktest("~/fx", "~/fx", {"SOL": 2}, "~/feeds")
    assert (tmp_path / "feeds" / "SOL.npy").is_file() and out["SOL"]["file"].startswith(str(tmp_path))
