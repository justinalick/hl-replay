import gzip
import io

import pytest

from hyperghost import data


def source(monkeypatch, line):
    payload = gzip.compress(line)
    monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, len(payload)))
    monkeypatch.setattr(data, "_Member", lambda *args: io.BytesIO(payload))


@pytest.mark.parametrize("second", [0, 2])
def test_trade_tail_without_newline_keeps_fills_and_lookahead(tmp_path, monkeypatch, second):
    line = (b'{"coin":"BTC","side":"B","px":"100","sz":"1","time":"2025-12-01T00:00:0%d.0",'
            b'"side_info":[{"oid":1,"twap_id":null},{"oid":2,"twap_id":null}]}' % second)
    source(monkeypatch, line)
    cutoff = data._time_ns("2025-12-01T00:00:01.0")
    out = tmp_path / "trades.gz"
    stats = data._stream_trades(None, "url", "member", "BTC", cutoff, out, 1)
    if second:
        assert stats["late"] == {2}
    else:
        assert stats["fills"] == {2: 1}
        assert len(gzip.decompress(out.read_bytes()).splitlines()) == 1


def test_final_diff_can_establish_the_window_boundary(tmp_path, monkeypatch):
    source(monkeypatch, b'{"coin":"BTC","oid":9,"raw_book_diff":"remove"}')
    result = data._stream_diffs(None, "url", "member", "BTC", 0, set(), set(),
                                {}, set(), tmp_path / "diffs.gz", 1)
    assert result["stopped_at"] == "remove"
