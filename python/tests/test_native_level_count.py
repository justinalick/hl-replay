"""Native snapshots contain orders at every advertised level."""

import struct

import pytest

from hyperghost.frame_ring import FRAME, decode


@pytest.mark.parametrize("bid", [True, False])
def test_nonempty_level_has_an_order(bid):
    def packet(lots, orders):
        body = b"SOL" + struct.pack("<qQI", 1, lots, orders)
        return FRAME.pack(
            FRAME.size + len(body) - 4, b"HGB1", 1, 10, 9, 8, 4, 2, 3,
            int(bid), int(not bid), 0, 0,
        ) + body

    # Zero-size orders can remain in a book until removal.
    assert decode(packet(0, 1))[1] == 10
    for lots in (0, 2):
        with pytest.raises(ValueError, match="order count"):
            decode(packet(lots, 0))
