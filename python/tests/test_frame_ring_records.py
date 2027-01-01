"""Check the full HGB1 record spans, including the final execution."""

import struct

import pytest

from hyperghost.frame_ring import FRAME, decode


@pytest.mark.parametrize("bids,asks", [(0, 0), (0, 20), (20, 0), (20, 20)])
def test_depth_and_execution_boundaries(bids, asks):
    body = b"SOL"
    body += b"".join(struct.pack("<qQI", -i, 10, 1) for i in range(bids))
    body += b"".join(struct.pack("<qQI", i + 1, 20, 2) for i in range(asks))
    body += struct.pack("<QBqQ", 42, 0, -1, 1) * 500
    body += struct.pack("<QBqQ", 42, 1, 1, 2**64 - 1)
    header = FRAME.pack(
        FRAME.size + len(body) - 4, b"HGB1", 1, 13, 12, 11, 4, 2, 3, bids, asks, 0, 501
    )
    good = header + body
    assert decode(good) == ((1, "SOL", 4, 2), 13, 12, 11)
    for broken in (good[:-17] + b"\x02" + good[-16:], good[:-8] + bytes(8)):
        with pytest.raises(ValueError, match="execution"):
            decode(broken)
