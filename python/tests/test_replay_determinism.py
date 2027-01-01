"""Reproduce the same order and fee history across forks and fresh interpreters."""

import json
import os
import random
import subprocess
import sys
from collections import Counter
from fractions import Fraction
from io import StringIO

import hyperghost as hg
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio
from hyperghost.rolling_fees import RollingFees


def _continue(desk, seed):
    rng = random.Random(seed)
    trace, fees = desk.hooks
    maker, taker = desk.orders
    cuts = []
    for i in range(40):
        assert desk.step()
        if i < 34:
            side = rng.choice(("bid", "ask"))
            tif = rng.choice(("alo", "gtc", "ioc"))
            if tif == "ioc":
                price = 950000 if side == "bid" else 850000
            else:
                price = rng.choice(desk.depth("BTC", 3)[int(side == "ask")])[0]
            desk.submit("BTC", side, price, rng.randrange(50, 200), tif)
            if desk.open and rng.randrange(2):
                desk.cancel(rng.choice(tuple(desk.open)))

        # Reconcile each cut in integer tick-lots (BTC has six decimals).
        assert desk.positions["BTC"] == sum(f.signed for f in desk.fills)
        charge = sum(
            f.price * f.lots * (450 if f.liquidity == "taker" else -10)
            for f in desk.fills
        )
        assert fees.trading == Fraction(charge, 1_000_000)
        cuts.append((
            desk.ts_ns,
            desk.depth("BTC", 3),
            tuple(desk.states.items()),
            desk.positions["BTC"],
            str(fees.trading),
        ))

    assert desk.states[maker].status == "canceled"
    assert desk.states[taker].cancel_missed
    assert any((row["after"]["ahead"] or 0) > 0 for row in trace.rows)
    assert fees.trading and sum(f.lots for f in desk.fills) > 100
    # Several orders may fill in one block. The trace groups legs by order.
    assert Counter(
        ((row["market"], row["order"]), f["ts_ns"], f["price"], f["signed"], f["liquidity"])
        for row in trace.rows for f in row["fills"]
    ) == Counter(
        (f.key, f.ts_ns, f.price, f.signed, f.liquidity) for f in desk.fills
    )
    stream = StringIO()
    trace.write(stream)
    return (json.dumps(cuts) + "\n" + stream.getvalue()).encode("ascii")


def _replay(seed):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    desk = Portfolio([replay], latency=3, hooks=[Trace(2), RollingFees([(0, -10, 450)])])
    assert desk.step()
    maker = desk.submit("BTC", "bid", desk.depth("BTC", 2)[0][1][0], 100)
    taker = desk.submit("BTC", "bid", 950000, 100, "ioc")
    assert desk.step()
    desk.cancel(maker)
    desk.cancel(taker)
    # Both cancels are in flight across the fork. One will miss a fill.
    branch = desk.fork()
    expected = _continue(desk, seed)
    assert _continue(branch, seed) == expected
    return expected


def test_replay_bytes_survive_fork_and_process_settings():
    def run(hash_seed, threads):
        env = dict(
            os.environ,
            PYTHONHASHSEED=hash_seed,
            POLARS_MAX_THREADS=threads,
            RAYON_NUM_THREADS=threads,
        )
        return subprocess.check_output([sys.executable, __file__], env=env, timeout=60)

    assert run("41", "1") == run("137", "3")


if __name__ == "__main__":
    sys.stdout.buffer.write(_replay(260101))
