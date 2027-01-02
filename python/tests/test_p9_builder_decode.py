"""The zstd process can fail after having written all selected rows."""

import json
import shutil
import subprocess

import pytest

from test_build_dataset import bd


@pytest.mark.skipif(not shutil.which("zstd"), reason="needs zstd")
def test_decoder_failure_after_complete_block(tmp_path):
    path = tmp_path / "fills_20261216_1.jsonl.zst"
    row = dict(block_number=1, block_time="t", local_time="t", events=[])
    frame = subprocess.check_output(["zstd", "-cq"], input=json.dumps(row).encode() + b"\n")
    empty = subprocess.check_output(["zstd", "-cq"], input=b"")
    path.write_bytes(frame + empty)
    assert list(bd.lines(tmp_path, "fills", 0, 1)) == [row]
    path.write_bytes(frame + empty[:-1])
    with pytest.raises(SystemExit, match="zstd"):
        list(bd.lines(tmp_path, "fills", 0, 1))
