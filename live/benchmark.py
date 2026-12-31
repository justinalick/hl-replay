"""Synthetic timing probes. No sockets, not an exchange latency estimate."""

import json
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter_ns

from hg_live._oms import transition

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal, encode
from hg_live.ledger import Ledger, _manifest, execution_summary
from hg_live.strategy import Frame


def bench(fn, count=1000):
    for _ in range(20):
        fn()
    samples = []
    for _ in range(count):
        start = perf_counter_ns()
        fn()
        samples.append(perf_counter_ns() - start)
    samples.sort()
    return {
        "p50_ns": median(samples),
        "p99_ns": samples[(count * 99 - 1) // 100],
        "samples": count,
    }


def run():
    result = {}

    def fill():
        if transition("cancel_pending", 10, 2, "fill", 3) != ("cancel_pending", 5, 5):
            raise RuntimeError("bad fill")

    result["python_to_rust_transition"] = bench(fill, 20000)
    h = Health(Instrument("SOL", 2, 2, 1), 20, 20, 10, 2, 30, lambda _: None)
    f = Frame("SOL", 1, 12, 100, 100, 1, 90, 91, 12)
    c, r = Clocks(101, 101, 1, 100), Reference(90, 91, 100, 0)
    h.observe(f, c, r)
    result["freshness"] = bench(lambda: h.check(c, r))
    with TemporaryDirectory() as root:
        j = Journal(Path(root) / "account.sqlite", "0x" + "1" * 40, "SOL")
        b = Ledger(j)
        result["sqlite_full_wal_append"] = bench(
            lambda: j.append("probe", {"test": 1}), 250
        )
        prev = 0
        for n in (100, 1000, 10000, 50000):
            with j.tx() as db:
                db.executemany(
                    "INSERT INTO orders VALUES(?,?,?,?,?,?,?,?,?)",
                    (
                        (f"0x{i:032x}", "maker", i, 10, 1000000, 10, 0, "filled", 123)
                        for i in range(prev + 1, n + 1)
                    ),
                )
            prev = n

            def active():
                if b.snapshot(j.db)["working"]:
                    raise RuntimeError("active order")

            result[f"working_set_read_after_{n}_terminal_orders"] = bench(active, 500)
        fills = [
            dict(
                kind="fill",
                oid=i,
                trade=i,
                qty=10,
                price=1000000,
                token="USDC",
                fee=1,
                pnl=0,
                crossed=False,
                time=i,
            )
            for i in range(1, 10001)
        ]
        expected = execution_summary(fills)
        with j.tx() as db:
            db.executemany(
                "INSERT INTO trades VALUES(?,?,?,1)",
                ((f["oid"], f["trade"], encode(f)) for f in fills),
            )

        def scan():
            if (
                _manifest(
                    j.db.execute("SELECT oid,tid,body FROM trades ORDER BY oid,tid")
                )
                != expected
            ):
                raise RuntimeError("execution mismatch")

        result["execution_scan_10000_fills"] = bench(scan, 100)
        j.close()
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    run()
