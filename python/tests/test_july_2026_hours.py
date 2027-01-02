"""Many hours of the July 2026 dataset as one run, offline: the bundled
Oxford window cut into pieces that stand in for hours."""

import gzip
import json
from datetime import timedelta
from pathlib import Path

import pytest
from test_data import RECORD
from test_july_2026 import START, server, zenodo  # noqa: F401  (fixtures)

import hyperghost
from hyperghost import _july2026, backtest, data, kit

FIRST = "2026-07-19T00:00Z"
T0 = data._parse_start(FIRST)


def whole_window():
    return hyperghost.OxfordReplay(*hyperghost.fixture_paths())


@pytest.fixture(scope="module")
def pieces():
    """The fixture's rows as (block time, bytes) per file, in order."""
    diffs, statuses, trades = (gzip.decompress(Path(p).read_bytes()) for p in hyperghost.fixture_paths())
    # One event per diff, in the same order: it says when the diff happened.
    when = whole_window().events()["ts_ns"].to_list()
    lines = diffs.splitlines(keepends=True)
    assert len(when) == len(lines)
    return {
        "book_diffs": list(zip(when, lines)),
        "order_statuses": [(RECORD.unpack_from(statuses, i)[0], statuses[i:i + RECORD.size])
                           for i in range(0, len(statuses), RECORD.size)],
        "trades": [(data._time_ns(json.loads(x)["time"]), x) for x in trades.splitlines(keepends=True)]}


def write(dest, pieces, n, skip=(), inside_block=False, spoil=None):
    """Cut the fixture into ``n`` hours from FIRST on and write those not in
    ``skip`` as fetched. ``inside_block``: every cut falls inside a block."""
    rows = pieces["book_diffs"]
    times = sorted({t for t, _ in rows})
    if inside_block:  # blocks whose rows can be shared between two files
        size = {}
        for t, _ in rows:
            size[t] = size.get(t, 0) + 1
        big = [t for t in times if size[t] > 5]
        cuts = [big[len(big) * k // n] for k in range(1, n)]
    else:
        cuts = [times[len(times) * k // n] for k in range(1, n)]
    number = {t: i for i, t in enumerate(times)}
    for h in range(n):
        lo, hi = cuts[h - 1] if h else 0, cuts[h] if h < n - 1 else 1 << 63
        folder, names = _july2026._names("BTC", T0 + timedelta(hours=h), 3600)
        manifest = {"schema": data.SCHEMA, "written_by": _july2026.WRITER, "coin": "BTC",
                    "date": f"{T0:%Y%m%d}", "hour": h, "window_seconds": 3600}
        for kind, all_rows in pieces.items():
            mine = [r for t, r in all_rows if lo <= t < hi]
            if inside_block:  # the first two rows of a block end the file before
                mine = mine[min(2, sum(t == lo for t, _ in all_rows)):] + [r for t, r in all_rows if t == hi][:2]
            if h == spoil and kind == "book_diffs":
                mine = mine[:100] + mine[200:]
            if h in skip:
                continue
            (dest / folder).mkdir(parents=True, exist_ok=True)
            body = gzip.compress(b"".join(mine), 1)
            (dest / folder / names[kind]).write_bytes(body)
            manifest[kind] = {"file": names[kind], "sha256": str(hash(body))}
        if h in skip:
            _july2026._note(dest, "BTC", T0 + timedelta(hours=h)).write_text(json.dumps({"reason": "lost blocks"}))
            continue
        seen = [t for t, _ in rows if lo <= t < hi]
        last = number[hi] if inside_block and h < n - 1 else number[seen[-1]]
        manifest |= {"first_block": 1000 + number[seen[0]], "last_block": 1000 + last}
        (dest / folder / names["manifest"]).write_text(json.dumps(manifest))
    return str(dest)


def window(dest, first=0, hours=2, **more):
    return {"label": f"h{first}", "july_2026": "BTC", "start": f"{T0 + timedelta(hours=first):%Y-%m-%dT%H:%MZ}",
            "hours": hours, "dir": dest, **more}


QUOTER = {"strategy": "join_touch", "params": {"size": 0.01}}


@pytest.mark.parametrize("inside_block", [False, True])
def test_hours_run_like_the_whole(tmp_path, pieces, inside_block):
    dest = write(tmp_path, pieces, 5, inside_block=inside_block)
    source = data.july_2026_stretches("BTC", FIRST, 5, dest=dest)
    # Twice as fast an order as the other, to prove that runs do not mix.
    runs = [(kit.JoinTouch(size=0.01), 2), (kit.InventorySkew(size=0.01, skew=2.0, tick=1.0), 1)]
    [sims] = [hyperghost._segments(s, runs, maker_fee=0.00015) for s in source]
    assert source.left_out == [] and [(r["hours"], r["ended"]) for r in source.runs] == [(5, None)]
    whole = whole_window()
    for sim, (strategy, latency) in zip(sims, [(kit.JoinTouch(size=0.01), 2),
                                               (kit.InventorySkew(size=0.01, skew=2.0, tick=1.0), 1)]):
        want = whole.simulate(strategy, latency=latency, maker_fee=0.00015)
        assert want.fills.height > 10
        assert sim.fills.equals(want.fills) and sim.orders.equals(want.orders)
        assert sim.pnl == want.pnl and sim.blocks == want.blocks


def test_simulate_segments_takes_a_stretch(tmp_path, pieces):
    dest = write(tmp_path, pieces, 3)
    [sim] = [hyperghost.simulate_segments(s, kit.JoinTouch(size=0.01), latency=2)
             for s in data.july_2026_stretches("btc", FIRST, 3, dest=dest)]
    assert sim.fills.equals(whole_window().simulate(kit.JoinTouch(size=0.01), latency=2).fills)
    counts = sim.assumptions["verification"]["input_counts"]
    assert counts["events"] == whole_window().report["events"]
    assert counts["resting_at_end"] == whole_window().report["resting_at_end"]


def test_single_hours_cannot_be_passed_off_as_one_run(tmp_path, pieces):
    whole = whole_window()
    with pytest.raises(ValueError, match="july_2026_stretches"):
        hyperghost.simulate_segments([whole], kit.JoinTouch(size=0.01))
    hours = [w for s in data.july_2026_stretches("BTC", FIRST, 3, dest=write(tmp_path, pieces, 3)) for w in s]
    with pytest.raises(ValueError, match="does not continue"):
        hyperghost.simulate_segments([hours[0], hours[2]], kit.JoinTouch(size=0.01))


def test_a_missing_hour_splits_the_run_and_is_named(tmp_path, pieces):
    dest = write(tmp_path, pieces, 6, skip=(2,))
    got = backtest.break_even({**QUOTER, "latencies": [1, 4], "windows": [window(dest, 0, 6)]}, workers=1)
    for row in got["rows"]:
        [w] = row["windows"]
        a, b = w["stretches"]
        # Each stretch starts a fresh clock, so two blocks have no preceding interval.
        assert row["delay_ms"] == pytest.approx(row["latency"] * 1000 * w["seconds"] / (w["blocks"] - 2))
        assert (a["from"], a["hours"], b["from"], b["hours"]) == ("2026-07-19T00:00Z", 2, "2026-07-19T03:00Z", 3)
        assert "02:00Z is missing: lost blocks" in a["ended"] and b["ended"] is None
        assert w["left_out"] == [{"hour": "2026-07-19T02:00Z", "reason": "lost blocks"}]
        assert w["net"] == pytest.approx(a["net"] + b["net"]) and w["fills"] == a["fills"] + b["fills"]
        # Each side alone gives the same, so nothing crossed the gap.
        alone = backtest.break_even({**QUOTER, "latencies": [row["latency"]],
                                     "windows": [window(dest, 0, 2), window(dest, 3, 3)]}, workers=1)
        assert [x["net"] for x in alone["rows"][0]["windows"]] == [a["net"], b["net"]]
    text = " ".join(got["caveats"])
    assert "2 separate stretches" in text and "lacks 1 of its hours" in text and "no snapshots" in text


def test_unnumbered_missing_blocks_split_the_run(tmp_path, pieces):
    dest = write(tmp_path, pieces, 4)
    for h in (2, 3):  # as if 50 blocks were lost before hour 2
        folder, names = _july2026._names("BTC", T0 + timedelta(hours=h), 3600)
        p = tmp_path / folder / names["manifest"]
        m = json.loads(p.read_text())
        p.write_text(json.dumps(m | {k: m[k] + 50 for k in ("first_block", "last_block")}))
    source = data.july_2026_stretches("BTC", FIRST, 4, dest=dest)
    for _ in source:  # not iterated over: the runs are still known
        pass
    assert [(r["hours"], r["ended"]) for r in source.runs] == [
        (2, "blocks are missing before 2026-07-19T02:00Z"), (2, None)]


def test_an_hour_that_fails_its_checks_is_left_out(tmp_path, pieces):
    dest = write(tmp_path, pieces, 4, spoil=1)
    source = data.july_2026_stretches("BTC", FIRST, 4, dest=dest)
    fills = sum(hyperghost.simulate_segments(s, kit.JoinTouch(size=0.01)).fills.height for s in source)
    assert fills and [x["hour"] for x in source.left_out] == ["2026-07-19T01:00Z"]
    assert "fails its checks" in source.left_out[0]["reason"]
    assert [(r["from"][11:13], r["hours"]) for r in source.runs] == [("00", 1), ("02", 2)]
    assert source.runs[0]["ended"]


def test_a_stretch_must_be_finished(tmp_path, pieces):
    source = data.july_2026_stretches("BTC", FIRST, 3, dest=write(tmp_path, pieces, 3, skip=(1,)))
    with pytest.raises(RuntimeError, match="to its end"):
        for s in source:
            next(iter(s))
    s = next(iter(data.july_2026_stretches("BTC", FIRST, 1, dest=tmp_path)))
    list(s)
    with pytest.raises(RuntimeError, match="once"):
        list(s)


def test_hours_not_fetched_are_an_error_not_a_gap(tmp_path, pieces):
    dest = write(tmp_path, pieces, 2)
    with pytest.raises(FileNotFoundError, match="fetch_july_2026_hours"):
        data.july_2026_stretches("BTC", FIRST, 3, dest=dest)
    p = next(tmp_path.glob("*00_3600s/*manifest.json"))
    m = json.loads(p.read_text())
    del m["first_block"]
    p.write_text(json.dumps(m))
    with pytest.raises(data.FetchError, match="older hyperghost"):
        data.july_2026_stretches("BTC", FIRST, 2, dest=dest)


def test_sweep_runs_on_july_windows(tmp_path, pieces):
    dest = write(tmp_path, pieces, 4)
    cfg = {"strategy": "join_touch", "grid": {"size": [0.01, 0.02]}, "simulate": {"latency": 2},
           "train": [window(dest, 0)], "test": [window(dest, 2)]}
    got = kit.sweep(cfg, workers=1)
    assert len(got["train"]) == 2 and got["test"][0]["stretches"][0]["hours"] == 2
    assert {w["market"] for w in got["windows"]} == {"BTC"} and all(w["files_sha256"] for w in got["windows"])
    # What follows a window changes nothing in it: its book holds no order
    # that only a later window touches.
    (tmp_path / "alone").mkdir()
    for h in (0, 1):
        folder = _july2026._names("BTC", T0 + timedelta(hours=h), 3600)[0]
        (tmp_path / folder).rename(tmp_path / "alone" / folder)
    alone = kit.sweep({**cfg, "train": [window(str(tmp_path / "alone"), 0)]}, workers=1)
    assert [{**r, "window": None} for r in alone["train"]] == [{**r, "window": None} for r in got["train"]]


def test_windows_that_meet_inside_a_block_do_not_overlap(tmp_path, pieces):
    dest = write(tmp_path, pieces, 4, inside_block=True)
    a, b = kit._bounds(window(dest, 0)), kit._bounds(window(dest, 2))
    assert a[0] == "BTC" and a[2] == b[1] < b[2]


def test_a_block_just_before_midnight_is_no_extra_day(tmp_path, pieces):
    s = next(iter(data.july_2026_stretches("BTC", FIRST, 1, dest=write(tmp_path, pieces, 1))))
    # The fixture's first block is at 23:59:59.867 on 30 November.
    s.start = "2025-12-01T00:00Z"
    job = {"strategy": "join_touch", "params": {"size": 0.01}, "simulate": {}, "funding": {}, "bucket_s": 60}
    [got] = backtest._stretch(s, [job])
    assert min(got["_buckets"]) * 60 == data._parse_start(s.start).timestamp()
    judged = backtest._judge(got["_buckets"], 60)
    assert judged["days"] == 1 and judged["net"] == pytest.approx(got["net"])


def test_a_test_never_starts_inside_its_training(tmp_path, pieces):
    dest = write(tmp_path, pieces, 4)
    walk = lambda *steps: backtest.walk_forward({"strategy": "join_touch", "grid": {"size": [0.01, 0.02]},  # noqa: E731
                                                 "steps": list(steps)}, workers=1)
    for steps in [(window(dest, 0, 3), window(dest, 2, 2)), (window(dest, 2, 2), window(dest, 0, 2))]:
        with pytest.raises(ValueError, match="after its training"):
            walk(*steps)
    with pytest.raises(ValueError, match="overlap"):
        kit.sweep({"strategy": "join_touch", "grid": {"size": [0.01]}, "simulate": {"latency": 2},
                   "train": [window(dest, 0, 3)], "test": [window(dest, 2, 2)]}, workers=1)
    with pytest.raises(ValueError, match="repeats blocks"):
        backtest.break_even({**QUOTER, "latencies": [1], "windows": [window(dest, 0, 3), window(dest, 2, 2)]})
    got = walk(window(dest, 0, 1), window(dest, 1, 1), window(dest, 2, 2))
    assert [f["test_step"] for f in got["folds"]] == [1, 2] and len(got["runs"]) == 5


@pytest.mark.parametrize("wrong, match", [({"day": 1}, "july_2026 window has the keys"), ({"fixture": "SOL"}, "exactly one"),
                                          ({"july_2026": "DOGE"}, "no July 2026 data"),
                                          ({"start": "2026-07-19T00:30Z"}, "start of a UTC hour"), ({"hours": 0}, "at least 1")])
def test_bad_windows(tmp_path, wrong, match):
    with pytest.raises(ValueError, match=match):
        backtest.break_even({**QUOTER, "latencies": [1], "windows": [window(str(tmp_path)) | wrong]})


def test_days():
    got = data.july_2026_days("sol", "2026-07-30", "2026-07-30", dest="july")
    assert got == [{"label": "2026-07-30", "july_2026": "SOL", "start": "2026-07-30T00:00Z", "hours": 24, "dir": "july"}]
    with pytest.raises(ValueError):
        data.july_2026_days("SOL", "2026-07-30", "2026-07-29", dest="july")


# --- fetching a range -----------------------------------------------------


@pytest.mark.filterwarnings("ignore:before 2026-07-18")
def test_an_hour_the_dataset_lacks_is_noted_and_not_asked_for_again(server, tmp_path):  # noqa: F811
    # The synthetic hour stops after three minutes.
    fetch = lambda: data.fetch_july_2026_hours("BTC", START, 1, dest=tmp_path, base_url=server.base)  # noqa: E731
    got = fetch()
    assert got["left_out"][0]["hour"] == "2026-07-01T00:00Z" and "do not cover" in got["left_out"][0]["reason"]
    asked = len(server.requests)
    assert asked and fetch()["left_out"] == got["left_out"] and len(server.requests) == asked
    assert [p.name for p in tmp_path.iterdir()] == ["btc_20260701_00_3600s_missing.json"]
    source = data.july_2026_stretches("BTC", START, 1, dest=tmp_path)
    assert list(source) == [] and source.left_out[0]["reason"] == got["left_out"][0]["reason"]


def test_a_range_carries_on_where_it_stopped(tmp_path, monkeypatch):
    calls, broken = [], {T0 + timedelta(hours=1)}

    def fetch_window(coins, t, minutes, dest, *_, faults=None):
        calls.append((tuple(coins), t.hour))
        if t in broken:
            raise data.FetchError("connection broke mid-body")
        for c in coins:
            (Path(dest) / _july2026._names(c, t, 3600)[0]).mkdir(parents=True, exist_ok=True)

    monkeypatch.setattr(_july2026, "fetch_window", fetch_window)
    monkeypatch.setattr(_july2026, "_WAITS", (0, 0))
    said = []
    fetch = lambda: data.fetch_july_2026_hours(["SOL", "btc", "SOL"], FIRST, 3, dest=tmp_path, progress=said.append)  # noqa: E731
    with pytest.raises(data.FetchError, match="1 of 3 hours could not be downloaded.*run this again"):
        fetch()
    assert calls.count((("SOL", "BTC"), 1)) == 3 and len(calls) == 5  # tried again twice
    assert len(said) == 3
    broken.clear()
    assert fetch() == {"coins": ["SOL", "BTC"], "hours": 3, "fetched": 1, "left_out": []}


@pytest.mark.filterwarnings("ignore:before 2026-07-18")
def test_two_coins_share_their_common_files(server, tmp_path):  # noqa: F811
    got = _july2026.fetch_window(["BTC", "ETH"], data._parse_start(START), 2, tmp_path, server.base, 5, 1, None)
    assert len(server.requests) == 4  # statuses of each, book diffs and trades once
    alone = data.fetch_july_2026("BTC", START, minutes=2, dest=tmp_path / "alone", base_url=server.base)
    unpacked = lambda paths: [gzip.decompress(Path(p).read_bytes()) for p in paths]  # noqa: E731
    assert unpacked(got["BTC"]) == unpacked(alone)
    eth = unpacked(got["ETH"])
    assert b'"ETH"' in eth[0] and b'"BTC"' not in eth[0] + eth[2] and b'"ETH"' in eth[2]
    a, b = (json.loads(next((tmp_path / f"{c}_20260701_00_120s").glob("*manifest.json")).read_text()) for c in ("btc", "eth"))
    assert a["first_block"] == b["first_block"] and a["last_block"] == b["last_block"] > a["first_block"]
    assert a["downloaded_with"] == ["BTC", "ETH"]


@pytest.mark.parametrize("args, match", [(([], FIRST), "at least one coin"), (("BTC", FIRST, 0), "at least 1"),
                                         (("BTC", "2026-07-31T00:00Z", 24), "not all inside"), (("DOGE", FIRST), "no July")])
def test_bad_ranges(tmp_path, args, match):
    with pytest.raises(ValueError, match=match):
        data.fetch_july_2026_hours(*args, dest=tmp_path)
    with pytest.raises(ValueError, match="parallel"):
        data.fetch_july_2026_hours("BTC", FIRST, dest=tmp_path, parallel=9)


@pytest.mark.parametrize("label", [None, "BTC"])
def test_later_gap_is_reported_once_when_windows_share_a_label(tmp_path, pieces, label):
    dest = write(tmp_path, pieces, 6, skip=(3,))
    windows = [window(dest, 0, 2, label=label), window(dest, 2, 4, label=label)]
    got = backtest.break_even({**QUOTER, "latencies": [1, 4], "windows": windows}, workers=1)
    text = " ".join(got["caveats"])
    assert text.count("lacks 1 of its hours") == text.count("2 separate stretches") == 1
    assert "03:00Z is missing: lost blocks" in text
