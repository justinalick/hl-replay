"""The two in-block studies after the fix of 2026-12-28: what the second run
of all 681 hours changed (docs/sorted-labels.md, "A fix after the run")."""
import json
import math
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "docs"
# The second run's sums, every hour, and the first run's for the hours where
# the two differ: the first run's files put over the second's are the first run.
SUMS = {"m9": ROOT / "study/m9/m9_sums_sorted.tar.gz", "m16": ROOT / "study/m16/m16_sums_sorted.tar.gz"}
BEFORE = {
    "m9": ROOT / "study/m9/m9_sums_sorted_before_fix.tar.gz",
    "m16": ROOT / "study/m16/m16_sums_sorted_before_fix.tar.gz",
}
FIRST_RUN = "889e24e3a01b849c9cd32f9137db69bfc45b5c55"
SECOND_RUN = "20988cf476d09a04a5bc4e35ff37d5801ad3b213"
PRINT, RESTING, IOC = 0, 1, 2  # `study::Source`: what filled a canceled quote
ARMS = ("baseline", "joint", "joint_ioc", "post_only")
WINDOWS = (1, 2, 4, 8)


def files(path):
    """Each file of a sums archive: its name and what it holds."""
    with tarfile.open(path) as tar:
        for member in tar:
            yield member.name.split("/")[-1], json.load(tar.extractfile(member))


def by_source(hours):
    """{arm: [[fills, USD] per source]} over the minutes of some hours."""
    total = {arm: [[0, 0.0] for _ in range(3)] for arm in ARMS}
    for hour in hours:
        for minute in hour["minutes"]:
            for arm in ARMS:
                for source, cell in enumerate(minute[arm]["by_source"]):
                    total[arm][source][0] += cell["fills"]
                    total[arm][source][1] += cell["notional"]
    return total


def by_window(hours):
    """{blocks in a window: fills of canceled quotes} over some hours."""
    total = dict.fromkeys(WINDOWS, 0)
    for hour in hours:
        for window in hour["windows"]:
            total[window["blocks"]] += window["cancel"]["fills"]
    return total


def read(study, total):
    """One study: both manifests, the hours that changed in both runs, and
    `total` over every hour of the second run."""
    before = dict(files(BEFORE[study]))
    out = SimpleNamespace(first_manifest=before.pop("run_manifest.json"), before=before, after={}, hours=0)
    second = []
    for name, data in files(SUMS[study]):
        if name == "run_manifest.json":
            out.manifest = data
            continue
        out.hours += 1
        second.append(total([data]))
        if name in before:
            out.after[name] = data
    out.second = second
    return out


def add(totals):
    """The sum of nested lists or dicts of numbers that share a shape."""
    first = totals[0]
    if isinstance(first, dict):
        return {k: add([t[k] for t in totals]) for k in first}
    if isinstance(first, list):
        return [add([t[i] for t in totals]) for i in range(len(first))]
    return math.fsum(totals) if isinstance(first, float) else sum(totals)


@pytest.fixture(scope="module")
def cancel_first():
    s = read("m9", by_source)
    s.second = add(s.second)
    s.changed = [by_source(run.values()) for run in (s.before, s.after)]
    return s


@pytest.fixture(scope="module")
def priority_rules():
    s = read("m16", by_window)
    s.second = add(s.second)
    s.changed = [by_window(run.values()) for run in (s.before, s.after)]
    return s


def moved(study, *path):
    """Second run minus first run, over the hours that changed."""
    first, second = study.changed
    for key in path:
        first, second = first[key], second[key]
    return second - first


def test_the_archives_hold_the_second_run_and_the_first_runs_changed_hours(cancel_first, priority_rules):
    for study, changed in ((cancel_first, 9), (priority_rules, 50)):
        assert study.hours == 681
        assert study.manifest["git_commit"] == SECOND_RUN
        assert study.first_manifest["git_commit"] == FIRST_RUN
        assert len(study.before) == changed and study.before.keys() == study.after.keys()
        assert all(study.before[name] != study.after[name] for name in study.before)
    # Where one block is a window, the two programs follow the same quotes.
    assert set(cancel_first.before) < set(priority_rules.before)


def test_only_what_canceled_quotes_get_differs(cancel_first, priority_rules):
    def without(hour, rows, arms):
        return {**hour, rows: [{k: v for k, v in row.items() if k not in arms} for row in hour[rows]]}

    for name, first in cancel_first.before.items():
        second = cancel_first.after[name]
        assert without(first, "minutes", ("joint", "joint_ioc")) == without(second, "minutes", ("joint", "joint_ioc"))
    for name, first in priority_rules.before.items():
        assert without(first, "windows", ("cancel",)) == without(priority_rules.after[name], "windows", ("cancel",))


def test_the_fix_takes_twelve_fills_from_orders_that_came_to_rest(cancel_first):
    for arm in ("joint", "joint_ioc"):
        assert [moved(cancel_first, arm, source, 0) for source in (PRINT, RESTING, IOC)] == [0, -12, 0]
        assert moved(cancel_first, arm, RESTING, 1) == pytest.approx(-2757.33, abs=0.005)
        assert moved(cancel_first, arm, PRINT, 1) == pytest.approx(144.01, abs=0.005)
    # The size those fills had used: an unfilled IOC order takes some of it,
    # in the arm that counts those orders.
    assert moved(cancel_first, "joint", IOC, 1) == 0
    assert moved(cancel_first, "joint_ioc", IOC, 1) == pytest.approx(872.36, abs=0.005)
    less = sum(moved(cancel_first, "joint_ioc", source, 1) for source in (PRINT, RESTING, IOC))
    assert less == pytest.approx(-1740.96, abs=0.005)

    now = cancel_first.second
    assert now["joint_ioc"][RESTING][0] == 3178
    assert now["joint_ioc"][RESTING][1] == pytest.approx(43_786_684.48, abs=0.01)
    # Nothing else moved: what really traded, and the post-only arm.
    assert all(moved(cancel_first, arm, source, i) == 0 for arm in ("baseline", "post_only")
               for source in (PRINT, RESTING, IOC) for i in (0, 1))
    maker = now["baseline"][PRINT][1]
    share = sum(cell[1] for cell in now["joint_ioc"]) / maker
    assert f"{100 * share:.2f}%" == "11.30%" and f"{100 * (share - less / maker):.2f}%" == "11.30%"
    assert f"{-100 * less / maker:.6f}" == "0.000004"


def test_the_priority_rule_study_loses_fills_at_every_window_length(cancel_first, priority_rules):
    assert [moved(priority_rules, n) for n in WINDOWS] == [-12, -20, -31, -80]
    now = priority_rules.second
    assert [now[n] - moved(priority_rules, n) for n in WINDOWS] == [973_344, 1_313_247, 2_016_279, 3_767_260]
    # One block as the window is the cancel-first study.
    assert now[1] == sum(cell[0] for cell in cancel_first.second["joint_ioc"])


def usd(x):
    return f"${round(x):,}"


def test_the_page_gives_these_figures(cancel_first, priority_rules):
    page = (DOCS / "sorted-labels.md").read_text(encoding="utf-8")
    now = cancel_first.second["joint_ioc"]
    gone, gone_usd = -moved(cancel_first, "joint_ioc", RESTING, 0), -moved(cancel_first, "joint_ioc", RESTING, 1)
    was = now[RESTING][0] + gone
    less = sum(moved(cancel_first, "joint_ioc", source, 1) for source in (PRINT, RESTING, IOC))
    windows = [-moved(priority_rules, n) for n in WINDOWS]
    first = [priority_rules.second[n] - moved(priority_rules, n) for n in WINDOWS]
    maker = cancel_first.second["baseline"][PRINT][1]
    of_maker = [f"{100 * cell[1] / maker:.2f}%" for cell in now]
    for said in (
        f"trades that printed ({of_maker[PRINT]} of maker notional), unfilled IOC orders ({of_maker[IOC]}) "
        f"and orders that came to rest ({of_maker[RESTING]})",
        f"by at most {of_maker[RESTING][:-1]} points, which is the whole third source",
        f"the share stays {100 * sum(cell[1] for cell in now) / maker:.2f}% [",
        f"it is {-100 * less / maker:.6f} points lower",
        f"{gone} wrong fills, worth {usd(gone_usd)}.",
        f"from {was:,} fills and {usd(now[RESTING][1] + gone_usd)} "
        f"to {now[RESTING][0]:,} fills and {usd(now[RESTING][1])}",
        f"{usd(moved(cancel_first, 'joint_ioc', PRINT, 1))} more from prints",
        f"{usd(moved(cancel_first, 'joint_ioc', IOC, 1))} more from IOC orders",
        f"{usd(-less)} less, of ${sum(cell[1] for cell in now) / 1e9:.2f} bn",
        f"{cancel_first.hours - len(cancel_first.before)} of the {cancel_first.hours} hours give the same sums",
        "{}, {}, {} and {} fills fewer".format(*windows),
        f"of {first[0]:,} to {first[-1]:,}",
        f"{len(priority_rules.before)} of the {priority_rules.hours} hours change",
        f"The {gone} fills are {100 * gone / was:.1f}% of that source's {was:,}",
        f"({len(cancel_first.before)} hours)",
        f"({len(priority_rules.before)} hours)",
        f"on 2026-12-28, at commit {SECOND_RUN[:7]}, after",
        f"with `scripts/sorted_labels_run.py` at commit {SECOND_RUN[:7]}",
        f"The {len(priority_rules.before)} hours that change were also run",
        f"The other {priority_rules.hours - len(priority_rules.before)} hours are the same in the two runs",
    ):
        assert said in page, said


def unpack(path, to):
    with tarfile.open(path) as tar:
        try:
            tar.extractall(to, filter="data")
        except TypeError:  # a Python from before the filters
            tar.extractall(to)
    return to / path.name[:-len(".tar.gz")]


def tables(sums, out):
    """The pooled analysis of both studies, as scripts/m9_reproduce.sh runs it,
    and the page scripts/sorted_labels_report.py builds from the two."""
    out.mkdir()
    env = {**os.environ, "PYTHONUTF8": "1"}

    def run(script, *args):
        return subprocess.run([sys.executable, str(ROOT / "scripts" / script), *map(str, args)],
                              capture_output=True, text=True, encoding="utf-8", env=env, check=True).stdout

    t = SimpleNamespace()
    t.m9_md = run("m9_pooled.py", sums["m9"], "--out", out / "m9.json")
    t.m16_md = run("priority_rules.py", sums["m16"], "--hours", DOCS / "m9-hours.tsv", "--out", out / "m16.json")
    t.report = run("sorted_labels_report.py", sums["m9"], sums["m16"], out / "m9.json", out / "m16.json")
    t.m9, t.m16 = (json.loads((out / name).read_text()) for name in ("m9.json", "m16.json"))
    return t


def furthest(a, b, at="$"):
    """The largest move of any number from `a` to `b`, as a share of itself."""
    if isinstance(a, dict):
        assert isinstance(b, dict) and a.keys() == b.keys(), at
        return max((furthest(a[k], b[k], f"{at}.{k}") for k in a), default=0.0)
    if isinstance(a, list):
        assert isinstance(b, list) and len(a) == len(b), at
        return max((furthest(x, y, f"{at}[{i}]") for i, (x, y) in enumerate(zip(a, b))), default=0.0)
    if isinstance(a, float) and isinstance(b, float):
        if a == b or (math.isnan(a) and math.isnan(b)):
            return 0.0
        return abs(b - a) / max(abs(a), abs(b))
    assert a == b, at
    return 0.0


def test_each_run_gives_its_published_tables(tmp_path):
    pytest.importorskip("numpy")
    try:
        both_runs(tmp_path)
    finally:
        shutil.rmtree(tmp_path, ignore_errors=True)  # 115 MB of sums


def both_runs(tmp_path):
    sums = {study: unpack(path, tmp_path) for study, path in SUMS.items()}
    second = tables(sums, tmp_path / "second")
    published = {name: (DOCS / name).read_text(encoding="utf-8") for name in (
        "m9-results-sorted.md", "priority-rules-results-sorted.md", "sorted-labels-results.md", "sorted-labels.md")}
    # The seeded draws leave only the order of float sums to differ.
    for got, name in ((second.m9, "m9-results-sorted.json"), (second.m16, "priority-rules-results-sorted.json")):
        assert furthest(json.loads((DOCS / name).read_text(encoding="utf-8")), got) < 1e-9, name
    assert second.m9_md == published["m9-results-sorted.md"]
    assert second.m16_md == published["priority-rules-results-sorted.md"]
    assert second.report == published["sorted-labels-results.md"]

    # The first run: its files for the hours that changed, over the second's.
    for study, path in BEFORE.items():
        for hour in unpack(path, tmp_path).glob("*_*_*.json"):
            assert (sums[study] / hour.name).exists()
            shutil.copyfile(hour, sums[study] / hour.name)
    first = tables(sums, tmp_path / "first")
    assert first.m9_md == second.m9_md and first.report == second.report
    assert 0 < furthest(first.m9, second.m9) < 0.0003
    rows = [(a, b) for a, b in zip(first.m16_md.splitlines(), second.m16_md.splitlines()) if a != b]
    assert len(first.m16_md.splitlines()) == len(second.m16_md.splitlines()) and len(rows) == 1
    was, now = rows[0]
    assert was.startswith("| SOL | 8 |") and now.startswith("| SOL | 8 |")
    page = published["sorted-labels.md"]
    for row, share, gap in ((was, "+73.717% [+65.104, +82.330]", "[-3.064, -2.112]"),
                            (now, "+73.716% [+65.104, +82.329]", "[-3.065, -2.112]")):
        assert share in row and gap in row and share in page and gap in page
    assert "moves by more than 0.03% of itself" in page
    # The headline, with its interval, as both runs print it.
    assert "the share stays 11.30% [10.10, 12.49]" in page and "| 11.30% [10.10, 12.49] |" in first.report
