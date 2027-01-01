"""Window cuts must still check gzip when all member bytes were consumed."""

import gzip
import io
import lzma

import pytest

from hyperghost import data
from test_data import RECORD, tar_bytes

MEMBER = "20251201/btc_00.data.gz"


class Archive:
    def __init__(self, member):
        self.blob = lzma.compress(tar_bytes([(MEMBER, member)]))

    def open(self, url):
        return io.BytesIO(self.blob)


def record(ts):
    return RECORD.pack(ts, 0, 0, 1, 0, 0, 0, 42, *([0] * 11))


@pytest.mark.parametrize("prefix", [b"", gzip.compress(b"")])
def test_cutoff_in_the_final_chunk_cannot_hide_a_truncated_gzip(tmp_path, prefix):
    payload = gzip.compress(record(1) + record(1 + 10**9))
    with pytest.raises(data.FetchError, match="truncated"):
        data._stream_statuses(Archive(prefix + payload[:-1]), "orders", MEMBER, 1, tmp_path / "out.gz", 1)


def test_cutoff_before_natural_eof_does_not_require_a_trailer(tmp_path, monkeypatch):
    first = gzip.compress(record(1) + record(1 + 10**9))
    monkeypatch.setattr(data, "_CHUNK", len(first) - 8)
    path = tmp_path / "out.gz"
    data._stream_statuses(Archive(first), "orders", MEMBER, 1, path, 1)
    assert gzip.decompress(path.read_bytes()) == record(1)


@pytest.mark.parametrize("reader", ["trades", "diffs"])
@pytest.mark.parametrize("truncated", [False, True])
def test_json_cut_in_final_chunk_checks_trailer(tmp_path, reader, truncated):
    stop = (b'{"coin":"ETH","time":"2025-12-01T00:00:31.0"}\n' if reader == "trades"
            else b'{"coin":"BTC","oid":9,"raw_book_diff":"remove"}\n')
    payload = gzip.compress(stop)
    if truncated:
        payload = payload[:-1]
    archive = tar_bytes([("hour.gz", payload)])

    class Source:
        def read_range(self, url, first, last):
            return archive[first:last + 1]

        def open(self, url, span):
            return io.BytesIO(self.read_range(url, *span))

    def read():
        out = tmp_path / "out.gz"
        if reader == "trades":
            cutoff = data._time_ns("2025-12-01T00:00:01.0")
            return data._stream_trades(Source(), "trades", "hour.gz", "BTC", cutoff, out, 1)
        return data._stream_diffs(Source(), "diffs", "hour.gz", "BTC", 0, set(), set(), {}, set(), out, 1)

    if truncated:
        with pytest.raises(data.FetchError, match="truncated"):
            read()
    else:
        assert read()["records"] == 0
