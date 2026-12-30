import struct
import os
import pytest
from hyperghost.frame_ring import Ring, Gap, FRAME

pytestmark = pytest.mark.skipif(os.name != "posix", reason="POSIX locks")


def packet(h):
    return (
        FRAME.pack(FRAME.size + 19, b"HGB1", 1, h, h, 0, 1, 5, 3, 1, 0, 0, 0)
        + b"BTC"
        + struct.pack("<qQI", 1, 2, 1)
    )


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
