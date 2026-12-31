"""Collect Linux host evidence beside live_watch and evaluate one declared run."""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import time
from pathlib import Path

from watch_report import audit, count

DAY = 86400
# Live.memory always exports these, even at zero. Other parts are optional.
BASE_MEMORY = {
    f'hyperghost_memory_bytes{{part="{part}"}}'
    for part in ("books", "books_at_checkpoint", "events_since_checkpoint",
                 "lines", "copy_hashes", "timings")
}
LIMITS = ("max_age_ms", "max_unverified", "max_gap_seconds", "max_compare_seconds",
          "max_checkpoint_seconds", "memory_limit", "max_growth", "clients", "buffer_bytes")


def validate(plan):
    for key in LIMITS:
        if type(plan[key]) is not int or plan[key] < 0 or (not plan[key] and key != "max_growth"):
            raise ValueError(key)
    coins = plan["coins"]
    if not isinstance(coins, list) or not coins or not all(isinstance(c, str) and c for c in coins):
        raise ValueError("coins")
    if len(coins) != len(set(coins)) or plan["clients"] * plan["buffer_bytes"] >= plan["memory_limit"]:
        raise ValueError("duplicate market or insufficient service memory")
    if not 10 <= plan["max_gap_seconds"] <= 60:
        raise ValueError("expected a 10–60 second scrape gap limit")


def process(pid):
    root = Path("/proc") / str(pid)
    status = (root / "status").read_text().splitlines()
    fields = {s.split(":")[0]: int(s.split()[1]) * 1024 for s in status
              if s.startswith(("VmRSS:", "VmHWM:"))}
    return dict(pid=pid, start=int((root / "stat").read_text().rsplit(")", 1)[1].split()[19]),
                rss=fields["VmRSS"], peak=fields["VmHWM"])


def peers(pid):
    """Established TCP sockets belonging to this node on its peer ports."""
    root = Path("/proc") / str(pid)
    sockets = set()
    for fd in (root / "fd").iterdir():
        try:
            target = os.readlink(fd)
        except FileNotFoundError:
            continue
        if target.startswith("socket:["):
            sockets.add(target[8:-1])
    n = 0
    for net in ("tcp", "tcp6"):
        path = root / "net" / net
        if not path.exists() and net == "tcp6":
            continue
        for line in path.read_text().splitlines()[1:]:
            row = line.split()
            if row[3] == "01" and row[9] in sockets and any(
                    int(addr.split(":")[-1], 16) in (4001, 4002) for addr in row[1:3]):
                n += 1
    return n


def disk(device):
    for line in Path("/proc/diskstats").read_text().splitlines():
        row = line.split()
        if row[2] == device:
            return dict(ops=int(row[3]) + int(row[7]), ms=int(row[6]) + int(row[10]))
    raise ValueError("unknown disk")


def client_limits(pid):
    """Read only the two public server settings into the evidence."""
    argv = (Path("/proc") / str(pid) / "cmdline").read_bytes().split(b"\0")
    def flag(name, default):
        if name not in argv:
            return default
        if argv.count(name) != 1:
            raise ValueError("ambiguous client limits")
        return int(argv[argv.index(name) + 1])
    return flag(b"--max-clients", 256), flag(b"--max-buffer-mb", 64) << 20


def checkpoint_candidate(path):
    # Match the live reader's height_in_name and checkpoint exclusions.
    if path.name.endswith(".tmp") or "replica_cmds" in str(path):
        return False
    heights = re.findall(r"[0-9]{6,}", path.name)
    if not heights:
        return False
    height = heights[-1].lstrip("0") or "0"
    return len(height) <= 20 and int(height) < 2**64 - 1


def capture(args, plan):
    validate(plan)
    if args.node == args.server or min(args.node, args.server) <= 0:
        raise ValueError("expected distinct node and server PIDs")
    if client_limits(args.server) != (plan["clients"], plan["buffer_bytes"]):
        raise ValueError("declared client limits disagree with the server")
    args.directory.mkdir(mode=0o700)
    watch = args.directory / "watch.jsonl"
    cmd = [sys.executable, str(Path(__file__).with_name("live_watch.py")),
           "--out", str(watch), "--seconds", str(DAY + 60),
           "--port", str(args.port), "--metrics", f"http://127.0.0.1:{args.metrics_port}"]
    for coin in plan["coins"]:
        cmd.extend(["--coin", coin])
    with (args.directory / "host.jsonl").open("x", buffering=1) as log:
        def write(kind, **data):
            print(json.dumps(dict(kind=kind, t=time.time(), mono=time.monotonic(), **data),
                             allow_nan=False), file=log)
        write("plan", limits=plan, device=args.device)
        previous = {}
        last = None
        with subprocess.Popen(cmd) as child:
            try:
                while child.poll() is None:
                    started = time.monotonic()
                    try:
                        current = disk(args.device)
                        changed = {}
                        for path in args.checkpoints.iterdir():
                            if not checkpoint_candidate(path):
                                continue
                            try:
                                stat = path.stat()
                            except FileNotFoundError:
                                continue
                            if stat.st_size and path.is_file():
                                changed[path.name] = (stat.st_mtime_ns, stat.st_size)
                        writes = [v for k, v in changed.items() if previous.get(k) != v]
                        latency = None
                        if last and current["ops"] > last["ops"]:
                            latency = (current["ms"] - last["ms"]) / (current["ops"] - last["ops"])
                        write("sample", server=process(args.server), node=process(args.node),
                              watcher=process(child.pid), peers=peers(args.node), disk=current,
                              io_ms=latency, checkpoint_writes=writes if last else [])
                        previous, last = changed, current
                    except (OSError, ValueError, KeyError) as error:
                        if child.poll() is None:
                            write("gap", error=str(error))
                    if child.poll() is not None:
                        break
                    time.sleep(max(0, 5 - (time.monotonic() - started)))
            finally:
                if child.poll() is None:
                    child.terminate()
        write("end", status=child.returncode)


def evaluate(host, watch, attested):
    if host[0]["kind"] != "plan" or host[-1]["kind"] != "end":
        raise ValueError("incomplete host log")
    plan = host[0]["limits"]
    validate(plan)
    result = audit(watch, coins=plan["coins"], min_seconds=DAY,
                   **{k: plan[k] for k in LIMITS[:4]})
    failures = result["failures"]

    def fail(key):
        failures[key] = failures.get(key, 0) + 1

    if not attested:
        fail("mainnet_and_unattended_operation_unconfirmed")
    for event in host:
        for k in ("t", "mono"):
            if type(event[k]) not in (float, int) or not 0 <= event[k] < float("inf"):
                raise ValueError("bad host timestamp")
    if host[-1]["status"] != 0:
        fail("watcher_failed")
    samples = [r for r in host[1:-1] if r["kind"] == "sample"]
    if len(samples) < 2:
        raise ValueError("insufficient host samples")
    if len(samples) != len(host) - 2:
        fail("host_gap")
    peaks = {}
    for name in ("server", "node", "watcher"):
        if len({(count(s[name]["pid"]), count(s[name]["start"])) for s in samples}) != 1:
            fail(name + "_restart")
        peaks[name] = max(count(s[name]["peak"]) for s in samples)
        if any(not 0 < count(s[name]["rss"]) <= s[name]["peak"] for s in samples):
            fail("bad_rss")
    for left, right in zip(host, host[1:]):
        dt = right["mono"] - left["mono"]
        if not 0 < dt <= plan["max_gap_seconds"] or abs(right["t"] - left["t"] - dt) > 1:
            fail("host_gap_or_clock_step")
    if any(len({s[k]["pid"] for k in ("node", "server", "watcher")}) != 3 for s in samples):
        fail("shared_process")
    if samples[-1]["mono"] - samples[0]["mono"] < DAY:
        fail("host_too_short")
    if any(not count(s["peers"]) for s in samples):
        fail("no_peers")
    if any(b["disk"][k] < a["disk"][k] for a, b in zip(samples, samples[1:]) for k in ("ops", "ms")):
        fail("disk_counter_reset")
    if not any(s["checkpoint_writes"] for s in samples):
        fail("checkpoint_writes_unobserved")
    rows = [r for r in watch if r["kind"] == "metrics"]
    if min(rows[-1]["t"], samples[-1]["t"]) - max(rows[0]["t"], samples[0]["t"]) < DAY:
        fail("short_overlap")
    if rows[0]["t"] < host[0]["t"] or rows[-1]["t"] > host[-1]["t"]:
        fail("watch_outside_capture")
    floors, counters = [], {}
    max_rss = 0
    last = None
    checkpoint_at = rows[0]["t"]
    resets = []
    for row in rows:
        v = row["values"]
        try:
            if not isinstance(v, dict) or "metrics_error" in row or not v:
                # A failed scrape (watch_report counts it) has no counters. It is
                # no reset, and the next sample is compared with the last one read.
                raise ValueError("failed scrape")
            current = {k: count(x) for k, x in v.items() if k.split("{")[0].endswith("_total")}
            for k, old in counters.items():
                if k not in current or current[k] < old:
                    fail("counter_reset")
                    resets.append(dict(t=row["t"], counter=k))
            counters = current
            if count(v["hyperghost_bad_checkpoints_total"]):
                fail("bad_checkpoint")
            matched = count(v["hyperghost_checkpoints_matched_total"])
            rss = count(v["process_resident_memory_bytes"])
            max_rss = max(max_rss, rss)
            parts = {k: count(x) for k, x in v.items() if k.startswith("hyperghost_memory_bytes{")}
            books = parts['hyperghost_memory_bytes{part="books"}']
            queued = [count(x) for k, x in v.items() if k.startswith("hyperghost_read_ahead_bytes{")]
            if not queued or not BASE_MEMORY.issubset(parts) or not rss:
                raise ValueError("incomplete memory telemetry")
        except (KeyError, ValueError, TypeError):
            fail("missing_telemetry")
            continue
        if row["t"] - checkpoint_at > plan["max_checkpoint_seconds"]:
            fail("checkpoint_gap")
        if last is not None and matched != last:
            if matched != last + 1:
                fail("unobserved_checkpoint")
            checkpoint_at = row["t"]
            floors.append(None)
        last = matched
        if floors and row["t"] - checkpoint_at <= 30:
            if floors[-1] is None or rss < floors[-1]["rss"]:
                floors[-1] = dict(t=row["t"], matched=matched, rss=rss, reserved=sum(parts.values()),
                                  books=books, backlog=sum(queued), residual=rss-sum(parts.values()))
    if rows[-1]["t"] - checkpoint_at > plan["max_checkpoint_seconds"]:
        fail("checkpoint_gap")
    if len(floors) < 6:
        fail("insufficient_checkpoints")
    n = max(1, len(floors)//6)
    growth = {k: statistics.median(r[k] for r in floors[-n:]) -
                 statistics.median(r[k] for r in floors[:n])
              for k in ("rss", "reserved", "books", "backlog", "residual")} if floors else {}
    if growth and growth["rss"] > plan["max_growth"]:
        fail("rss_growth")
    peak = max(peaks["server"], max_rss)
    projected = peak + plan["clients"] * plan["buffer_bytes"]
    if projected > plan["memory_limit"]:
        fail("memory_limit")
    result.update(passed=not failures, limits=plan, peaks=peaks, projected_bytes=projected,
                  floors=floors, growth=growth, counter_resets=resets)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    collect = modes.add_parser("collect")
    collect.add_argument("directory", type=Path)
    collect.add_argument("plan", type=Path)
    collect.add_argument("--node", type=int, required=True)
    collect.add_argument("--server", type=int, required=True)
    collect.add_argument("--device", required=True)
    collect.add_argument("--checkpoints", type=Path, required=True)
    collect.add_argument("--port", type=int, default=8000)
    collect.add_argument("--metrics-port", type=int, default=9184)
    report = modes.add_parser("report")
    report.add_argument("directory", type=Path)
    report.add_argument("--attest-mainnet-unattended", action="store_true")
    args = parser.parse_args()
    try:
        if args.mode == "collect":
            capture(args, json.loads(args.plan.read_text()))
            return 0
        def rows(name):
            with (args.directory / name).open() as source:
                return list(map(json.loads, source))
        result = evaluate(rows("host.jsonl"), rows("watch.jsonl"), args.attest_mainnet_unattended)
        print(json.dumps(result, allow_nan=False))
        return 0 if result["passed"] else 1
    except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError) as e:
        print(f"invalid evidence: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
