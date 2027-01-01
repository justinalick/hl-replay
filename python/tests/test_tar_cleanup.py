"""Keep exceptions alive so garbage collection cannot mask leaked handles."""

import io

import pytest

from hyperghost import data


def test_failed_status_request_leaves_no_writer_open(monkeypatch, tmp_path):
    opened = []
    make = data._GzipOut

    def writer(*args):
        opened.append(make(*args))
        return opened[-1]

    class Broken:
        def open(self, url):
            raise data.FetchError("unavailable")

    monkeypatch.setattr(data, "_GzipOut", writer)
    with pytest.raises(data.FetchError, match="unavailable") as exc:
        data._stream_statuses(Broken(), "orders", "member", 60, tmp_path / "out.gz", 1)
    assert exc.value and all(out.fh.closed for out in opened)


@pytest.mark.parametrize("reader", ["trades", "diffs"])
def test_output_open_failure_closes_member(monkeypatch, tmp_path, reader):
    source = io.BytesIO()
    monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, 12))
    monkeypatch.setattr(data, "_Member", lambda *args: source)
    out = tmp_path / "missing" / "out.gz"
    with pytest.raises(FileNotFoundError) as exc:
        if reader == "trades":
            data._stream_trades(None, "trades", "member", "BTC", 0, out, 1)
        else:
            data._stream_diffs(None, "diffs", "member", "BTC", 0, set(), set(), {}, set(), out, 1)
    assert exc.value and source.closed


def test_gzip_setup_failure_closes_underlying_file(monkeypatch):
    file = io.BytesIO()
    monkeypatch.setattr(data, "open", lambda *args: file, raising=False)

    def fail(**kwargs):
        raise OSError("header write failed")

    monkeypatch.setattr(data.gzip, "GzipFile", fail)
    with pytest.raises(OSError, match="header write") as exc:
        data._GzipOut("out", 1)
    assert exc.value and file.closed


def test_gzip_trailer_failure_closes_underlying_file(monkeypatch):
    file = io.BytesIO()
    monkeypatch.setattr(data, "open", lambda *args: file, raising=False)

    class Writer:
        def __init__(self, **kwargs):
            pass

        def close(self):
            raise OSError("trailer write failed")

    monkeypatch.setattr(data.gzip, "GzipFile", Writer)
    out = data._GzipOut("out", 1)
    with pytest.raises(OSError, match="trailer write") as exc:
        out.close()
    assert exc.value and file.closed
