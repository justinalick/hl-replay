"""Clock-aligned bootstrap bins must be established before aggregating rows."""
import gzip
import json
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
sys.path.insert(0, str(SCRIPTS))
import fidelity_node as node
import fidelity_node_days as days

BASE = int(datetime(2026, 12, 24, 8, tzinfo=timezone.utc).timestamp()) * 10**9
SECOND = 10**9
COLUMNS = [
    "oid", "excluded", "px", "add_ts_ns", "gtc", "fate", "ahead_at_add",
    "filled", "twin_filled", "exact_filled", "ahead_end_of_block",
    "twin_ahead_end_of_block", "first_fill_block", "twin_first_fill_block",
]


def write_window(directory, label, coin, start, orders):
    # USD price = 1, one lot = 1; (add nanoseconds, real lots, twin lots).
    rows = [[i, False, 1, ts, False, 0, 0, real, twin, twin, 0, 0, 1, 1]
            for i, (ts, real, twin) in enumerate(orders)]
    real = sum(row[1] for row in orders)
    d = {
        "label": label, "coin": coin, "statuses": True,
        "window_ns": [start, max(row[0] for row in orders)],
        "columns": COLUMNS, "rows": rows,
        "pessimistic_rows": [[i, 0, twin] for i, (_, _, twin) in enumerate(orders)],
        "px_decimals": 0, "sz_decimals": 0, "node_report": {},
        "adds": len(rows), "paid_taker_blocks": 0, "candidates": len(rows),
        "sampled": len(rows),
        "eligible_traded": {"all_maker_traded_px_lots": real, "traded_px_lots": real},
        "paid_priority_adds": {"traded_px_lots": 0, "orders": 0},
        "within_one_block": {"traded_px_lots": 0, "orders": 0},
    }
    with gzip.open(directory / (label + ".json.gz"), "wt") as f:
        json.dump(d, f)


def read_sums(path):
    with gzip.open(path, "rt") as f:
        return json.load(f)


def write_sums(path, s):
    with gzip.open(path, "wt") as f:
        json.dump(s, f)


@pytest.fixture
def aggregate(tmp_path):
    raw = tmp_path / "raw"
    raw.mkdir()
    write_window(raw, "BTC_20261224_a", "BTC", BASE, [
        (BASE + 300 * SECOND - 1, 10, 2),
        (BASE + 300 * SECOND, 20, 10),
        (BASE + 419 * SECOND, 30, 15),
    ])
    write_window(raw, "SOL_20261224_a", "SOL", BASE + 2 * SECOND, [
        (BASE + 300 * SECOND, 40, 30),
    ])
    write_window(raw, "BTC_20261224_b", "BTC", BASE + 420 * SECOND, [
        (BASE + 421 * SECOND, 50, 40),
    ])
    write_window(raw, "ETH_20261224_b", "ETH", BASE + 422 * SECOND, [
        (BASE + 600 * SECOND, 60, 55),
    ])
    utc, legacy = tmp_path / "utc.json.gz", tmp_path / "legacy.json.gz"
    # The real CLI defaults to UTC and preserves the historical opt-in.
    subprocess.run([sys.executable, str(SCRIPTS / "fidelity_node.py"), "sums", str(raw), str(utc)], check=True)
    subprocess.run([sys.executable, str(SCRIPTS / "fidelity_node.py"), "sums", str(raw), str(legacy),
                    "--relative-buckets"], check=True)
    return utc, legacy


def test_staggered_starts_and_mid_bucket_part_boundary(aggregate):
    utc, legacy = aggregate
    assert read_sums(utc)["bucket_basis"] == node.UTC_BUCKETS
    assert read_sums(legacy)["bucket_basis"] == node.RELATIVE_BUCKETS
    cells, _ = days.load([utc])
    by = {}
    for c in cells:
        by.setdefault(c["clock"], []).append(c)
    b0 = BASE // node.BUCKET_NS
    assert sorted(by) == [b0, b0 + 1, b0 + 2]
    shared = by[b0 + 1]
    assert {c["cluster"][0] for c in shared} == {
        "BTC_20261224_a", "SOL_20261224_a", "BTC_20261224_b",
    }
    assert sum(c["real"] for c in shared) == 140
    assert sum(c["twin"] for c in shared) == 95
    assert sum(c["real"] for c in by[b0]) == 10  # exact boundary minus 1 ns
    assert sum(c["real"] for c in by[b0 + 2]) == 60

    old, _ = days.load([legacy], legacy_relative=True)
    assert {(c["clock"], c["cluster"][0]) for c in old} != {(c["clock"], c["cluster"][0]) for c in cells}
    # Neither bucketing method changes which order rows/values are counted.
    for key in node.SUM_KEYS:
        assert sum(c[key] for c in cells) == sum(c[key] for c in old)
    r, o = days.summary(cells), days.summary(old)
    assert r["recall"] == o["recall"] == 152 / 210
    assert r["top_bucket_share"] == 140 / 210
    assert o["top_bucket_share"] == 110 / 210
    assert r["recall_without_top_bucket"] == 57 / 70


def test_legacy_and_mixed_input_rejected_without_mislabeling(aggregate, tmp_path):
    utc, legacy = aggregate
    s = read_sums(legacy)
    del s["bucket_basis"]  # committed files predate the marker
    historical = tmp_path / "old.json.gz"
    write_sums(historical, s)
    with pytest.raises(ValueError, match="cannot recover exact UTC"):
        days.load([historical])
    with pytest.raises(ValueError, match="cannot recover exact UTC"):
        days.load([utc, legacy])
    with pytest.raises(ValueError, match="requires only window-relative"):
        days.load([legacy, utc], legacy_relative=True)
    s["bucket_basis"] = "future_format"
    write_sums(historical, s)
    with pytest.raises(ValueError, match="unknown bucket basis"):
        days.load([historical])


def test_wrong_day_is_not_silently_accepted(aggregate, tmp_path):
    utc, _ = aggregate
    s = read_sums(utc)
    s["windows"][0]["label"] = "BTC_20261225_a"
    wrong = tmp_path / "wrong.json.gz"
    write_sums(wrong, s)
    with pytest.raises(ValueError, match="belongs to 20261224, not 20261225"):
        days.load([wrong])


def assert_same_figures(got, published, at="$"):
    # Everything equal, and floats equal to twelve digits: `sum` adds floats
    # with less rounding from Python 3.12 on, so a sum of thousands of
    # orders ends in other digits on 3.9 to 3.11 (under 3e-15 of the value,
    # measured). One order more or less moves a figure by 1e-9 or more.
    if isinstance(published, dict):
        assert isinstance(got, dict) and got.keys() == published.keys(), at
        for key in published:
            assert_same_figures(got[key], published[key], f"{at}.{key}")
    elif isinstance(published, list):
        assert isinstance(got, list) and len(got) == len(published), at
        for i, pair in enumerate(zip(got, published)):
            assert_same_figures(*pair, f"{at}[{i}]")
    elif isinstance(published, float) or isinstance(got, float):
        assert got == pytest.approx(published, rel=1e-12, abs=1e-12), at
    else:
        assert got == published, at


def test_figures_are_compared_to_twelve_digits_and_no_looser():
    published = {"a": [{"usd": 20146081.68052, "orders": 3, "label": "x"}], "ok": True}
    assert_same_figures({"a": [{"usd": 20146081.68052002, "orders": 3, "label": "x"}], "ok": True}, published)
    for changed in (
        {"a": [{"usd": 20146081.69, "orders": 3, "label": "x"}], "ok": True},
        {"a": [{"usd": 20146081.68052, "orders": 4, "label": "x"}], "ok": True},
        {"a": [{"usd": 20146081.68052, "orders": 3, "label": "y"}], "ok": True},
        {"a": [{"usd": 20146081.68052, "orders": 3}], "ok": True},
        {"a": [], "ok": True},
        {"a": [{"usd": 20146081.68052, "orders": 3, "label": "x"}], "ok": False},
    ):
        with pytest.raises(AssertionError):
            assert_same_figures(changed, published)


def test_published_report_reproduces():
    files = [ROOT / "study/fidelity-node" / f
             for f in ("node_sums_utc.json.gz", "node_sums_20261224_utc.json.gz")]
    _, text = days.report(files)
    published = (ROOT / "docs/fidelity-node-days-results.md").read_text()
    assert text.strip() == published.strip()


def test_published_single_day_report_reproduces(tmp_path, capsys):
    # The first day's page drew its intervals from the older sums until
    # 2026-12-28, after the two-day report had moved to UTC buckets.
    target = tmp_path / "results.json"
    node.report(str(ROOT / "study/fidelity-node/node_sums_utc.json.gz"), str(target))
    text = capsys.readouterr().out
    assert text.strip() == (ROOT / "docs/fidelity-node-results.md").read_text().strip()
    assert "| **BTC+ETH+SOL** | 60.5% [52.1, 68.8] | 63.7% [55.8, 71.2] | 58.1% [49.4, 66.7] |" in text
    published = json.loads((ROOT / "docs/fidelity-node-results.json").read_text())
    assert_same_figures(json.loads(target.read_text()), published)
    # Counted from each window's first block, the same orders give the
    # interval published before (docs/corrections.md).
    node.report(str(ROOT / "study/fidelity-node/node_sums.json.gz"))
    assert "| **BTC+ETH+SOL** | 60.5% [54.6, 65.6] |" in capsys.readouterr().out


def test_utc_sums_hold_the_same_orders_as_the_first_published_sums():
    old = [ROOT / "study/fidelity-node" / f for f in ("node_sums.json.gz", "node_sums_20261224.json.gz")]
    with pytest.raises(ValueError, match="cannot recover exact UTC"):
        days.load(old)
    result, text = days.report(old, legacy_relative=True)
    assert "not shared UTC clock buckets" in text
    # The intervals published before 2026-12-28 (docs/corrections.md).
    assert "| BTC+ETH+SOL | all | 60.3% [55.8, 64.0] |" in text
    assert "| BTC+ETH+SOL | -0.8 [-8.7, +7.1] |" in text
    new, _ = days.report([p.with_name(p.name.replace(".json.gz", "_utc.json.gz")) for p in old])
    for name, group in result["groups"].items():
        for day, r in group.items():
            if day == "difference":
                assert new["groups"][name][day]["points"] == pytest.approx(r["points"])
                continue
            for key in ("orders", "traded", "untraded", "false_fills", "real_usd", "recall", "exact", "pess"):
                assert new["groups"][name][day][key] == pytest.approx(r[key]), (name, day, key)


def test_report_cli_identifies_basis_and_refuses_legacy_by_default(aggregate, tmp_path):
    utc, legacy = aggregate
    target = tmp_path / "report.json"
    cli = [sys.executable, str(SCRIPTS / "fidelity_node_days.py")]
    refused = subprocess.run([*cli, str(legacy), "--out", str(target)], capture_output=True, text=True)
    assert refused.returncode != 0 and "cannot recover exact UTC" in refused.stderr
    assert not target.exists()
    corrected = subprocess.run([*cli, str(utc), "--out", str(target)], check=True, capture_output=True, text=True)
    assert "UTC clock buckets shared by all coins and parts" in corrected.stdout
    result = json.loads(target.read_text())
    assert result["bucket_basis"] == node.UTC_BUCKETS
    assert result["groups"]["BTC+ETH+SOL"]["20261224"]["recall"] == 152 / 210
    original = subprocess.run([*cli, str(legacy), "--legacy-relative"], check=True, capture_output=True, text=True)
    assert "legacy method; not shared UTC clock buckets" in original.stdout


def single_day(capsys, tmp_path, sums):
    out = tmp_path / "single.json"
    node.report(sums, out)
    return json.loads(out.read_text()), capsys.readouterr().out


def test_the_single_day_report_agrees_with_the_two_day_report(capsys, tmp_path):
    study = ROOT / "study/fidelity-node"
    result, text = single_day(capsys, tmp_path, study / "node_sums_utc.json.gz")
    assert result["bucket_basis"] == node.UTC_BUCKETS
    # One day, one interval: the same orders and the same buckets, whichever script reports them.
    both, _ = days.report([study / "node_sums_utc.json.gz", study / "node_sums_20261224_utc.json.gz"])
    rows = [(result["pooled"]["perps"], "BTC+ETH+SOL", "20261216"), (result["by_coin"]["xyz:GOLD"], "xyz:GOLD", "20261217")]
    rows += [(result["by_coin"][coin], coin, "20261216") for coin in ("BTC", "ETH", "SOL")]
    for mine, group, day in rows:
        theirs = both["groups"][group][day]
        for key in ("recall", "exact", "pess"):
            assert mine[key] == pytest.approx(theirs[key]), (group, key)
            assert mine[key + "_ci"] == pytest.approx(theirs[key + "_ci"]), (group, key)
    assert f"| **BTC+ETH+SOL** | {days.with_ci(both['groups']['BTC+ETH+SOL']['20261216'], 'recall')} |" in text


def test_another_set_of_draws_moves_the_interval_as_far_as_the_way_of_drawing():
    # docs/corrections.md and docs/fidelity-node.md: on 2026-12-28 the first day's interval went from
    # [51.8, 68.3], each coin's and each part's buckets drawn separately, to the shared draw's
    # [52.1, 68.8]. That step says nothing about the orders: other sets of 2,000 draws move either end
    # of the shared draw as far.
    cells = [c for c in node.load_cells(read_sums(ROOT / "study/fidelity-node/node_sums_utc.json.gz"))
             if c["coin"] in ("BTC", "ETH", "SOL")]
    assert [round(100 * x, 1) for x in node.boot(cells, "twin", "real")] == [51.8, 68.3]
    lows, highs = zip(*(node.clock_boot(cells, "twin", "real", seed=seed) for seed in range(1, 21)))
    assert (round(100 * lows[0], 1), round(100 * highs[0], 1)) == (52.1, 68.8)  # the published draws
    assert (round(100 * min(lows), 1), round(100 * max(lows), 1)) == (51.9, 52.5)
    assert (round(100 * min(highs), 1), round(100 * max(highs), 1)) == (67.9, 68.9)


def test_the_first_published_single_day_intervals_are_kept_under_their_own_name(capsys, tmp_path):
    result, text = single_day(capsys, tmp_path, ROOT / "study/fidelity-node/node_sums.json.gz")
    assert result["bucket_basis"] == node.RELATIVE_BUCKETS
    assert "start at each window's first block" in text and "too narrow" in text
    # Published until 2026-12-28 (docs/corrections.md).
    assert "| **BTC+ETH+SOL** | 60.5% [54.6, 65.6] | 63.7% [58.2, 68.3] | 58.1% [51.7, 63.5] |" in text


def test_five_minutes_that_two_parts_and_two_coins_share_are_drawn_once(aggregate, capsys, tmp_path):
    utc, _ = aggregate
    cells = node.load_cells(read_sums(utc))
    # Three clock buckets hold (twin, real) of (2, 10), (95, 140) and (55, 60). The middle one is in
    # three windows: the end of BTC's first part, the start of its second, and SOL. Drawn as the one
    # stretch of time it is, all three draws are the first bucket once in 27, so the low end is that
    # bucket's own 20%, and the high end the last bucket's. Drawn per window there are five clusters,
    # and both ends move inward.
    assert len({c["cluster"] for c in cells}) == 5 and len({c["bucket"] for c in cells}) == 3
    assert node.clock_boot(cells, "twin", "real") == (pytest.approx(2 / 10), pytest.approx(55 / 60))
    lo, hi = node.boot(cells, "twin", "real")
    assert lo > 0.3 and hi < 0.9
    result, text = single_day(capsys, tmp_path, utc)
    assert "five-minute UTC clock buckets of add time, shared by all coins and parts" in text
    assert result["pooled"]["perps"]["recall_ci"] == [pytest.approx(2 / 10), pytest.approx(55 / 60)]
