import gzip
import io

import pytest

from hyperghost import data


@pytest.mark.parametrize("symbol", [b'"coin": "BTC"', b'"coin":"B\\u0054C"'])
def test_trade_filter_accepts_equivalent_json_spellings(tmp_path, monkeypatch, symbol):
    line = (b'{%s,"side":"B","px":"100","sz":"1","time":"2025-12-01T00:00:00.0",'
            b'"side_info":[{"oid":1,"twap_id":null},{"oid":2,"twap_id":null}]}\n' % symbol)
    payload = gzip.compress(line)
    monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, len(payload)))
    monkeypatch.setattr(data, "_Member", lambda *args: io.BytesIO(payload))
    cutoff = data._time_ns("2025-12-01T00:00:01.0")
    stats = data._stream_trades(None, "url", "member", "BTC", cutoff, tmp_path / "t.gz", 1)
    assert stats["fills"] == {2: 1}


def test_diff_filter_decodes_escaped_symbols(tmp_path, monkeypatch):
    payload = gzip.compress(
        b'{"coin":"B\\u0054C","oid":1,"raw_book_diff":{"new":{"sz":"1"}}}\n'
        b'{"coin":"BTC","oid":9,"raw_book_diff":"remove"}\n'
    )
    monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, len(payload)))
    monkeypatch.setattr(data, "_Member", lambda *args: io.BytesIO(payload))
    result = data._stream_diffs(None, "url", "member", "BTC", 1, {1}, set(),
                                {}, set(), tmp_path / "diffs.gz", 1)
    assert result["records"] == 1
