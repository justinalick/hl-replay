"""Error messages a stranger hit in the 0.10.1 cold-start test.

Each failed before the fix: the wrong coin on Oxford files failed
reconciliation on a taker's trades, and a directory that could not be read
was not named.
"""
import gzip

import pytest

import hl_replay


def test_oxford_files_of_another_coin_say_so():
    with pytest.raises(ValueError, match="no ETH rows in the book diffs or trades"):
        hl_replay.OxfordReplay(*hl_replay.fixture_paths(), coin="ETH")


def test_empty_oxford_files_are_refused(tmp_path):
    paths = []
    for name in ("diffs.jsonl.gz", "statuses.bin.gz", "trades.jsonl.gz"):
        p = tmp_path / name
        with gzip.open(p, "wb"):
            pass
        paths.append(str(p))
    with pytest.raises(ValueError, match="no BTC rows"):
        hl_replay.OxfordReplay(*paths, coin="BTC")


def test_a_missing_oxford_file_is_named(tmp_path):
    diffs, statuses, trades = hl_replay.fixture_paths()
    missing = tmp_path / "not_here_statuses.bin.gz"
    with pytest.raises(RuntimeError, match="not_here_statuses.bin.gz"):
        hl_replay.OxfordReplay(diffs, str(missing), trades, coin="BTC")


def test_a_missing_checkpoint_directory_is_named(tmp_path):
    missing = tmp_path / "no_such_checkpoints"
    with pytest.raises(RuntimeError, match="no_such_checkpoints"):
        hl_replay.NodeReplay.from_node_dir(hl_replay.node_fixture_dir(), str(missing), "SOL", 2)

