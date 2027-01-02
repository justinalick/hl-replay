"""Hours of the July 2026 dataset on disk, joined into stretches that a run
can cross. The public face is :func:`hyperghost.data.july_2026_stretches`;
the checks at a seam are in ``src/oxford/hours.rs``."""

from __future__ import annotations

import hashlib
import json
import os

import hyperghost

from . import _july2026
from ._hyperghost import OxfordHours

# Blocks the ten coins together can go without a book diff. The step from the
# last block of one hour to the first of the next is 1 or 2 in practice, or 0 when the files are cut inside
# a block.
MAX_SEAM_BLOCKS = 10


def _name(t):
    return f"{t:%Y-%m-%dT%H:%MZ}"


def _versions(paths):
    return tuple((s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
                 for s in map(os.stat, paths))


def _check_read(hours):
    from . import data

    for hour in hours:
        if _versions(hour["paths"]) != hour["versions"]:
            raise data.FetchError(f"July files changed while reading {hour['hour']}, retry with stable inputs")


class Stretch:
    """Consecutive hours that one run can cross: iterate once for the
    verified windows, one hour in memory at a time (two that share a block
    are one window). ``market`` and ``start``
    (the first hour) are known at once, ``hours`` (those replayed) and
    ``ended`` (why no later hour was joined, None at the end of the range)
    when it has been iterated over."""

    def __init__(self, market, native, windows, i, count, first, limit):
        self.market, self.start = market, _name(windows[i][0]["hour"])
        self.hours: list[str] = []
        self.ended: str | None = None
        self.done = False
        self._native, self._all, self._i, self._count = native, windows, i, count
        self._first, self._limit = first, limit

    def __iter__(self):
        if self._first is None:
            raise RuntimeError("a stretch can be iterated over once: ask for the stretches again")
        session, self._first = self._first, None
        end = self._i + self._count
        while True:
            r = hyperghost.OxfordReplay.__new__(hyperghost.OxfordReplay)
            r._coin, r._session, r._loader = self.market, session, "data.july_2026_stretches"
            before = session.without_events()
            del session
            self.hours += [_name(x["hour"]) for x in self._all[self._i]]
            self._i += 1
            yield r
            del r  # before the next hour is loaded
            if self._i == end:
                self.ended, self.done = self._limit, True
                return
            try:
                session = self._native.load(self._i, 1, before)
            except RuntimeError as e:
                self.ended = f"{_name(self._all[self._i][0]['hour'])} does not continue the hour before it: {e}"
                self.done = True
                return
            finally:
                _check_read(self._all[self._i])


def start_ns(stretch) -> int:
    """The UTC start of a stretch's first hour."""
    from . import data

    return int(data._parse_start(stretch.start).timestamp()) * 10**9


class Stretches:
    """See :func:`hyperghost.data.july_2026_stretches`. ``runs`` lists
    ``{"from", "hours", "ended"}`` per stretch and ``left_out`` the hours in
    no stretch with the reason, as far as iterated."""

    def __init__(self, coin, start, hours, dest):
        self.market = _july2026.check_coin(coin)
        self._hours = _july2026.local_hours(coin, start, hours, dest)
        self.runs: list[dict] = []
        self.left_out: list[dict] = []

    def __iter__(self):
        from . import data

        self.runs, self.left_out = [], []
        group, why = [], None
        for x in [*self._hours, None]:
            if x is not None and x["paths"]:
                x = dict(x, versions=_versions(x["paths"]))
                for kind, path in zip(_july2026._KINDS, x["paths"]):
                    if data._sha256(path) != x["manifest"][kind].get("sha256"):
                        raise data.FetchError(f"{path}: SHA-256 differs from the July manifest, fetch this hour again")
                step = x["manifest"]["first_block"] - group[-1]["manifest"]["last_block"] if group else 1
                if 0 <= step <= MAX_SEAM_BLOCKS:
                    group.append(x)
                    continue
                why = f"blocks are missing before {_name(x['hour'])}"
                yield from self._group(group, why)
                group = [x]
                continue
            if group:
                yield from self._group(group, None if x is None else f"{_name(x['hour'])} is missing: {x['reason']}")
                group = []
            if x is not None:
                self.left_out.append({"hour": _name(x["hour"]), "reason": x["reason"]})

    def _group(self, hours, why):
        """The stretches of hours whose blocks follow one another."""
        # Two hours whose files are cut inside one block are read as one.
        windows = []
        for x in hours:
            if windows and x["manifest"]["first_block"] == windows[-1][-1]["manifest"]["last_block"]:
                windows[-1].append(x)
            else:
                windows.append([x])
        native = OxfordHours([[x["paths"] for x in w] for w in windows], self.market)
        # Construction reads the edges of every window. Each load later
        # reopens the current window, including when continuing a stretch.
        _check_read(hours)
        i = 0
        while i < len(windows):
            count = native.reach(i)
            session = error = None
            # Then alone: a later hour may be at fault. If the hour could not
            # even be read, loading it says why.
            for n in dict.fromkeys((max(count, 1), 1)):
                try:
                    session, count = native.load(i, n), n
                    break
                except RuntimeError as e:
                    error = e
                finally:
                    _check_read(windows[i])
            if session is None:
                self.left_out += [{"hour": _name(x["hour"]), "reason": f"it fails its checks: {error}"}
                                  for x in windows[i]]
                i += 1
                continue
            limit = why if i + count == len(windows) else (
                f"{_name(windows[i + count][0]['hour'])} touches orders that the hours before it say were not resting")
            s = Stretch(self.market, native, windows, i, count, session, limit)
            del session
            yield s
            if s._first is not None:  # not wanted: still find out where it ends
                for _ in s:
                    pass
            if not s.done:
                raise RuntimeError("iterate over a stretch to its end before asking for the next")
            self.runs.append({"from": s.start, "hours": len(s.hours), "ended": s.ended})
            i = s._i


# --- as a window of a backtest config -------------------------------------

def _spec(spec):
    unknown = sorted(set(spec) - {"label", "july_2026", "start", "hours", "dir"})
    if unknown or "start" not in spec or "dir" not in spec:
        raise ValueError(f"window {spec.get('label')!r}: a july_2026 window has the keys july_2026 (the coin), start, "
                         "hours, dir and label")
    return spec["july_2026"], spec["start"], spec.get("hours", 24), spec["dir"]


def stretches(spec) -> Stretches:
    return Stretches(*_spec(spec))


def bounds(spec):
    """(coin, first block, last block) of a window. Two hours can each hold a
    part of the block they meet in, so the first block does not count as
    shared with a window that ends in it."""
    have = [x["manifest"] for x in _july2026.local_hours(*_spec(spec)) if x["paths"]]
    if not have:
        raise ValueError(f"window {spec.get('label')!r}: the dataset has none of its hours")
    return _july2026.check_coin(spec["july_2026"]), have[0]["first_block"], have[-1]["last_block"]


def files_sha256(spec) -> str:
    """One SHA-256 over those of the files a window can read."""
    pairs = sorted((x["manifest"][k]["file"], x["manifest"][k]["sha256"])
                   for x in _july2026.local_hours(*_spec(spec)) if x["paths"] for k in _july2026._KINDS)
    return hashlib.sha256(json.dumps(pairs).encode()).hexdigest()


def caveats(rows) -> list[str]:
    """What the results of ``july_2026`` windows add to a config's caveats,
    from the ``stretches`` and ``left_out`` of its rows."""
    seen = {}
    for r in rows:
        if "stretches" in r:
            # Labels are optional and may repeat. Variants of the same
            # window share its first replayed hour, unlike disjoint windows.
            seen.setdefault((r["market"], r["stretches"][0]["from"]), r)
    if not seen:
        return []
    out = ["The July 2026 data has no snapshots of the book. Hours were run as one only where the orders and queues "
           "on both sides of the seam agreed. An order that nothing touches in a stretch is not seen, so the size "
           "ahead of a simulated order is a lower bound."]
    for r in seen.values():
        label, market = r["window"], r["market"]
        name = f"Window {label!r}" if label else f"A {market} window"
        if len(r["stretches"]) > 1:
            parts = "; ".join(f"{x['from']}, {x['hours']} h" for x in r["stretches"])
            why = "; ".join(x["ended"] for x in r["stretches"] if x["ended"])
            out.append(f"{name} ran as {len(r['stretches'])} separate stretches ({parts}). Each started flat with a "
                       f"fresh strategy, and what it held at its end was valued at the mid. Why: {why}.")
        if r["left_out"]:
            hours = ", ".join(x["hour"] for x in r["left_out"])
            out.append(f"{name} lacks {len(r['left_out'])} of its hours, which are in no result: {hours}.")
        if r["early"]:
            out.append(f"{name} has hours {_july2026.EARLY}.")
    return out


def run(jobs, one_stretch):
    """The rows of several jobs on one ``july_2026`` window. The window is
    loaded once: every job runs over each hour before the next is read.

    ``one_stretch(windows, jobs)`` runs them over one stretch and returns a
    row per job. A row's numbers are summed over the stretches, a dict under
    ``_buckets`` key by key, and ``stretches`` keeps each one's own."""
    spec = jobs[0]["window"]
    source = stretches(spec)
    parts, about = [], []
    for s in source:
        parts.append(one_stretch(s, jobs))
        about.append({"from": s.start, "hours": len(s.hours), "ended": s.ended})
    if not parts:
        raise ValueError(f"window {spec.get('label')!r}: none of its hours can be replayed. First: "
                         f"{source.left_out[0]['hour']}, {source.left_out[0]['reason']}")
    rows = []
    for k, job in enumerate(jobs):
        mine = [p[k] for p in parts]
        row = {"window": spec.get("label"), "market": source.market, "params": job["params"]}
        for key, x in mine[0].items():
            if isinstance(x, dict):
                row[key] = {}
                for r in mine:
                    for b, v in r[key].items():
                        row[key][b] = row[key].get(b, 0.0) + v
            else:
                row[key] = None if x is None else sum(r[key] for r in mine)
        row["stretches"] = [{**a, **{key: r[key] for key in ("net", "fills", "position")}} for a, r in zip(about, mine)]
        row["left_out"], row["early"] = source.left_out, is_early(spec)
        rows.append(row)
    return rows


def is_early(spec) -> bool:
    return _july2026.parse_hours(spec["start"], spec.get("hours", 24))[0] < _july2026.PAID_PLACES_FROM
