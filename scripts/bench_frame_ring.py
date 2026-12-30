"""Same-thread send and receive of identical HGB1 packets with validation."""

import socket, struct, tempfile, time
from pathlib import Path
from hyperghost.frame_ring import Ring, FRAME, decode, follows


def bench(n=10000):
    body = b"BTC" + b"".join(struct.pack("<qQI", 1000 + i, 10, 1) for i in range(20))
    frames = [
        FRAME.pack(
            FRAME.size + len(body) - 4, b"HGB1", 1, i, i, 0, 1, 5, 3, 0, 20, 0, 0
        )
        + body
        for i in range(n + 1000)
    ]
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "ring"
        a, b = socket.socketpair()
        with a, b, Ring(path, capacity=512) as tx, Ring.attach(path) as rx:
            last = None

            def unix(packet):
                nonlocal last
                stamp = decode(packet)
                follows(last, stamp)
                a.sendall(packet)
                data = b.recv(len(packet), socket.MSG_WAITALL)
                now = decode(data)
                follows(last, now)
                last = now
                return data

            def ring(packet):
                tx.publish(packet)
                return rx.read()

            for operation in (unix, ring):
                ns = []
                for frame in frames:
                    start = time.perf_counter_ns()
                    data = operation(frame)
                    ns.append(time.perf_counter_ns() - start)
                    if data != frame:
                        raise RuntimeError("corrupt delivery")
                times = sorted(ns[1000:])
                print(
                    operation.__name__,
                    len(body) + FRAME.size,
                    "bytes",
                    n,
                    "samples",
                    dict(
                        zip(
                            ("p50", "p99", "p99.9"),
                            (times[int(n * p)] for p in (0.5, 0.99, 0.999)),
                        )
                    ),
                )


if __name__ == "__main__":
    bench()
