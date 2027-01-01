"""A conditional order rests only once its trigger fires."""
import gzip
import io
import json
import lzma
import runpy

import pytest

from hyperghost import data
from test_data import EXTRACTOR, RECORD, tar_bytes


@pytest.mark.parametrize("activation", [59, 60, 61])
@pytest.mark.parametrize("reader", ["fetch", "mirror"])
def test_in_window_open_cannot_admit_a_future_activation(tmp_path, monkeypatch, activation, reader):
    def status(t, oid, code=1):
        stop = int(oid == 20)
        return RECORD.pack(t * 10**9, 1, 0, code, 1, 100, 1, oid, 0, 0, 0, stop,
                           0, 0, 0, 5 * stop, 3 * stop, 100 * stop, 1)

    raw = status(0, 10) + status(55, 15) + status(56, 20) + status(activation, 20, 9) + status(62, 30)
    statuses = gzip.compress(raw)
    diffs = gzip.compress(b"".join(
        b'{"user":"0x1","oid":%d,"coin":"BTC","side":"A","px":"100","raw_book_diff":{"new":{"sz":"1"}}}\n'
        % oid for oid in (10, 15, 20, 30)))
    if reader == "fetch":
        member = "20251201/btc_00.data.gz"
        archive = lzma.compress(tar_bytes([(member, statuses)]))
        monkeypatch.setattr(data._Http, "open", lambda *args: io.BytesIO(archive))
        st = data._stream_statuses(data._Http(1), "url", member, 60, tmp_path / "statuses.gz", 1)
        assert 20 in st["opens"] and 20 not in st["terminal"]
        monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, len(diffs)))
        monkeypatch.setattr(data, "_Member", lambda *args: io.BytesIO(diffs))
        out = tmp_path / "diffs.gz"
        data._stream_diffs(None, "url", "diffs", "BTC", max(st["opens"]), st["entries"],
                           st["terminal"], {}, set(), out, 1)
        lines = gzip.decompress(out.read_bytes()).splitlines()
    else:
        if not EXTRACTOR.is_file():
            pytest.skip("source extractor unavailable")
        script = runpy.run_path(str(EXTRACTOR))
        path = tmp_path / "book_diffs" / "20251201" / "ex0.gz"
        path.parent.mkdir(parents=True)
        path.write_bytes(diffs)
        stream = script["stream_diffs"]
        monkeypatch.setitem(stream.__globals__, "MIRROR", tmp_path)
        rows, _, _, opens = script["statuses_from"](io.BytesIO(statuses), 60)
        window = script["window_sets"](rows, [], set())
        assert 20 in opens and 20 not in window[1]
        lines, *_ = stream("BTC", "20251201", 0, max(opens), window)
    assert [json.loads(line)["oid"] for line in lines] == ([10, 15, 20] if activation < 60 else [10, 15])
