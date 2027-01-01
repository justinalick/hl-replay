"""POSIX single-writer, multiple-reader HGB1 transport.

Create a fresh private file per publisher epoch. Each participant opens
its own handle with Ring.attach(path). Feed complete length-prefixed
native packets to publish(), then poll read() on independent handles.
The latest packet is a depth snapshot. On overrun call recover() to
explicitly accept missing executions and resume at that snapshot.
Reconcile missing executions separately. Never truncate or reuse a live
file. Locks favor correctness over throughput. No thread sharing per handle.
"""

import mmap, os, struct
from contextlib import contextmanager

try:
    import fcntl
except ImportError:
    fcntl = None

HEADER = struct.Struct("<4sIIQ")
FRAME = struct.Struct("<I4sQQQQIIBBBBI")
SLOT = struct.Struct("<QI")
_LEVEL = struct.Struct("<q8xI")
_FILL = struct.Struct("<8xB8xQ")
LIMIT = (1 << 20) + 4


class Gap(RuntimeError):
    """The reader must explicitly resynchronize."""


def decode(packet):
    """Validate HGB1 boundaries and return identity and clocks."""
    if len(packet) < FRAME.size or len(packet) > LIMIT:
        raise ValueError("invalid HGB1 length")
    size, magic, rev, h, t, v, px, sz, n, b, a, flags, f = FRAME.unpack_from(packet)
    if (
        magic != b"HGB1"
        or size + 4 != len(packet)
        or not rev
        or v > h
        or not n
        or flags
        or max(b, a) > 20
        or FRAME.size + n + 20 * (a + b) + 25 * f != len(packet)
    ):
        raise ValueError("invalid HGB1 header")
    name = packet[FRAME.size : FRAME.size + n].decode("utf8")
    offset = FRAME.size + n
    for levels, descending in ((b, True), (a, False)):
        if not levels:
            continue
        end = offset + levels * _LEVEL.size
        previous = None
        for price, orders in _LEVEL.iter_unpack(packet[offset:end]):
            if not orders:
                raise ValueError("invalid HGB1 order count")
            if previous is not None and (price >= previous if descending else price <= previous):
                raise ValueError("HGB1 levels must be strictly best first")
            previous = price
        offset = end
    if f:
        for side, lots in _FILL.iter_unpack(memoryview(packet)[offset:]):
            if side > 1 or not lots:
                raise ValueError("invalid execution")
    return (rev, name, px, sz), h, t, v


def follows(last, now):
    _check_continuity(last, now, 1)


def _check_continuity(last, now, advance):
    if last and (
        last[0] != now[0]
        or last[1] + advance != now[1]
        or last[2] > now[2]
        or last[3] > now[3]
    ):
        raise Gap("source discontinuity, start a new publisher epoch")


class Ring:
    def __init__(self, path, *, slots=128, capacity=65536, create=True):
        if fcntl is None:
            raise OSError("requires POSIX file locks")
        if create and not (2 <= slots <= 65536 and FRAME.size < capacity <= LIMIT):
            raise ValueError("invalid dimensions")
        self.writer = create
        self.seq = 0
        self.last = None
        self.file = os.open(
            path, os.O_CREAT | os.O_EXCL | os.O_RDWR if create else os.O_RDONLY, 0o600
        )
        try:
            with self._lock():
                if create:
                    os.ftruncate(
                        self.file, HEADER.size + slots * (SLOT.size + capacity)
                    )
                    os.write(self.file, HEADER.pack(b"HGR1", slots, capacity, 0))
                head = os.pread(self.file, HEADER.size, 0)
                if len(head) != HEADER.size:
                    # Opened between the writer's create and its header.
                    raise ValueError("ring not ready")
                magic, slots, capacity, _ = HEADER.unpack(head)
                if (
                    magic != b"HGR1"
                    or not 2 <= slots <= 65536
                    or not FRAME.size < capacity <= LIMIT
                    or os.fstat(self.file).st_size
                    != HEADER.size + slots * (SLOT.size + capacity)
                ):
                    raise ValueError("damaged ring header")
                self.slots, self.capacity = slots, capacity
                self.buf = mmap.mmap(
                    self.file,
                    0,
                    access=mmap.ACCESS_WRITE if create else mmap.ACCESS_READ,
                )
        except Exception:
            os.close(self.file)
            raise

    @classmethod
    def attach(cls, path):
        return cls(path, create=False)

    @contextmanager
    def _lock(self):
        fcntl.flock(self.file, fcntl.LOCK_EX if self.writer else fcntl.LOCK_SH)
        try:
            yield
        finally:
            fcntl.flock(self.file, fcntl.LOCK_UN)

    def _offset(self, i):
        return HEADER.size + (i - 1) % self.slots * (SLOT.size + self.capacity)

    def publish(self, packet):
        packet = bytes(packet)
        if not self.writer or len(packet) > self.capacity:
            raise ValueError("wrong mode or packet too large")
        now = decode(packet)
        follows(self.last, now)
        i = self.seq + 1
        off = self._offset(i)
        with self._lock():
            SLOT.pack_into(self.buf, off, 0, 0)
            start = off + SLOT.size
            self.buf[start : start + len(packet)] = packet
            SLOT.pack_into(self.buf, off, i, len(packet))
            struct.pack_into("<Q", self.buf, HEADER.size - 8, i)
        self.seq, self.last = i, now
        return i

    def _read(self, recover):
        if self.writer:
            raise ValueError("attach an independent reader")
        with self._lock():
            latest = HEADER.unpack_from(self.buf)[3]
            if latest == self.seq:
                return None
            if latest < self.seq or (not recover and latest - self.seq > self.slots):
                raise Gap("overrun or epoch reset")
            i = latest if recover else self.seq + 1
            off = self._offset(i)
            generation, n = SLOT.unpack_from(self.buf, off)
            if generation != i or n > self.capacity:
                raise Gap("incomplete slot")
            start = off + SLOT.size
            packet = self.buf[start : start + n]
        now = decode(packet)
        # Recovery skips packets, but each ring sequence still represents one block.
        _check_continuity(self.last, now, i - self.seq)
        self.seq, self.last = i, now
        return packet

    def read(self):
        return self._read(False)

    def recover(self):
        """Return (skipped frame count, snapshot). Never replay skipped fills.

        Raise Gap if the latest snapshot conflicts with the last accepted frame.
        """
        old = self.seq
        pkt = self._read(True)
        return max(0, self.seq - old - 1), pkt

    def close(self):
        if self.file is not None:
            self.buf.close()
            os.close(self.file)
            self.file = None

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()
