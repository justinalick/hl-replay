"""Activity at risk over an inclusive block window, with independent denominators."""

import argparse
import calendar
import gzip
import json
import re
from datetime import datetime
from decimal import MAX_PREC, Context, Decimal
from fractions import Fraction

# Match node::parse_time_ns. A trailing Z belongs to fractional timestamps.
_NODE_TIME = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})(?:\.([0-9]{1,9})Z?)?"
)


def _ns(stamp):
    match = _NODE_TIME.fullmatch(stamp)
    if not match:
        raise ValueError("invalid node timestamp")
    whole, fraction = match.groups("")
    seconds = calendar.timegm(datetime.fromisoformat(whole).timetuple())
    value = seconds * 10**9 + int(fraction.ljust(9, "0"))
    if not 0 <= value < (1 << 64):
        raise ValueError("node timestamp outside unsigned nanosecond range")
    return value


def records(path):
    with (gzip.open if str(path).endswith(".gz") else open)(path, "rt") as source:
        for line in source:
            yield json.loads(line)


def node_activity(diffs, fills, market):
    """Return matched node write ages and public maker prints by height."""
    ages, tape, _ = _activity(diffs, fills, market)
    return ages, tape


def _activity(diffs, fills, market):
    writes = {}
    for row in diffs:
        h = row["block_number"]
        if h in writes:
            raise ValueError("duplicate diff height")
        writes[h] = (_ns(row["block_time"]), _ns(row["local_time"]))
    stamps = {h: times[0] for h, times in writes.items()}
    tape = {}
    ages = {}
    for row in fills:
        h = row["block_number"]
        if h in tape:
            raise ValueError("duplicate fill height")
        block_time = _ns(row["block_time"])
        stamps.setdefault(h, block_time)
        tape[h] = [
            (e["tid"], e["px"], e["sz"])
            for _, e in row["events"]
            if e["coin"] == market and e["crossed"] is False
        ]
        if h in writes:
            stamp, write = writes[h]
            if stamp != block_time:
                raise ValueError("mismatched block timestamps")
            ages[h] = max(write, _ns(row["local_time"])) - stamp
    return ages, tape, stamps


def trace_ages(rows, market, reader, generation=1, *, stamps=None):
    """Select one reader from decision_trace JSONL. Omitted decisions stay missing."""
    ages, rejected, seen = {}, set(), set()
    for row in rows:
        if (row["market"], row["reader"], row["generation"]) != (
            market,
            reader,
            generation,
        ):
            continue
        h = row["height"]
        if h in seen:
            raise ValueError("duplicate decision")
        seen.add(h)
        if stamps is not None and h in stamps and "recorded_chain" in row:
            recorded = row["recorded_chain"]
            if type(recorded) is not int or recorded != stamps[h]:
                raise ValueError(f"mismatched trace and node block timestamps at {h}")
        if row.get("decision") is not None:
            ages[h] = row["decision"] - row["chain"]
            if row.get("accepted") is not True or row.get("uncrossed") is not True:
                rejected.add(h)
    return ages, rejected


def score(first, last, limit_ns, ages, tape, *, rejected=(), desk=None):
    """Tape and optional private fills map heights to (unique ID, price, size) lists."""
    if first > last or type(limit_ns) is not int or limit_ns <= 0:
        raise ValueError("invalid window or age budget")
    labels = ("total", "missing", "stale", "ineligible", "unavailable")
    totals = {
        k: {"blocks": 0, "trades": 0, "notional": Decimal(0), "unknown_blocks": 0}
        for k in labels
    }
    if desk is not None:
        for row in totals.values():
            row.update(desk_fills=0, desk_notional=Decimal(0), unknown_desk_blocks=0)
    seen = {}, {}
    exact = Context(prec=MAX_PREC)
    worst = None
    start = None
    rejected = set(rejected)
    for h in range(first, last + 1):
        age = ages.get(h)
        reasons = []
        if age is None:
            reasons.append("missing")
        elif type(age) is not int or age < 0:
            rejected.add(h)
        elif age >= limit_ns:
            reasons.append("stale")
        if h in rejected:
            reasons.append("ineligible")
        if reasons:
            reasons.append("unavailable")
            if start is None:
                start = h
            if worst is None or h - start > worst[1] - worst[0]:
                worst = (start, h)
        else:
            start = None
        targets = [totals[key] for key in ["total"] + reasons]
        for row in targets:
            row["blocks"] += 1
        for i, source in enumerate((tape, desk)):
            if source is None:
                continue
            if h not in source:
                for row in targets:
                    row["unknown_desk_blocks" if i else "unknown_blocks"] += 1
                continue
            for trade, px, size in source[h]:
                event = h, Decimal(str(px)), Decimal(str(size))
                if not all(x.is_finite() and x > 0 for x in event[1:]):
                    raise ValueError("invalid execution")
                if trade in seen[i]:
                    if seen[i][trade] != event:
                        raise ValueError("conflicting execution")
                    continue
                seen[i][trade] = event
                notional = exact.multiply(event[1], event[2])
                field = "desk_notional" if i else "notional"
                for row in targets:
                    row["desk_fills" if i else "trades"] += 1
                    row[field] = exact.add(row[field], notional)
    total = totals["total"]
    for row in totals.values():
        for metric in list(row):
            if metric.startswith("unknown"):
                continue
            missing = total[
                "unknown_desk_blocks" if metric.startswith("desk") else "unknown_blocks"
            ]
            row[metric + "_share"] = (
                float(Fraction(row[metric]) / Fraction(total[metric]))
                if total[metric] and (metric == "blocks" or not missing)
                else None
            )
    return dict(longest_unavailable=worst, **totals)


def main():
    from hyperghost import node_fixture_paths

    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--market", default="SOL")
    p.add_argument("--ms", type=int, required=True)
    p.add_argument("--diffs")
    p.add_argument("--fills")
    p.add_argument("--trace")
    p.add_argument("--reader")
    p.add_argument("--first", type=int)
    p.add_argument("--last", type=int)
    args = p.parse_args()
    if bool(args.trace) != bool(args.reader):
        p.error("provide both --trace and --reader")
    if args.diffs or args.fills:
        if not (args.diffs and args.fills):
            p.error("provide both node streams")
        paths = vars(args)
    else:
        paths = node_fixture_paths(args.market)
    ages, tape, stamps = _activity(
        records(paths["diffs"]), records(paths["fills"]), args.market
    )
    rejected = set()
    if args.trace:
        ages, rejected = trace_ages(
            records(args.trace), args.market, args.reader, stamps=stamps
        )
    if (args.trace or args.diffs) and (args.first is None or args.last is None):
        p.error("specify the scheduled --first and --last heights")
    result = score(
        args.first if args.first is not None else min(tape),
        args.last if args.last is not None else max(tape),
        args.ms * 10**6,
        ages,
        tape,
        rejected=rejected,
    )
    print(json.dumps(result, default=str, indent=2))


if __name__ == "__main__":
    main()
