"""Compare three readers on one reconciled schedule. All interval fields are ns."""

import argparse
import calendar
import gzip
import json
import shutil
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack
from pathlib import Path

from live_soak import WebSocket

now = time.monotonic_ns
MS = 1_000_000


def stamp(s):
    date, _, fraction = s.partition(".")
    return calendar.timegm(time.strptime(date, "%Y-%m-%dT%H:%M:%S")) * 10**9 + int(
        fraction.ljust(9, "0")[:9])


def distribution(values):
    ordered = sorted(values)
    n = len(ordered)
    result = {"n": n}
    for name, p in (("p50", 500), ("p99", 990), ("p99.9", 999), ("max", 1000)):
        result[name] = ordered[(n * p + 999) // 1000 - 1] if n else None
        if p < 1000:
            result[name + "_provisional"] = n * (1000 - p) < 100_000
    return result


def calibrate(plan, market, first_height):
    """Use a separate held-out curve and observed clock intervals, never this run."""
    if plan["coin"] != market or not plan["strategy"] or not 0 < plan["end_height"] < first_height:
        raise ValueError("need earlier calibration data for this market")
    clear = plan["clear_to"]
    if type(clear) is not int or clear < 1:
        raise ValueError("no statistically clear profitable range")
    horizons = plan["horizon_ns"][str(clear)]
    gaps = plan["receipt_gaps_ns"]
    if not horizons or not gaps or any(type(x) is not int or x <= 0 for x in horizons + gaps):
        raise ValueError("expected positive observed durations")
    # Conservative lower 5th percentile of the time spanned by clear_to
    # active blocks. Reserve the measured outgoing budget before the decision.
    reserve = plan["outbound_ns"]
    if type(reserve) is not int or reserve < 0:
        raise ValueError("invalid outbound budget")
    age = sorted(horizons)[(len(horizons) - 1) // 20] - reserve
    silence = min(age, distribution(gaps)["p99"])
    if silence <= 0:
        raise ValueError("no remaining decision budget")
    return age, silence


def score(rows, age_ns, silence_ns):
    """One row per scheduled opportunity, including undelivered blocks."""
    stages = {"schedule_to_decision": [], "write_to_reader": [], "apply": [],
              "apply_to_decode": [], "decode_to_decision": [], "age": []}
    pending = []
    accepted = valid = reversed_clocks = missing = 0
    previous = rows[0]["scheduled"]
    blackout = 0
    for r in rows:
        pending.append((r["scheduled"], 1))
        r["accepted"] = False
        if any(r.get(k) is None for k in ("receipt", "applied", "decode", "decision")):
            missing += 1
            continue
        decision = r["decision"]
        pending.append((decision, -1))
        intervals = [decision - r["scheduled"], r["receipt"] - r["write"],
                     r["applied"] - r["receipt"], r["decode"] - r["applied"],
                     decision - r["decode"], decision - r["chain"]]
        silence = decision - previous
        blackout = max(blackout, silence)
        # Rejected decisions count for silence too, but one reversed
        # timestamp must not move the reader's observed clock backwards.
        previous = max(previous, decision)
        if min(*intervals, silence) < 0:
            reversed_clocks += 1
            continue
        for series, value in zip(stages.values(), intervals):
            series.append(value)
        if intervals[-1] < age_ns and silence < silence_ns:
            r["accepted"] = True
            accepted += 1
            valid += int(r["uncrossed"])
    backlog = high = drain = 0
    for t, delta in sorted(pending, key=lambda x: (x[0], -x[1])):
        if backlog == 0:
            start = t
        backlog += delta
        high = max(high, backlog)
        if not backlog:
            drain = max(drain, t - start)
    return dict(opportunities=len(rows), accepted=accepted, accepted_uncrossed=valid,
                rejected_fraction=1 - accepted / len(rows), missing=missing,
                clock_reversals=reversed_clocks, high_water_blocks=high,
                longest_blackout=max(blackout, rows[-1]["scheduled"] - previous),
                longest_drain=None if backlog else drain, undrained=backlog,
                stages={k: distribution(v) for k, v in stages.items()})


def read_fixture(paths, n):
    streams = {}
    for name, key in (("raw_book_diffs", "diffs"), ("order_statuses", "statuses"), ("fills", "fills")):
        if key in paths:
            with gzip.open(paths[key], "rb") as f:
                streams[name] = [f.readline() for _ in range(n)]
    frames = []
    for group in zip(*streams.values()):
        headers = [json.loads(line) for line in group]
        h = headers[0]["block_number"]
        if any(r["block_number"] != h for r in headers) or (frames and h != frames[-1][0] + 1):
            raise ValueError("fixture discontinuity")
        frames.append((h, stamp(headers[0]["block_time"]),
                       max(stamp(r["local_time"]) for r in headers), group))
    return list(streams), frames


def run(a, paths, root, stack):
    import hyperghost

    coin = paths["coin"]
    decimals = paths["sz_decimals"]
    names, frames = read_fixture(paths, a.blocks + 1)
    if a.calibration:
        plan = json.loads(Path(a.calibration).read_text())
        age, silence = calibrate(plan, coin, frames[0][0])
    else:
        plan = None
        age, silence = a.age_ms * MS, a.silence_ms * MS
    ck = root / "checkpoints"
    ck.mkdir()
    shutil.copy(paths["checkpoints"][0], ck)
    files = []
    for name in names:
        directory = root / f"node_{name}_by_block/hourly/20261217"
        directory.mkdir(parents=True)
        files.append(stack.enter_context((directory / "1").open("wb", buffering=0)))
    # Warm up both readers before subscribing. The initial L2 image is
    # the synchronization barrier and is excluded from timed opportunities.
    for f, line in zip(files, frames[0][3]):
        f.write(line)
    ready = threading.Event()
    proc = stack.enter_context(subprocess.Popen(
        [a.binary, "--trace", str(root), "--market", f"{coin}={decimals}",
         "--checkpoints", str(ck), "--for", "1800"], stdout=subprocess.PIPE, text=True))
    stack.callback(proc.terminate)
    port, epoch, uncertainty = map(int, proc.stdout.readline().split())
    base, utc, stop = min(((now(), time.time_ns(), now()) for _ in range(8)),
                          key=lambda x: x[2] - x[0])
    uncertainty += stop - base
    origin = base + epoch - utc
    ws = WebSocket(port)
    stack.enter_context(ws.s)
    ws.send(1, json.dumps(dict(method="subscribe", subscription=dict(
        type="l2Book", coin=coin, nLevels=1))).encode())
    wire = iter(ws)
    for raw in wire:
        msg = json.loads(raw)
        if msg["channel"] == "l2Book" and msg["data"]["height"] == frames[0][0]:
            break
    outputs = {k: {} for k in ("rust", "python", "websocket")}
    last = frames[-1][0]
    done = threading.Event()
    errors = []

    def native():
        for line in proc.stdout:
            h, receive, apply, decode, decision, result = line.split()
            h = int(h)
            outputs["rust"][h] = dict(receipt=origin + int(receive), applied=origin + int(apply),
                                      decode=origin + int(decode), decision=origin + int(decision),
                                      uncrossed=result == "true")
            if h == last:
                return

    def python_reader():
        py = hyperghost.Live(root, ck, {coin: decimals})
        start = now()
        while py.poll_block(1)["block"] is None:
            if now() - start > 10**10:
                raise RuntimeError("Python seed timeout")
            time.sleep(.001)
        ready.set()
        while not done.is_set():
            item = py.poll_block(1)
            h = item["block"]
            if h is None:
                py.wait(.001)
                continue
            decoded = now()
            levels = item["markets"][coin]["l2"]
            result = len(levels) == 2 and levels[0][1] < levels[1][1]
            decision = now()
            # Bound mapping error when descheduled across the FFI boundary.
            before, (at, receipt, applied), after = min(
                ((now(), py._n.last_apply_ages(), now()) for _ in range(5)),
                key=lambda x: x[2] - x[0])
            if at != h:
                raise RuntimeError("buffered reset")
            sample = (before + after) // 2
            outputs["python"][h] = dict(receipt=sample - receipt, applied=sample - applied,
                                        decode=decoded, decision=decision, uncrossed=result,
                                        bracket_ns=after - before)
            if h == last:
                return

    def subscriber():
        for raw in wire:
            msg = json.loads(raw)
            if msg["channel"] != "l2Book":
                continue
            decoded = now()
            data = msg["data"]
            bids, asks = data["levels"]
            result = bool(bids and asks and float(bids[0]["px"]) < float(asks[0]["px"]))
            h = data["height"]
            outputs["websocket"][h] = dict(decode=decoded, decision=now(), uncrossed=result)
            if h == last:
                return
            if a.stress and h == frames[len(frames)//2][0]:
                time.sleep(.25)

    def worker(fn):
        try:
            fn()
        except Exception as e:
            errors.append(repr(e))

    workers = [threading.Thread(target=worker, args=(f,), daemon=True)
               for f in (native, python_reader, subscriber)]
    for thread in workers:
        thread.start()
    if not ready.wait(12):
        raise RuntimeError(f"reader startup failed: {errors}")
    schedule = []
    zero = now() + 50 * MS
    for i, (h, chain, written, group) in enumerate(frames[1:], 1):
        scheduled = zero + chain - frames[1][1]
        time.sleep(max(0, scheduled - now()) / 1e9)
        if a.stress and i == a.blocks // 4:
            time.sleep(.3)  # accumulate overdue scheduled writes
        if a.stress and i == 3 * a.blocks // 4:
            for j, f in enumerate(files):
                files[j] = stack.enter_context(Path(f.name).with_name("2").open("wb", buffering=0))
        for f, line in zip(files, group):
            if a.stress and i == a.blocks // 3 and f is files[-1]:
                time.sleep(.2)
            write = now()
            f.write(line)
        schedule.append(dict(market=coin, generation=1, height=h, scheduled=scheduled,
                             recorded_chain=chain, recorded_write=written, write=write,
                             chain=scheduled - (written - chain)))
    until = now() + 10**10
    for thread in workers:
        thread.join(max(0, until - now()) / 1e9)
    done.set()
    report = dict(coin=coin, utc_ns=utc, monotonic_ns=base, uncertainty_ns=uncertainty,
                  stress=a.stress, errors=errors, limits_ns=dict(age=age, silence=silence),
                  strategy=plan["strategy"] if plan else "uncrossed probe", readers={})
    with Path(a.out).open("x") as output:
        for name, records in outputs.items():
            rows = []
            sequences = {h: i for i, h in enumerate(records, 1)}
            for scheduled in schedule:
                h = scheduled["height"]
                data = records.get(h, {})
                row = dict(scheduled, reader=name, sequence=sequences.get(h),
                           known_height=h if data else None, **data)
                if name == "websocket":
                    for field in ("receipt", "applied"):
                        row[field] = outputs["rust"].get(h, {}).get(field)
                rows.append(row)
            report["readers"][name] = score(rows, age, silence)
            for row in rows:
                print(json.dumps(row), file=output)
    return report


def main():
    import hyperghost
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--coin", choices=["SOL", "xyz:GOLD"], required=True)
    p.add_argument("--binary", default="target/release/examples/serve_latency")
    p.add_argument("--blocks", type=int, default=100)
    p.add_argument("--calibration")
    p.add_argument("--age-ms", type=int)
    p.add_argument("--silence-ms", type=int)
    p.add_argument("--stress", action="store_true")
    p.add_argument("--out", required=True)
    a = p.parse_args()
    if a.calibration and (a.age_ms is not None or a.silence_ms is not None):
        p.error("choose calibration or explicit limits")
    if not 12 <= a.blocks <= 9999 or (not a.calibration and min(a.age_ms or 0, a.silence_ms or 0) <= 0):
        p.error("need 12..9999 timed blocks and positive limits")
    for coin in ("SOL", "xyz:GOLD"):
        replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths(coin))
        if replay.report["checkpoints_checked"] < 1:
            raise RuntimeError(f"{coin} did not reconcile")
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        report = run(a, hyperghost.node_fixture_paths(a.coin), Path(tmp), stack)
    print(json.dumps(report, indent=2))
    return int(bool(report["errors"] or any(
        r["missing"] or r["clock_reversals"] for r in report["readers"].values())))


if __name__ == "__main__":
    raise SystemExit(main())
