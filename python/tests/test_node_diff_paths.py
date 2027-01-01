import os

import pytest

import hyperghost as hg
from hyperghost import outside


@pytest.mark.parametrize("iterator", [False, True])
def test_opaque_diff_paths_work_for_both_loading_and_clock(iterator):
    files = hg.node_fixture_paths()
    expected = outside._clock(hg.NodeReplay(**files), "node")

    class DiffPath(os.PathLike):
        calls = 0

        def __fspath__(self):
            self.calls += 1
            return files["diffs"]

    path = DiffPath()
    replay = hg.NodeReplay(**{**files, "diffs": iter([path]) if iterator else path})
    assert outside._clock(replay, "node") == expected
    assert path.calls == 1
