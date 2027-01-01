"""Preserve exact status bytes while amortizing gzip writes."""

import gzip
import io
import lzma

import pytest

from hyperghost import data
from test_data import RECORD, tar_bytes


@pytest.mark.parametrize("level", [0, 1, 9])
def test_write_status_runs_with_rejections_and_partial_records(tmp_path, monkeypatch, level):
    member = "20251201/btc_00.data.gz"

    def record(i, status):
        return RECORD.pack(i, 0, 0, status, 0, 0, 0, i, *([0] * 11))

    kept = b"".join(record(i, 1) for i in range(1, 4097))
    raw = (record(0, 3) + kept[:540] + record(10, 6) + record(10, 0) + kept[540:]
           + record(4096, 17) + record(10**9, 1))
    # The gzip boundary splits a status record.
    first = gzip.compress(raw[:803])
    payload = first + gzip.compress(raw[803:])
    archive = lzma.compress(tar_bytes([(member, payload)]))

    class Source:
        def open(self, url):
            return io.BytesIO(archive)

    writes = []
    write = data._GzipOut.write

    def counted(self, b):
        writes.append(len(b))
        write(self, b)

    monkeypatch.setattr(data._GzipOut, "write", counted)
    if level:
        monkeypatch.setattr(data, "_CHUNK", len(first))
    path = tmp_path / "statuses.gz"
    result = data._stream_statuses(Source(), "orders", member, 1, path, level)
    assert result["records"] == len(result["entries"]) == 4096
    assert result["t_first"] == 0 and result["cutoff"] == 10**9
    out = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0, compresslevel=level) as gz:
        for i in range(0, len(kept), RECORD.size):
            gz.write(kept[i:i + RECORD.size])
    assert path.read_bytes() == out.getvalue()
    if level:
        assert len(writes) < 512
