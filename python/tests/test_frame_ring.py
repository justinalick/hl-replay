import struct
import os
import pytest
from hyperghost.frame_ring import Ring, Gap, FRAME, SLOT

pytestmark = pytest.mark.skipif(os.name != "posix", reason="POSIX locks")


def packet(h, *, coin=b"BTC", ts=None, verified=0):
    body = coin + struct.pack("<qQI", 1, 2, 1)
    return FRAME.pack(
        FRAME.size + len(body) - 4, b"HGB1", 1, h, h if ts is None else ts,
        verified, 1, 5, len(coin), 1, 0, 0, 0
    ) + body


def test_slow_consumer_recovers_without_disrupting_another(tmp_path):
    path = tmp_path / "ring"
    with Ring(path, slots=2) as w, Ring.attach(path) as fast, Ring.attach(path) as slow:
        assert slow.read() is None
        for h in range(1, 5):
            w.publish(packet(h))
            assert fast.read() == packet(h)
        with pytest.raises(Gap):
            slow.read()
        assert slow.recover() == (3, packet(4))
        w.publish(packet(5))
        assert slow.read() == fast.read() == packet(5)
        with pytest.raises(Gap):
            w.publish(packet(7))
        with pytest.raises(ValueError):
            w.publish(packet(6)[:-1])
        with pytest.raises(FileExistsError):
            Ring(path)


def test_oversize_does_not_publish(tmp_path):
    path = tmp_path / "ring"
    with Ring(path, slots=2, capacity=60) as w, Ring.attach(path) as r:
        with pytest.raises(ValueError):
            w.publish(packet(1))
        assert r.read() is None


@pytest.mark.parametrize(
    "inconsistent",
    [
        packet(43, coin=b"ETH", verified=40),
        packet(42, verified=40),
        packet(44, verified=40),
        packet(43, ts=39, verified=40),
        packet(43, verified=39),
    ],
    ids=["symbol", "behind", "ahead", "time", "checkpoint"],
)
def test_recovery_preserves_source_continuity(tmp_path, inconsistent):
    path = tmp_path / "ring"
    with Ring(path, slots=2) as w, Ring.attach(path) as r:
        w.publish(packet(40, verified=40))
        assert r.read() == packet(40, verified=40)
        for h in (41, 42, 43):
            w.publish(packet(h, verified=40))
        with pytest.raises(Gap):
            r.read()

        # Simulate a complete slot with a valid packet from the wrong stream or block.
        start = w._offset(w.seq) + SLOT.size
        w.buf[start : start + len(inconsistent)] = inconsistent
        with pytest.raises(Gap):
            r.recover()

        # Failed recovery must leave the original cursor and skipped count intact.
        good = packet(44, verified=40)
        w.publish(good)
        assert r.recover() == (3, good)


@pytest.mark.parametrize("bid", [True, False])
@pytest.mark.parametrize("duplicate", [True, False])
def test_publish_rejects_out_of_order_depth(tmp_path, bid, duplicate):
    def levels(second):
        return (
            FRAME.pack(FRAME.size + 39, b"HGB1", 1, 1, 1, 0, 1, 5, 3,
                       2 if bid else 0, 0 if bid else 2, 0, 0)
            + b"BTC"
            + struct.pack("<qQIqQI", 100, 2, 1, second, 1, 1)
        )

    path = tmp_path / "ring"
    with Ring(path, slots=2) as w, Ring.attach(path) as r:
        with pytest.raises(ValueError):
            w.publish(levels(100 if duplicate else (101 if bid else 99)))
        assert r.read() is None
        good = levels(99 if bid else 101)
        assert w.publish(good) == 1
        assert r.read() == good
