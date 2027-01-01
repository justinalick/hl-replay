import shutil
from pathlib import Path

import hyperghost
import pytest

from hyperghost_mcp.core import SUFFIXES, Refused, Store


def test_full_names_strip_only_the_supplied_stream_suffix(tmp_path):
    # The outer stem ends in a stream suffix. Its shorter neighbour
    # is valid, so using the wrong inputs would still pass reconciliation.
    neighbour = tmp_path / "btc_local"
    outer = Path(str(neighbour) + SUFFIXES["trades"])
    for stem in (neighbour, outer):
        for source, suffix in zip(hyperghost.fixture_paths(), SUFFIXES.values(), strict=True):
            shutil.copyfile(source, str(stem) + suffix)
    store = Store()
    neighbour_id = store.load(str(neighbour))["window"]
    for suffix in SUFFIXES.values():
        loaded = store.load(str(outer) + suffix)
        assert loaded["window"] != neighbour_id
        assert loaded["stem"] == outer.name
    Path(str(outer) + SUFFIXES["trades"]).write_bytes(b"broken")
    with pytest.raises(Refused, match="reconcile"):
        Store().load(str(outer) + SUFFIXES["diffs"])


def test_full_name_requires_a_nonempty_prefix(tmp_path):
    with pytest.raises(Refused, match="stem"):
        Store().load(str(tmp_path / SUFFIXES["trades"]))
