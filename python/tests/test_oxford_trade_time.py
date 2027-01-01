"""Only a trade's top-level time determines when to stop scanning an hour."""

import gzip
import io
import json
from pathlib import Path
import runpy

import pytest

from hyperghost import data


@pytest.mark.parametrize("reader", ["package", "extractor"])
@pytest.mark.parametrize("nested", [False, True])
def test_other_coin_cannot_end_window_on_nested_time(tmp_path, monkeypatch, reader, nested):
    early = "2025-12-01T00:00:00.0"
    cutoff = data._time_ns("2025-12-01T00:00:01.0")
    meta = {"time": "2025-12-01T00:05:00.0"} if nested else {}
    other = {"coin": "ETH", "metadata": meta, "time": early}
    trade = {"coin": "BTC", "side": "B", "px": "100", "sz": "1", "time": early,
             "side_info": [{"oid": 1, "twap_id": None}, {"oid": 2, "twap_id": None}]}
    payload = gzip.compress(b"".join(json.dumps(r, separators=(",", ":")).encode() + b"\n"
                                     for r in (other, trade)))
    if reader == "package":
        monkeypatch.setattr(data, "_find_tar_member", lambda *args: (0, len(payload)))
        monkeypatch.setattr(data, "_Member", lambda *args: io.BytesIO(payload))
        out = tmp_path / "trades.gz"
        data._stream_trades(None, "url", "member", "BTC", cutoff, out, 1)
        lines = gzip.decompress(out.read_bytes()).splitlines()
    else:
        script = Path(__file__).resolve().parents[2] / "scripts" / "extract_oxford_fixture.py"
        if not script.exists():
            pytest.skip("source extractor unavailable")
        path = tmp_path / "trades" / "20251201" / "0.gz"
        path.parent.mkdir(parents=True)
        path.write_bytes(payload)
        stream = runpy.run_path(str(script))["stream_trades"]
        monkeypatch.setitem(stream.__globals__, "MIRROR", tmp_path)
        lines, *_ = stream("BTC", "20251201", 0, 0, cutoff)
    assert [json.loads(line) for line in lines] == [trade]
