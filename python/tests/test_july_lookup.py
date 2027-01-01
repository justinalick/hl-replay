"""Compare every bundled slot to a forward walk of each archive."""

from datetime import datetime

from hyperghost import _july2026 as july


def test_index_offsets():
    idx = july.index()
    for name, archive in idx["archives"].items():
        position = 0
        for day, sizes in sorted(archive["sizes"].items()):
            for h in archive["order"]:
                size = sizes[h]
                t = datetime.strptime(day, "%Y%m%d").replace(hour=h)
                actual = july.locate(name, t, idx)
                if size is None:
                    assert actual is None
                else:
                    assert actual == (position, size)
                    position += 512 + size + (-size % 512)


def test_custom_order_and_updated_sizes():
    archive = {"order": [2, 0, 1], "sizes": {"20260701": [None, 12, 512]}}
    idx = {"archives": {"custom": archive}}
    at = datetime(2026, 7, 1, 1)
    assert july.locate("custom", at, idx) == (1024, 12)
    archive["sizes"]["20260701"][2] += 1
    assert july.locate("custom", at, idx) == (1536, 12)
    assert july.locate("custom", at.replace(day=2), idx) is None
