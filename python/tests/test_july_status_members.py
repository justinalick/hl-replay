"""July status records may cross chunks within an hour file, never two files."""

import gzip
import lzma
from datetime import timedelta
from pathlib import Path

import pytest
from test_data import Server, tar_bytes

from hyperghost import _july2026, data


@pytest.mark.parametrize("cut", [69, 70, 71])
def test_lagged_hour_checks_each_member(monkeypatch, tmp_path, cut):
    start = "2026-07-19T00:00Z"
    t = data._parse_start(start)
    day = f"{t:%Y%m%d}"
    records = [(int(t.timestamp() + s) * 10**9).to_bytes(8, "little") + bytes(62) for s in (0, 1800)]
    raw = b"".join(records)
    members = []
    for hour, body in enumerate((raw[:cut], raw[cut:])):
        archive, name = _july2026.members("BTC", t + timedelta(hours=hour), True)["rejected_statuses"]
        members.append((name, lzma.compress(body)))
    sizes = [len(b) for _, b in members] + [None] * 22
    idx = {"starts": {day: [0, -1800] + [None] * 22}, "truncated": {},
           "archives": {archive: {"order": list(range(24)), "sizes": {day: sizes}}}}
    monkeypatch.setattr(_july2026, "index", lambda: idx)
    p = tmp_path / "files" / archive / "content"
    p.parent.mkdir(parents=True)
    p.write_bytes(tar_bytes(members))

    dest = tmp_path / "out"
    server = Server(tmp_path)
    try:
        if cut == 70:
            path = data.fetch_july_2026_rejected("BTC", start, dest=dest, base_url=server.base)
            assert gzip.decompress(Path(path).read_bytes()) == b"".join(r[:54] for r in records)
        else:
            with pytest.raises(data.DatasetError, match="whole 70-byte records"):
                data.fetch_july_2026_rejected("BTC", start, dest=dest, base_url=server.base)
            assert not list(dest.iterdir())
    finally:
        server.close()
