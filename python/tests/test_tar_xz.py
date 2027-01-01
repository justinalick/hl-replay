"""The Oxford tar stream can cross decoder and transport boundaries."""

import gzip
import io
import lzma

import pytest

from hyperghost import data
from test_data import RECORD, tar_bytes

MEMBER = "20251201/btc_00.data.gz"


class Source(io.BytesIO):
    def __init__(self, blob, chunk):
        super().__init__(blob)
        self.chunk = chunk

    def open(self, url):
        return self

    def read(self):
        return super().read(self.chunk)


def status(ts):
    return RECORD.pack(ts, 0, 0, 1, 0, 0, 0, 42, *([0] * 11))


@pytest.mark.parametrize("split,chunk", [(0, 1), (250, 65536), (512, 1), (530, 65536)])
def test_status_window_survives_xz_boundaries(tmp_path, split, chunk):
    payload = gzip.compress(status(1) + status(1 + 10**9), mtime=0)
    raw = tar_bytes([(MEMBER, payload)])
    if split:
        archive = lzma.compress(raw[:split]) + bytes(4) + lzma.compress(raw[split:])
    else:
        archive = lzma.compress(raw)
    path = tmp_path / "statuses.gz"
    result = data._stream_statuses(Source(archive, chunk), "orders", MEMBER, 1, path, 1)
    assert result["opens"] == {42: 1}
    assert gzip.decompress(path.read_bytes()) == status(1)


def test_a_missing_continuation_still_fails(tmp_path):
    archive = lzma.compress(tar_bytes([(MEMBER, b"short")])[:512])
    with pytest.raises(data.FetchError, match="ended before"):
        data._stream_statuses(Source(archive, 1), "orders", MEMBER, 1, tmp_path / "out.gz", 1)


def test_xz_expansion_is_drained_in_bounded_blocks():
    raw = b"orders" * (1 << 16)
    archive = lzma.compress(raw) + lzma.compress(b"tail")
    tar = data._XzTar(Source(archive, 65536))
    assert tar.take(1) == raw[:1]
    assert len(tar.buf) < 65536
    assert tar.take(len(raw) + 10) == raw[1:] + b"tail"


def test_invalid_xz_padding_between_streams_is_rejected():
    archive = lzma.compress(b"head") + bytes(3) + lzma.compress(b"tail")
    with pytest.raises(data.FetchError, match="padding"):
        data._XzTar(Source(archive, 1)).take(8)
