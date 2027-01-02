"""A node restart may repeat writes, but cannot change the published history."""

import json
import shutil
import subprocess

import pytest

from test_build_dataset import bd

pytestmark = pytest.mark.skipif(not shutil.which("zstd"), reason="needs zstd")


@pytest.mark.parametrize("where", ["inline", "later", "after"])
@pytest.mark.parametrize("change", [None, "events", "block_time"])
def test_restart_copies(tmp_path, where, change):
    def row(n):
        return dict(block_number=n, block_time=f"t{n}", local_time="first", events=[])

    copy = {**row(1), "local_time": "second"}
    if change == "events":
        copy["events"] = [{"coin": "SOL"}]
    if change == "block_time":
        copy["block_time"] = "changed"
    chunks = {"inline": [[row(1), copy, row(2)]],
              "later": [[row(1), row(2)], [copy, row(2)]],
              "after": [[row(1), row(2), row(3), copy]]}
    for hour, rows in enumerate(chunks[where]):
        data = "".join(json.dumps(r) + "\n" for r in rows).encode()
        (tmp_path / f"diffs_20261216_{hour}.jsonl.zst").write_bytes(
            subprocess.check_output(["zstd", "-cq"], input=data))
    if change:
        with pytest.raises(SystemExit, match="conflict"):
            list(bd.lines(tmp_path, "diffs", 0, 2))
    else:
        assert list(bd.lines(tmp_path, "diffs", 0, 2)) == [row(1), row(2)]
